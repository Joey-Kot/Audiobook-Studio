use crate::{
    audio,
    provider::{Engine, Options},
    store::{self, App, Studio},
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, ffi::OsStr, fs, io, ops::Range, path::Path, sync::LazyLock};
use uuid::Uuid;

const DELETED_BOOK_PREFIX: &str = ".deleted-";

#[derive(Debug, thiserror::Error)]
#[error("File cleanup failed for the book removed from the library")]
pub struct BookCleanupFailed;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Voice {
    pub engine: Option<Uuid>,
    pub options: Options,
}

#[derive(Clone, Serialize)]
pub struct Book {
    pub id: Uuid,
    pub title: String,
    pub voice: Voice,
    pub chapters: Vec<Chapter>,
    pub structure_version: String,
}

#[derive(Serialize)]
pub struct LibraryBook {
    pub id: Uuid,
    pub title: String,
    pub chapters: usize,
    pub generated: usize,
}

#[derive(Clone, Serialize)]
pub struct Chapter {
    pub id: Uuid,
    pub book: Uuid,
    pub position: usize,
    pub title: String,
    pub revision: Uuid,
    pub voice: Option<Voice>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChapterInput {
    pub id: Option<Uuid>,
    pub revision: Option<Uuid>,
    pub title: String,
    pub text: Option<String>,
}

pub struct ChapterTitles {
    pub preface: &'static str,
    pub body: &'static str,
}

impl Default for ChapterTitles {
    fn default() -> Self {
        Self {
            preface: "前言",
            body: "正文",
        }
    }
}

pub fn title(value: &str) -> Result<String> {
    let value = value.trim();
    ensure!(
        !value.is_empty() && value.chars().count() <= 180,
        "标题须为 1 到 180 个字符"
    );
    Ok(value.to_owned())
}

fn content(text: &str) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 6 * 1024 * 1024,
        "正文不能为空且须小于 6 MiB"
    );
    ensure!(!text.contains('\0'), "正文包含无效的 NUL 字符");
    Ok(())
}

