use crate::{
    audio::{self, Audio},
    books::Segmentation,
    credentials::{self, Binding, Credentials, Tokens},
    provider::{Engine, Executor, Provider},
    text_api::{Materials, Profile},
    wire::NetworkSettings,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Params, Transaction, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{File, TryLockError},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

pub type App = Arc<Studio>;

pub struct Studio {
    pub root: PathBuf,
    pub db: Mutex<Connection>,
    pub signal: watch::Sender<u64>,
    pub work: Notify,
    pub export_lock: tokio::sync::Mutex<()>,
    pub segment_writes: tokio::sync::RwLock<()>,
    pub text_check: Mutex<Option<String>>,
    // Keep connection changes ordered with selection updates in settings.json.
    pub configuration_update: Mutex<()>,
    configuration: Mutex<Configuration>,
    _directory_lock: DirectoryLock,
}

struct DirectoryLock(File);

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        // A process between fork and exec may still have a copy of the file descriptor.
        let _ = self.0.unlock();
    }
}

struct Configuration {
    settings: Settings,
    executor: Executor,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub theme: Theme,
    pub advanced: bool,
    pub default_engine: Option<Uuid>,
    pub text_profile: Option<Uuid>,
    pub segmentation: Segmentation,
    pub network: NetworkSettings,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Draft {
    pub id: Uuid,
    pub revision: Uuid,
    pub provider: Provider,
    pub materials: Materials,
    pub tested: Option<Engine>,
    pub preview: Option<Audio>,
}

impl Studio {
    pub fn open(root: PathBuf) -> Result<App> {
        let directory_lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("studio.lock"))?;
        match directory_lock.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => {
                anyhow::bail!("Another Audiobook Studio instance is using this data directory");
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).context("Could not lock the data directory");
            }
        }
        let directory_lock = DirectoryLock(directory_lock);
        let database = root.join("studio.sqlite3");
        let mut db = Connection::open(&database)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&database)?.permissions();
            if permissions.mode() & 0o077 != 0 {
                permissions.set_mode(permissions.mode() & !0o077);
                std::fs::set_permissions(&database, permissions)?;
            }
        }
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;",
        )?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version <= 4,
            "This data directory was created by a newer version of Audiobook Studio"
        );
        if version == 0 {
            db.execute_batch(include_str!("schema.sql"))?;
        }
        if version < 2 {
            db.execute_batch(
                "BEGIN;
                CREATE TABLE tokens (id TEXT PRIMARY KEY, value TEXT NOT NULL);
                PRAGMA user_version = 2;
                COMMIT;",
            )?;
        }
        if version < 3 {
            db.execute_batch(
                "BEGIN;
                UPDATE segments SET ready_at = ready_at * 1000 WHERE ready_at != 0;
                PRAGMA user_version = 3;
                COMMIT;",
            )?;
        }
        if version < 4 {
            // Earlier versions stored an omitted provider limit as 1, including in queued jobs.
            let transaction = db.transaction()?;
            let changed_drafts: Vec<String> = {
                let mut statement = transaction.prepare(
                    "SELECT id FROM drafts WHERE json_extract(doc, '$.provider.concurrency') = 1
                        OR json_extract(doc, '$.tested.provider.concurrency') = 1",
                )?;
                statement
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            transaction.execute_batch(
                "UPDATE versions SET doc = json_remove(doc, '$.provider.concurrency')
                    WHERE json_extract(doc, '$.provider.concurrency') = 1;
                UPDATE drafts SET doc = json_remove(doc, '$.provider.concurrency')
                    WHERE json_extract(doc, '$.provider.concurrency') = 1;
                UPDATE drafts SET doc = json_remove(doc, '$.tested.provider.concurrency')
                    WHERE json_extract(doc, '$.tested.provider.concurrency') = 1;",
            )?;
            // An editor open during the upgrade must reload before submitting old draft JSON.
            for id in changed_drafts {
                transaction.execute(
                    "UPDATE drafts SET revision = ?1, doc = json_set(doc, '$.revision', ?1) WHERE id = ?2",
                    params![Uuid::new_v4().to_string(), id],
                )?;
            }
            transaction.execute(
                "UPDATE jobs SET concurrency = ?1 WHERE concurrency = 1",
                [u32::MAX],
            )?;
            transaction.pragma_update(None, "user_version", 4)?;
            transaction.commit()?;
        }
        let file = root.join("settings.json");
        let settings = match std::fs::read(&file) {
            Ok(raw) => serde_json::from_slice(&raw).context("Could not parse settings.json")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let settings = Settings::default();
                audio::atomic_write(&file, &serde_json::to_vec_pretty(&settings)?)?;
                settings
            }
            Err(error) => return Err(error).context("Could not read settings.json"),
        };
        settings.segmentation.validate()?;
        settings.network.validate()?;
        let executor = Executor::configured(settings.network)?;
        let studio = Arc::new(Self {
            root,
            db: Mutex::new(db),
            signal: watch::channel(0).0,
            work: Notify::new(),
            export_lock: tokio::sync::Mutex::new(()),
            segment_writes: tokio::sync::RwLock::new(()),
            text_check: Mutex::new(None),
            configuration_update: Mutex::new(()),
            configuration: Mutex::new(Configuration { settings, executor }),
            _directory_lock: directory_lock,
        });
        studio.recover_book_deletions()?;
        studio.reconcile_text_selection(studio.settings().text_profile)?;
        Ok(studio)
    }

    pub fn transaction<T>(&self, run: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut db = self.db.lock().unwrap();
        let transaction = db.transaction()?;
        let result = run(&transaction)?;
        transaction.commit()?;
        Ok(result)
    }

    pub fn notify(&self) {
        self.signal
            .send_modify(|version| *version = version.wrapping_add(1));
        self.work.notify_waiters();
    }

    pub fn settings(&self) -> Settings {
        self.configuration.lock().unwrap().settings.clone()
    }

    pub fn executor(&self) -> Executor {
        self.configuration.lock().unwrap().executor.clone()
    }

    #[cfg(test)]
    pub fn set_test_http_client(&self, client: reqwest::Client) {
        self.configuration.lock().unwrap().executor.client = client;
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let mut stored = self.configuration.lock().unwrap();
        let mut next = stored.settings.clone();
        change(&mut next);
        next.segmentation.validate()?;
        next.network.validate()?;
        let executor = (stored.settings.network != next.network)
            .then(|| Executor::configured(next.network))
            .transpose()?;
        audio::atomic_write(
            &self.root.join("settings.json"),
            &serde_json::to_vec_pretty(&next)?,
        )?;
        stored.settings = next.clone();
        if let Some(mut executor) = executor {
            executor.request_pacer = stored.executor.request_pacer.clone();
            executor
                .request_pacer
                .set_interval(next.network.request_interval_ms);
            stored.executor = executor;
            self.work.notify_waiters();
        }
        Ok(next)
    }

    pub fn engines(&self) -> Result<Vec<Engine>> {
        active_engines(&self.db.lock().unwrap())
    }

    pub fn engine(&self, id: Uuid) -> Result<Option<Engine>> {
        find(
            &self.db.lock().unwrap(),
            "SELECT versions.doc FROM engines
            JOIN versions ON engines.version = versions.id WHERE engines.id = ?1",
            [id.to_string()],
        )
    }

    pub fn bind_tokens(
        &self,
        previous: &Credentials,
        input: Tokens,
        required: &[String],
    ) -> Result<Binding> {
        Binding::prepare(&self.db.lock().unwrap(), previous, input, required)
    }

    pub fn tokens(&self, refs: &Credentials, required: &[String]) -> Result<Tokens> {
        credentials::load(&self.db.lock().unwrap(), refs, required)
    }

    pub fn save_engine(&self, engine: &Engine, binding: &Binding) -> Result<()> {
        self.transaction(|db| {
            binding.persist(db)?;
            put_engine(db, engine)
        })
    }

    pub fn delete_engine(&self, id: Uuid) -> Result<Settings> {
        let current = self.settings();
        self.transaction(|db| {
            let key = id.to_string();
            if db.execute("DELETE FROM engines WHERE id = ?1", [&key])? != 0 {
                db.execute(
                    "UPDATE books SET voice = '{}' WHERE json_extract(voice, '$.engine') = ?1",
                    [&key],
                )?;
                db.execute(
                    "UPDATE chapters SET voice = NULL WHERE json_extract(voice, '$.engine') = ?1",
                    [&key],
                )?;
                remove_unused_versions(db, &key)?;
            }
            if current.default_engine != Some(id) {
                return Ok(current);
            }
            let fallback = active_engines(db)?
                .into_iter()
                .find(|engine| current.advanced || engine.openai.is_some())
                .map(|engine| engine.id);
            // Persist the replacement before publishing the removal to SQLite readers.
            self.update_settings(|settings| settings.default_engine = fallback)
        })
    }

    pub fn text_profiles(&self) -> Result<Vec<Profile>> {
        list(
            &self.db.lock().unwrap(),
            "SELECT doc FROM text_profiles ORDER BY rowid",
            [],
        )
    }

    pub fn text_profile(&self, id: Uuid) -> Result<Option<Profile>> {
        find(
            &self.db.lock().unwrap(),
            "SELECT doc FROM text_profiles WHERE id = ?1",
            [id.to_string()],
        )
    }

    pub fn save_text_profile(
        &self,
        profile: &Profile,
        binding: &Binding,
        previous: Option<&Profile>,
    ) -> Result<()> {
        self.transaction(|db| {
            binding.persist(db)?;
            let id = profile.id.to_string();
            let doc = encode(profile)?;
            if let Some(previous) = previous {
                let current: Profile =
                    find(db, "SELECT doc FROM text_profiles WHERE id = ?1", [&id])?
                        .context("文本 API 连接已删除，请重新打开配置页")?;
                ensure!(
                    current.settings == previous.settings
                        && current.credentials == previous.credentials,
                    "文本 API 连接已修改，请重新打开配置页"
                );
                db.execute(
                    "UPDATE text_profiles SET doc = ?2 WHERE id = ?1",
                    params![id, doc],
                )?;
                credentials::remove_unretained(db, &previous.credentials, &profile.credentials)?;
            } else {
                db.execute(
                    "INSERT INTO text_profiles (id, doc) VALUES (?1, ?2)",
                    params![id, doc],
                )?;
            }
            Ok(())
        })
    }

    pub fn delete_text_profile(&self, id: Uuid) -> Result<()> {
        self.transaction(|db| {
            let id = id.to_string();
            let profile: Option<Profile> =
                find(db, "SELECT doc FROM text_profiles WHERE id = ?1", [&id])?;
            if let Some(profile) = profile {
                db.execute("DELETE FROM text_profiles WHERE id = ?1", [&id])?;
                credentials::remove_unretained(db, &profile.credentials, &Credentials::new())?;
            }
            Ok(())
        })
    }

    pub fn update_text_verification(&self, previous: &Profile, verified: bool) -> Result<bool> {
        if previous.verified == verified {
            return Ok(false);
        }
        let mut updated = previous.clone();
        updated.verified = verified;
        let changed = self.db.lock().unwrap().execute(
            "UPDATE text_profiles SET doc = ?1 WHERE id = ?2 AND doc = ?3",
            params![
                encode(&updated)?,
                previous.id.to_string(),
                encode(previous)?
            ],
        )?;
        Ok(changed == 1)
    }

    pub fn usable_text_profile(&self, preferred: Option<Uuid>) -> Result<Option<Uuid>> {
        let db = self.db.lock().unwrap();
        let profiles: Vec<Profile> = list(
            &db,
            "SELECT doc FROM text_profiles ORDER BY id != ?1, rowid",
            [preferred.map(|id| id.to_string()).unwrap_or_default()],
        )?;
        Ok(profiles
            .into_iter()
            .find(|profile| {
                profile.verified
                    && profile.settings.validate().is_ok()
                    && profile.settings.credentials().is_ok_and(|required| {
                        credentials::load(&db, &profile.credentials, &required).is_ok()
                    })
            })
            .map(|profile| profile.id))
    }

    pub fn reconcile_text_selection(&self, preferred: Option<Uuid>) -> Result<Settings> {
        let selected = self.usable_text_profile(preferred)?;
        let current = self.settings();
        if current.text_profile == selected && (!current.advanced || selected.is_some()) {
            return Ok(current);
        }
        let fallback = if selected.is_none() && current.advanced {
            let engines = self.engines()?;
            engines
                .iter()
                .find(|engine| Some(engine.id) == current.default_engine && engine.openai.is_some())
                .or_else(|| engines.iter().find(|engine| engine.openai.is_some()))
                .map(|engine| engine.id)
        } else {
            current.default_engine
        };
        self.update_settings(|settings| {
            settings.text_profile = selected;
            if selected.is_none() && settings.advanced {
                settings.advanced = false;
                settings.default_engine = fallback;
            }
        })
    }

    pub fn drafts(&self) -> Result<Vec<Draft>> {
        list(
            &self.db.lock().unwrap(),
            "SELECT doc FROM drafts ORDER BY rowid DESC",
            [],
        )
    }

    pub fn draft(&self, id: Uuid) -> Result<Option<Draft>> {
        find(
            &self.db.lock().unwrap(),
            "SELECT doc FROM drafts WHERE id = ?1",
            [id.to_string()],
        )
    }

    pub fn delete_draft(&self, id: Uuid, revision: Uuid) -> Result<()> {
        self.transaction(|db| {
            let id = id.to_string();
            let Some(draft): Option<Draft> =
                find(db, "SELECT doc FROM drafts WHERE id = ?1", [&id])?
            else {
                return Ok(());
            };
            ensure!(draft.revision == revision, "草稿已修改，请重新加载");
            db.execute("DELETE FROM drafts WHERE id = ?1", [&id])?;
            remove_unused_versions(db, &id)?;
            if let Some(engine) = draft.tested {
                credentials::remove_draft_tokens(db, &engine.credentials)?;
            }
            Ok(())
        })
    }

    pub fn save_draft(
        &self,
        draft: &Draft,
        previous: Option<Uuid>,
        binding: Option<&Binding>,
    ) -> Result<()> {
        let id = draft.id.to_string();
        let revision = draft.revision.to_string();
        let doc = encode(draft)?;
        self.transaction(|db| {
            if let Some(binding) = binding {
                binding.persist(db)?;
            }
            if let Some(previous) = previous {
                let updated = db.execute(
                    "UPDATE drafts SET revision = ?1, doc = ?2 WHERE id = ?3 AND revision = ?4",
                    params![revision, doc, id, previous.to_string()],
                )?;
                ensure!(updated == 1, "草稿已修改，请重新加载");
            } else {
                db.execute(
                    "INSERT INTO drafts (id, revision, doc) VALUES (?1, ?2, ?3)",
                    params![id, revision, doc],
                )?;
            }
            if let Some(preview) = &draft.preview {
                put_audio(db, preview, None)?;
            }
            Ok(())
        })
    }

    pub fn enable_draft(&self, draft: &Draft) -> Result<Engine> {
        let engine = draft.tested.as_ref().context("请先试听当前草稿")?;
        self.tokens(&engine.credentials, &engine.provider.required_credentials())?;
        let preview = draft.preview.as_ref().context("草稿缺少试听音频")?;
        ensure!(
            audio::intact(&self.root, preview),
            "试听文件缺失或损坏，请重新试听"
        );
        self.transaction(|db| {
            let current: Option<String> = db
                .query_row(
                    "SELECT revision FROM drafts WHERE id = ?1",
                    [draft.id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            ensure!(
                current.as_deref() == Some(&draft.revision.to_string()),
                "草稿已修改，请重新试听"
            );
            put_engine(db, engine)?;
            Ok(engine.clone())
        })
    }

    pub fn artifact(&self, id: Uuid) -> Result<Option<Audio>> {
        find(
            &self.db.lock().unwrap(),
            "SELECT doc FROM audio WHERE id = ?1",
            [id.to_string()],
        )
    }

    pub fn cached(&self, keys: &[String]) -> Result<Option<(String, Audio)>> {
        let items: Vec<(String, Audio)> = list(
            &self.db.lock().unwrap(),
            "SELECT json_array(cache_key, json(doc)) FROM audio
            WHERE cache_key IN (SELECT value FROM json_each(?1))
            ORDER BY rowid DESC LIMIT 10",
            [encode(&keys)?],
        )?;
        Ok(items
            .into_iter()
            .find(|(_, audio)| audio::intact(&self.root, audio)))
    }

    pub fn save_artifact(&self, artifact: &Audio) -> Result<()> {
        put_audio(&self.db.lock().unwrap(), artifact, None)
    }
}

fn active_engines(db: &Connection) -> Result<Vec<Engine>> {
    list(
        db,
        "SELECT versions.doc FROM engines
        JOIN versions ON engines.version = versions.id ORDER BY engines.rowid",
        [],
    )
}

fn put_engine(db: &Connection, engine: &Engine) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO versions (id, doc) VALUES (?1, ?2)",
        params![engine.version.to_string(), encode(engine)?],
    )?;
    db.execute(
        "INSERT INTO engines (id, version) VALUES (?1, ?2)
        ON CONFLICT(id) DO UPDATE SET version = excluded.version",
        params![engine.id.to_string(), engine.version.to_string()],
    )?;
    Ok(())
}