impl Studio {
    pub fn library(&self) -> Result<Vec<LibraryBook>> {
        let db = self.db.lock().unwrap();
        let mut statement = db.prepare("SELECT b.id, b.title, COUNT(c.id),
            COALESCE(SUM(EXISTS(SELECT 1 FROM jobs j WHERE j.chapter = c.id AND j.revision = c.revision AND j.whole = 1
                AND EXISTS(SELECT 1 FROM segments s WHERE s.job = j.id)
                AND NOT EXISTS(SELECT 1 FROM segments s WHERE s.job = j.id AND s.state NOT IN ('done', 'skipped')))), 0)
            FROM books b LEFT JOIN chapters c ON c.book = b.id AND c.archived = 0
            GROUP BY b.id ORDER BY b.rowid DESC")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
            ))
        })?;
        rows.map(|row| {
            let (id, title, chapters, generated) = row?;
            Ok(LibraryBook {
                id: id.parse()?,
                title,
                chapters,
                generated,
            })
        })
        .collect()
    }

    pub fn import(&self, title_text: &str, text: &str, titles: ChapterTitles) -> Result<Book> {
        let title_text = title(title_text)?;
        content(text)?;
        let sections = chapters(text, titles);
        ensure!(sections.len() <= 2000, "单本书最多 2000 章");
        let id = Uuid::new_v4();
        self.transaction(|db| {
            audio::atomic_write(
                &self.root.join(format!("books/{id}/source.txt")),
                text.as_bytes(),
            )?;
            db.execute(
                "INSERT INTO books (id, title) VALUES (?1, ?2)",
                params![id.to_string(), title_text],
            )?;
            for (position, (title_text, span)) in sections.into_iter().enumerate() {
                self.insert_chapter(db, id, position, &title_text, &text[span])?;
            }
            Ok(())
        })?;
        self.book(id)
    }

    fn insert_chapter(
        &self,
        db: &Connection,
        book: Uuid,
        position: usize,
        title_text: &str,
        text: &str,
    ) -> Result<()> {
        content(text)?;
        let chapter = Uuid::new_v4();
        let revision = Uuid::new_v4();
        db.execute("INSERT INTO chapters (id, book, position, title, revision) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![chapter.to_string(), book.to_string(), position, title(title_text)?, revision.to_string()])?;
        self.write_revision(db, book, chapter, revision, text)
    }

    fn write_revision(
        &self,
        db: &Connection,
        book: Uuid,
        chapter: Uuid,
        revision: Uuid,
        text: &str,
    ) -> Result<()> {
        let path = format!("books/{book}/text/{chapter}/{revision}.txt");
        audio::atomic_write(&self.root.join(&path), text.as_bytes())?;
        db.execute(
            "INSERT INTO revisions (id, chapter, path, sha256) VALUES (?1, ?2, ?3, ?4)",
            params![
                revision.to_string(),
                chapter.to_string(),
                path,
                audio::hash(text.as_bytes())
            ],
        )?;
        Ok(())
    }

    pub fn book(&self, id: Uuid) -> Result<Book> {
        read_book(&self.db.lock().unwrap(), id)
    }

    pub async fn delete_book(self: &App, id: Uuid) -> Result<()> {
        let staged = format!("{DELETED_BOOK_PREFIX}{id}");
        {
            let _export = self.export_lock.lock().await;
            let _writes = self.segment_writes.write().await;
            self.stage_book_deletion(id, &self.root.join("books").join(&staged))?;
        }
        let studio = self.clone();
        tokio::task::spawn_blocking(move || studio.purge_deleted_book(staged.as_ref()))
            .await
            .context(BookCleanupFailed)?
            .context(BookCleanupFailed)
    }

    fn stage_book_deletion(&self, id: Uuid, staged: &Path) -> Result<()> {
        let key = id.to_string();
        let path = self.root.join(format!("books/{id}"));
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM segments WHERE job IN (SELECT id FROM jobs WHERE book = ?1)",
            [&key],
        )?;
        tx.execute("DELETE FROM jobs WHERE book = ?1", [&key])?;
        tx.execute(
            "DELETE FROM revisions WHERE chapter IN (SELECT id FROM chapters WHERE book = ?1)",
            [&key],
        )?;
        tx.execute("DELETE FROM chapters WHERE book = ?1", [&key])?;
        tx.execute(
            "DELETE FROM audio WHERE json_extract(doc, '$.path') GLOB ?1",
            [format!("books/{id}/*")],
        )?;
        let removed = tx.execute("DELETE FROM books WHERE id = ?1", [&key])?;
        // Stage the directory before committing so a failed commit can restore it intact.
        let moved = if removed == 0 {
            false
        } else {
            match fs::rename(&path, staged) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => {
                    return Err(error).context("Could not move the book directory for deletion");
                }
            }
        };
        if let Err(error) = tx.commit() {
            if moved {
                fs::rename(staged, path).context("Could not restore the book directory")?;
            }
            return Err(error.into());
        }
        Ok(())
    }

    pub fn recover_book_deletions(&self) -> Result<()> {
        let dir = self.root.join("books");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).context("Could not read the books directory"),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_prefix(DELETED_BOOK_PREFIX))
                .and_then(|id| Uuid::parse_str(id).ok())
            else {
                continue;
            };
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let key = id.to_string();
            let exists: bool = self.db.lock().unwrap().query_row(
                "SELECT EXISTS(SELECT 1 FROM books WHERE id = ?1)",
                [&key],
                |row| row.get(0),
            )?;
            if exists {
                fs::rename(entry.path(), dir.join(key))
                    .context("Could not restore the book directory")?;
            } else if let Err(error) = self.purge_deleted_book(&name) {
                eprintln!(
                    "Could not remove deleted book directory {}: {}",
                    entry.path().display(),
                    crate::config::terminal_error(&error.into())
                );
            }
        }
        Ok(())
    }

    fn purge_deleted_book(&self, name: &OsStr) -> io::Result<()> {
        match fs::remove_dir_all(self.root.join("books").join(name)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn chapter(&self, id: Uuid) -> Result<Chapter> {
        let chapter = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT id, book, position, title, revision, voice
            FROM chapters WHERE id = ?1 AND archived = 0",
                [id.to_string()],
                chapter_row,
            )
            .optional()?
            .context("章节不存在")?;
        chapter_info(chapter)
    }

    pub fn text(&self, revision: Uuid) -> Result<String> {
        let (path, sha): (String, String) = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT path, sha256 FROM revisions WHERE id = ?1",
                [revision.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context("正文版本不存在")?;
        let text =
            std::fs::read_to_string(self.root.join(path)).context("章节文本文件缺失或无法读取")?;
        ensure!(audio::hash(text.as_bytes()) == sha, "章节文本校验失败");
        Ok(text)
    }

    pub fn edit(&self, chapter: Uuid, previous: Uuid, text: &str) -> Result<Chapter> {
        content(text)?;
        let item = self.chapter(chapter)?;
        ensure!(item.revision == previous, "正文已修改，请刷新后再编辑");
        if self.text(previous)? == text {
            return Ok(item);
        }
        let revision = Uuid::new_v4();
        self.transaction(|db| {
            let updated = db.execute("UPDATE chapters SET revision = ?1 WHERE id = ?2 AND revision = ?3 AND archived = 0",
                params![revision.to_string(), chapter.to_string(), previous.to_string()])?;
            ensure!(updated == 1, "正文已修改，请刷新后再编辑");
            self.write_revision(db, item.book, chapter, revision, text)
        })?;
        Ok(Chapter { revision, ..item })
    }

    pub fn structure(
        &self,
        book: Uuid,
        structure_version: &str,
        entries: Vec<ChapterInput>,
    ) -> Result<Book> {
        ensure!((1..=2000).contains(&entries.len()), "书籍须有 1 到 2000 章");
        self.transaction(|db| {
            let original = read_book(db, book)?;
            ensure!(
                original.structure_version == structure_version,
                "分章或正文已修改，请刷新后再编辑"
            );
            let mut unique = BTreeSet::new();
            let mut changes = Vec::with_capacity(entries.len());
            for entry in entries {
                let previous = entry
                    .id
                    .map(|id| {
                        original
                            .chapters
                            .iter()
                            .find(|chapter| chapter.id == id)
                            .context("分章包含无效章节")
                    })
                    .transpose()?;
                if let Some(previous) = previous {
                    ensure!(
                        unique.insert(previous.id) && entry.revision == Some(previous.revision),
                        "章节顺序或正文已修改，请刷新后再编辑"
                    );
                } else {
                    ensure!(entry.text.is_some(), "新章节缺少正文");
                }
                if let Some(text) = entry.text.as_deref() {
                    content(text)?;
                }
                changes.push((previous, title(&entry.title)?, entry.text));
            }
            db.execute("UPDATE chapters SET archived = 1 WHERE book = ?1", [book.to_string()])?;
            for (position, (previous, title_text, text)) in changes.into_iter().enumerate() {
                if let Some(previous) = previous {
                    let revision = if let Some(text) = text {
                        let id = Uuid::new_v4();
                        self.write_revision(db, book, previous.id, id, &text)?;
                        id
                    } else { previous.revision };
                    db.execute("UPDATE chapters SET archived = 0, title = ?1, position = ?2, revision = ?3 WHERE id = ?4",
                        params![title_text, position, revision.to_string(), previous.id.to_string()])?;
                } else {
                    self.insert_chapter(db, book, position, &title_text, &text.context("新章节缺少正文")?)?;
                }
            }
            read_book(db, book)
        })
    }

    pub fn set_voice(&self, id: Uuid, chapter: bool, voice: Option<&Voice>) -> Result<()> {
        let db = self.db.lock().unwrap();
        let count = if chapter {
            db.execute(
                "UPDATE chapters SET voice = ?1 WHERE id = ?2 AND archived = 0",
                params![voice.map(store::encode).transpose()?, id.to_string()],
            )?
        } else {
            db.execute(
                "UPDATE books SET voice = ?1 WHERE id = ?2",
                params![
                    store::encode(&voice.cloned().unwrap_or_default())?,
                    id.to_string()
                ],
            )?
        };
        ensure!(count == 1, "书籍或章节不存在");
        Ok(())
    }

    pub fn voice(
        &self,
        chapter: &Chapter,
        override_voice: Option<&Voice>,
    ) -> Result<Option<(Engine, Options)>> {
        let settings = self.settings();
        let book = self.book(chapter.book)?;
        let voice = override_voice.or(chapter.voice.as_ref());
        let book_engine = book.voice.engine.or(settings.default_engine);
        let Some(engine_id) = voice.and_then(|voice| voice.engine).or(book_engine) else {
            return Ok(None);
        };
        let mut engine = self.engine(engine_id)?.context("所选引擎不存在")?;
        if !settings.advanced && engine.openai.is_none() {
            if override_voice.is_some() {
                anyhow::bail!("请开启高级模式或选用 OpenAI 兼容引擎");
            }
            let Some(id) = settings.default_engine else {
                return Ok(None);
            };
            engine = self.engine(id)?.context("默认引擎不存在")?;
            if engine.openai.is_none() {
                return Ok(None);
            }
        }
        let options = if let Some(voice) = override_voice {
            voice.options.clone()
        } else {
            let mut options = if book_engine == Some(engine.id) {
                book.voice.options
            } else {
                Options::new()
            };
            if let Some(voice) = voice
                && engine.id == engine_id
            {
                options.extend(voice.options.clone());
            }
            options.retain(|name, _| engine.provider.options.contains_key(name));
            options
        };
        Ok(Some((engine, options)))
    }
}

type ChapterRow = (String, String, usize, String, String, Option<String>);

fn read_book(db: &Connection, id: Uuid) -> Result<Book> {
    let (title, raw): (String, String) = db
        .query_row(
            "SELECT title, voice FROM books WHERE id = ?1",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .context("书籍不存在")?;
    let voice = serde_json::from_str(&raw)?;
    let mut statement = db.prepare(
        "SELECT id, book, position, title, revision, voice FROM chapters
        WHERE book = ?1 AND archived = 0 ORDER BY position",
    )?;
    let chapters: Vec<Chapter> = statement
        .query_map([id.to_string()], chapter_row)?
        .map(|row| chapter_info(row?))
        .collect::<Result<_>>()?;
    let structure: Vec<_> = chapters
        .iter()
        .map(|chapter| {
            (
                chapter.id,
                chapter.position,
                &chapter.title,
                chapter.revision,
            )
        })
        .collect();
    let structure_version = audio::hash(&serde_json::to_vec(&structure)?);
    Ok(Book {
        id,
        title,
        voice,
        chapters,
        structure_version,
    })
}

fn chapter_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChapterRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn chapter_info(row: ChapterRow) -> Result<Chapter> {
    Ok(Chapter {
        id: row.0.parse()?,
        book: row.1.parse()?,
        position: row.2,
        title: row.3,
        revision: row.4.parse()?,
        voice: row
            .5
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
    })
}

fn chapters(text: &str, titles: ChapterTitles) -> Vec<(String, Range<usize>)> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:第\s*[零〇一二三四五六七八九十百千万两0-9]+\s*[章节回卷部篇](?:\s*.*)?|chapter\s+[0-9ivxlcdm]+(?:[[:punct:][:space:]].*)?|序章|楔子|尾声|后记)$").unwrap()
    });
    let mut headings = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let label = line
            .trim()
            .trim_start_matches('\u{feff}')
            .trim_start_matches('#')
            .trim();
        if label.chars().count() <= 120 && HEADING.is_match(label) {
            headings.push((label.to_owned(), offset));
        }
        offset += line.len();
    }
    if let Some((_, start)) = headings.first_mut() {
        if *start > 0 && !text[..*start].trim().is_empty() {
            headings.insert(0, (titles.preface.into(), 0));
        } else {
            *start = 0;
        }
    } else {
        headings.push((titles.body.into(), 0));
    }
    headings
        .iter()
        .enumerate()
        .map(|(index, (name, start))| {
            (
                name.clone(),
                *start
                    ..headings
                        .get(index + 1)
                        .map_or(text.len(), |(_, start)| *start),
            )
        })
        .collect()
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Segmentation {
    pub max_enabled: bool,
    pub max_chars: usize,
    pub merge_enabled: bool,
    pub short_chars: usize,
}