fn remove_unused_versions(db: &Connection, id: &str) -> Result<()> {
    let removed: Vec<Engine> = list(
        db,
        "DELETE FROM versions WHERE json_extract(doc, '$.id') = ?1
            AND NOT EXISTS (SELECT 1 FROM engines WHERE id = ?1)
            AND NOT EXISTS (SELECT 1 FROM jobs WHERE engine = ?1)
            AND NOT EXISTS (SELECT 1 FROM drafts WHERE id = ?1)
            RETURNING doc",
        [id],
    )?;
    for engine in removed {
        credentials::remove_unretained(db, &engine.credentials, &Credentials::new())?;
    }
    Ok(())
}

pub fn put_audio(db: &Connection, audio: &Audio, cache: Option<&str>) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO audio (id, cache_key, doc) VALUES (?1, ?2, ?3)",
        params![audio.id.to_string(), cache, encode(audio)?],
    )?;
    Ok(())
}

pub fn encode<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

pub fn find<T: DeserializeOwned>(
    db: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Option<T>> {
    let raw: Option<String> = db.query_row(sql, params, |row| row.get(0)).optional()?;
    raw.map(|raw| serde_json::from_str(&raw).context("数据库记录无法读取"))
        .transpose()
}

pub fn list<T: DeserializeOwned>(
    db: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Vec<T>> {
    let mut statement = db.prepare(sql)?;
    statement
        .query_map(params, |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}