impl Default for Segmentation {
    fn default() -> Self {
        Self {
            max_enabled: true,
            max_chars: 1_000,
            merge_enabled: true,
            short_chars: 5,
        }
    }
}

impl Segmentation {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.max_chars > 0,
            "Maximum segment length must be greater than zero."
        );
        ensure!(
            self.short_chars > 0,
            "The short segment threshold must be greater than zero."
        );
        Ok(())
    }
}

pub fn segments(
    text: &str,
    provider_max_units: usize,
    settings: Segmentation,
    fits: impl Fn(&str) -> Result<bool>,
) -> Result<Vec<Range<usize>>> {
    static PARAGRAPH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:\r?\n[ \t]*){2,}").unwrap());
    static SENTENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"[。！？!?…][”’」』）》）"']*|\.[”’」』）》）"']*(?:\s+|$)"#).unwrap()
    });
    static PAUSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[，,、；;：:]|\r?\n").unwrap());
    let max_chars = if settings.max_enabled {
        settings.max_chars
    } else {
        usize::MAX
    };
    let search_limit = max_chars.min(provider_max_units);
    let ends = PARAGRAPH
        .find_iter(text)
        .map(|part| part.end())
        .chain(std::iter::once(text.len()));
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut start = 0;
    for end in ends {
        if end == start {
            continue;
        }
        let paragraph = &text[start..end];
        if paragraph.chars().take(max_chars.saturating_add(1)).count() <= max_chars
            && fits(paragraph)?
        {
            ranges.push(start..end);
        } else {
            let sentences = SENTENCE
                .find_iter(paragraph)
                // A period still fits if the whitespace confirming it as punctuation does not.
                .map(|part| start + part.start() + part.as_str().trim_end().len())
                .collect::<Vec<_>>();
            let pauses = PAUSE
                .find_iter(paragraph)
                .map(|part| start + part.end())
                .collect::<Vec<_>>();
            let boundaries: Vec<_> = paragraph
                .char_indices()
                .map(|(at, _)| start + at)
                .chain(std::iter::once(end))
                .collect();
            let mut cursor = 0;
            while cursor + 1 < boundaries.len() {
                let from = boundaries[cursor];
                let mut low = cursor + 1;
                let cap = low.saturating_add(max_chars).min(boundaries.len());
                let mut high = low.saturating_add(search_limit).min(cap);
                while high < cap && fits(&text[from..boundaries[high - 1]])? {
                    // A rendered body limit need not correspond to the number of source characters.
                    low = high;
                    high = cursor
                        .saturating_add((high - cursor).saturating_mul(2))
                        .min(cap);
                }
                while low < high {
                    let middle = low + (high - low) / 2;
                    if fits(&text[from..boundaries[middle]])? {
                        low = middle + 1;
                    } else {
                        high = middle;
                    }
                }
                ensure!(
                    low > cursor + 1,
                    "输入限制太小，放不下一个字符或必要的请求字段"
                );
                let hard_end = boundaries[low - 1];
                let next = if hard_end == end {
                    end
                } else {
                    let last_boundary = |ends: &[usize]| {
                        let upto = ends.partition_point(|&at| at <= hard_end);
                        upto.checked_sub(1)
                            .map(|last| ends[last])
                            .filter(|&at| at > from && !text[from..at].trim().is_empty())
                    };
                    last_boundary(&sentences)
                        .or_else(|| last_boundary(&pauses))
                        .unwrap_or(hard_end)
                };
                ranges.push(from..next);
                cursor = boundaries
                    .binary_search(&next)
                    .expect("sentence ends fall on character boundaries");
            }
        }
        start = end;
    }
    if !settings.merge_enabled {
        return Ok(ranges);
    }

    let mut merged: Vec<Range<usize>> = Vec::new();
    let mut previous_short = false;
    let mut previous_chars = 0usize;
    for range in ranges {
        let original = &text[range.clone()];
        let spoken = original.trim();
        let short = !spoken.is_empty()
            && spoken.chars().take(settings.short_chars).count() < settings.short_chars;
        let chars = original.chars().count();
        if short
            && previous_short
            && previous_chars.saturating_add(chars) <= max_chars
            && let Some(previous) = merged.last_mut()
            && fits(&text[previous.start..range.end])?
        {
            previous.end = range.end;
            previous_chars += chars;
        } else {
            merged.push(range);
            previous_chars = chars;
        }
        previous_short = short;
    }
    Ok(merged)
}
