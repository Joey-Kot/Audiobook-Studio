use crate::{
    audio::{self, Audio},
    books::{self, Chapter, Voice},
    provider::{Checkpoint, Engine, Options, RequestContext},
    store::{self, App, Studio},
    wire,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Params, params};
use serde::Serialize;
use std::{collections::HashMap, ops::Range, time::Duration};
use uuid::Uuid;

const UNKNOWN_RESULT: &str = "有片段的厂商结果未知，请先在原任务中继续查询或确认重试";
const OTHER_UNKNOWN_SEGMENT: &str = "EXISTS(SELECT 1 FROM segments submitted
    WHERE submitted.cache_key = waiting.cache_key AND submitted.job != waiting.job
        AND submitted.state = 'unknown')";
const RESUMABLE_SUBMISSION: &str = "s.checkpoint IS NOT NULL
    AND s.state IN ('queued', 'failed')";

#[derive(Serialize)]
pub struct Span {
    index: usize,
    start: usize,
    end: usize,
    text: String,
    audio: Option<Uuid>,
    silent: bool,
}

#[derive(Serialize)]
pub struct ChapterView {
    chapter: Chapter,
    text: String,
    engine: Option<Uuid>,
    options: Options,
    spans: Vec<Span>,
    plan_error: Option<String>,
    job: Option<Job>,
}

#[derive(Serialize)]
pub struct Job {
    id: Uuid,
    chapter: Uuid,
    revision: Uuid,
    engine: Uuid,
    stopped: bool,
    total: usize,
    done: usize,
    active: bool,
    segments: Vec<JobSegment>,
}

#[derive(Serialize)]
pub struct JobSegment {
    index: usize,
    state: String,
    error: Option<String>,
    audio: Option<Uuid>,
    resumable: bool,
}

struct Plan {
    chapter: Chapter,
    text: String,
    engine: Engine,
    options: Options,
    prior_options: Vec<Options>,
    ranges: Vec<Range<usize>>,
}

impl Plan {
    fn new(studio: &Studio, chapter: Chapter, voice: Option<&Voice>) -> Result<Option<Self>> {
        let Some((engine, supplied)) = studio.voice(&chapter, voice)? else {
            return Ok(None);
        };
        let options = engine.provider.options(&supplied)?;
        Self::build(studio, chapter, engine, options).map(Some)
    }

    fn build(studio: &Studio, chapter: Chapter, engine: Engine, options: Options) -> Result<Self> {
        let text = studio.text(chapter.revision)?;
        let ranges = books::segments(
            &text,
            engine.provider.input_limit.max_exclusive,
            studio.settings().segmentation,
            |sample| engine.provider.fits(sample, &options),
        )?;
        ensure!(
            ranges.len() <= 20_000,
            "当前章节片段过多，请拆成多章或调整 Provider 的输入上限"
        );
        // Browser form values can serialize 1.0 as 1. Reuse keys from equivalent saved jobs.
        let prior_options = if options.values().any(serde_json::Value::is_number) {
            store::list::<Options>(
                &studio.db.lock().unwrap(),
                "SELECT DISTINCT options FROM jobs WHERE chapter = ?1 AND version = ?2 AND options != ?3",
                params![chapter.id.to_string(), engine.version.to_string(), store::encode(&options)?],
            )?
            .into_iter()
            .filter(|stored| engine.provider.equivalent_options(&options, stored))
            .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            chapter,
            text,
            engine,
            options,
            prior_options,
            ranges,
        })
    }

    fn keys(&self, span: &Range<usize>) -> Result<Vec<String>> {
        let text = &self.text[span.clone()];
        std::iter::once(&self.options)
            .chain(&self.prior_options)
            .map(|options| {
                let key = (self.chapter.id, self.engine.version, options, text);
                Ok(audio::hash(&serde_json::to_vec(&key)?))
            })
            .collect()
    }

    fn spans(&self, studio: &Studio) -> Result<Vec<Span>> {
        self.ranges
            .iter()
            .enumerate()
            .map(|(index, span)| {
                let text = &self.text[span.clone()];
                let silent = text.trim().is_empty();
                let audio = if silent {
                    None
                } else {
                    studio.cached(&self.keys(span)?)?.map(|(_, file)| file.id)
                };
                Ok(Span {
                    index,
                    start: span.start,
                    end: span.end,
                    text: text.to_owned(),
                    audio,
                    silent,
                })
            })
            .collect()
    }

    fn files(&self, studio: &Studio) -> Result<Option<Vec<Audio>>> {
        let mut files = Vec::new();
        for span in &self.ranges {
            if self.text[span.clone()].trim().is_empty() {
                continue;
            }
            let Some((_, file)) = studio.cached(&self.keys(span)?)? else {
                return Ok(None);
            };
            files.push(file);
        }
        Ok((!files.is_empty()).then_some(files))
    }
}

pub fn chapter_view(studio: &Studio, id: Uuid, voice: Option<&Voice>) -> Result<ChapterView> {
    let chapter = studio.chapter(id)?;
    let (text, engine, options, spans, plan_error) = match studio.voice(&chapter, voice)? {
        Some((engine, supplied)) => {
            let id = Some(engine.id);
            match engine
                .provider
                .options(&supplied)
                .and_then(|options| Plan::build(studio, chapter.clone(), engine, options))
            {
                Ok(plan) => {
                    let spans = plan.spans(studio)?;
                    (plan.text, id, plan.options, spans, None)
                }
                Err(error) => (
                    studio.text(chapter.revision)?,
                    id,
                    supplied,
                    Vec::new(),
                    Some(wire::redact(&format!("{error:#}"))),
                ),
            }
        }
        None => (
            studio.text(chapter.revision)?,
            None,
            Options::new(),
            Vec::new(),
            None,
        ),
    };
    let job = chapter_job(studio, &chapter)?;
    Ok(ChapterView {
        chapter,
        text,
        engine,
        options,
        spans,
        plan_error,
        job,
    })
}

pub fn chapter_job(studio: &Studio, chapter: &Chapter) -> Result<Option<Job>> {
    let db = studio.db.lock().unwrap();
    let job_id = db
        .query_row(
            &format!("WITH candidates AS (
                SELECT j.id, j.revision, j.rowid,
                    EXISTS(SELECT 1 FROM segments s WHERE s.job = j.id
                        AND (s.state = 'running' OR (j.stopped = 0 AND s.state = 'queued'))) AS active,
                    EXISTS(SELECT 1 FROM segments s WHERE s.job = j.id AND s.state = 'unknown') AS uncertain,
                    EXISTS(SELECT 1 FROM segments s WHERE s.job = j.id AND {RESUMABLE_SUBMISSION}) AS resumable
                FROM jobs j WHERE j.chapter = ?1
            )
            SELECT id FROM candidates WHERE revision = ?2 OR active OR uncertain OR resumable
            ORDER BY active DESC, uncertain DESC, resumable DESC, rowid DESC LIMIT 1"),
            params![chapter.id.to_string(), chapter.revision.to_string()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    job_id.map(|id| load_job(&db, id.parse()?)).transpose()
}

pub fn enqueue(
    studio: &Studio,
    chapter: Uuid,
    revision: Uuid,
    voice: Option<&Voice>,
    index: Option<usize>,
    force: bool,
    expected_range: Option<[usize; 2]>,
) -> Result<Job> {
    let chapter = studio.chapter(chapter)?;
    ensure!(chapter.revision == revision, "正文已修改，请重新加载片段");
    let plan = Plan::new(studio, chapter, voice)?.context("请先选择一个语音引擎")?;
    if let Some(index) = index {
        let range = plan.ranges.get(index).context("片段不存在")?;
        ensure!(
            expected_range.is_none_or(|expected| expected == [range.start, range.end]),
            "分段已变化，请重新加载片段"
        );
    }
    let job = PreparedJob::new(studio, plan, index, force)?;
    let id = studio.transaction(|db| job.insert(db))?;
    studio.notify();
    load(studio, id)
}

struct PendingSegment {
    index: usize,
    range: Range<usize>,
    keys: Vec<String>,
    cached: Option<(String, Audio)>,
    silent: bool,
}

struct PreparedJob {
    plan: Plan,
    segments: Vec<PendingSegment>,
    whole: bool,
}

impl PreparedJob {
    fn new(studio: &Studio, plan: Plan, index: Option<usize>, force: bool) -> Result<Self> {
        let mut segments = Vec::new();
        for (position, range) in plan.ranges.iter().enumerate() {
            if index.is_some_and(|index| index != position) {
                continue;
            }
            let keys = plan.keys(range)?;
            let silent = plan.text[range.clone()].trim().is_empty();
            let cached = if force || silent {
                None
            } else {
                studio.cached(&keys)?
            };
            segments.push(PendingSegment {
                index: position,
                range: range.clone(),
                keys,
                cached,
                silent,
            });
        }
        ensure!(!segments.is_empty(), "当前章节没有可生成的片段");
        Ok(Self {
            plan,
            segments,
            whole: index.is_none(),
        })
    }

    fn insert(self, db: &Connection) -> Result<Uuid> {
        let Self {
            plan,
            segments,
            whole,
        } = self;
        let current: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM chapters WHERE id = ?1 AND revision = ?2 AND archived = 0)",
            params![plan.chapter.id.to_string(), plan.chapter.revision.to_string()],
            |row| row.get(0),
        )?;
        ensure!(current, "正文已修改，请重新加载片段");
        let engine_exists: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM engines WHERE id = ?1)",
            [plan.engine.id.to_string()],
            |row| row.get(0),
        )?;
        ensure!(engine_exists, "语音引擎已删除，请重新选择");
        ensure!(
            !chapter_active(db, plan.chapter.id)?,
            "当前章节已有任务执行或等待中"
        );
        let concurrency = plan.engine.provider.concurrency.unwrap_or(u32::MAX);
        let job_id = Uuid::new_v4();
        let job = job_id.to_string();
        db.execute("INSERT INTO jobs (id, book, chapter, revision, engine, version, concurrency, options, whole)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)", params![
            job, plan.chapter.book.to_string(), plan.chapter.id.to_string(),
            plan.chapter.revision.to_string(), plan.engine.id.to_string(), plan.engine.version.to_string(),
            concurrency, store::encode(&plan.options)?, whole])?;
        for PendingSegment {
            index,
            range,
            keys,
            cached,
            silent,
        } in segments
        {
            if cached.is_none() && !silent {
                let unknown: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM segments WHERE state = 'unknown'
                    AND cache_key IN (SELECT value FROM json_each(?1)))",
                    [store::encode(&keys)?],
                    |row| row.get(0),
                )?;
                ensure!(!unknown, "{UNKNOWN_RESULT}");
            }
            let state = if silent {
                "skipped"
            } else if cached.is_some() {
                "done"
            } else {
                "queued"
            };
            let key = cached.as_ref().map_or(&keys[0], |(key, _)| key);
            db.execute("INSERT INTO segments (job, idx, start, end, segment, attempt, cache_key, state, audio)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)", params![job,
                index, range.start, range.end, location_id(key)?, Uuid::new_v4().to_string(),
                key, state, cached.as_ref().map(|(_, audio)| audio.id.to_string())])?;
        }
        Ok(job_id)
    }
}

fn chapter_active(db: &Connection, chapter: Uuid) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs j JOIN segments s ON j.id = s.job
            WHERE j.chapter = ?1 AND (s.state = 'running' OR (j.stopped = 0 AND s.state = 'queued')))",
        [chapter.to_string()],
        |row| row.get(0),
    )?)
}

#[derive(Default, Serialize)]
pub struct BatchResult {
    submitted: usize,
    complete: usize,
    active: usize,
    issues: Vec<BatchIssue>,
}

#[derive(Serialize)]
struct BatchIssue {
    chapter: Uuid,
    title: String,
    error: String,
}

enum BatchSkip {
    Complete,
    Active,
}

fn batch_skip(db: &Connection, chapter: &Chapter) -> Result<Option<BatchSkip>> {
    let (complete, unknown, resumable, stopped): (bool, bool, bool, bool) = db.query_row(
        &format!("SELECT {},
            EXISTS(SELECT 1 FROM jobs j JOIN segments s ON s.job = j.id
                WHERE j.chapter = c.id AND s.state = 'unknown'),
            EXISTS(SELECT 1 FROM jobs j JOIN segments s ON s.job = j.id
                WHERE j.chapter = c.id AND {RESUMABLE_SUBMISSION}),
            EXISTS(SELECT 1 FROM jobs j JOIN segments s ON s.job = j.id
                WHERE j.chapter = c.id AND j.stopped != 0
                    AND j.rowid = (SELECT MAX(rowid) FROM jobs WHERE chapter = c.id AND revision = c.revision)
                    AND s.state IN ('queued', 'failed', 'blocked'))
            FROM chapters c WHERE c.id = ?1 AND c.revision = ?2 AND c.archived = 0",
            books::CHAPTER_COMPLETE),
        params![chapter.id.to_string(), chapter.revision.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).optional()?.context("正文已修改，请重新加载片段")?;
    if complete {
        return Ok(Some(BatchSkip::Complete));
    }
    if chapter_active(db, chapter.id)? {
        return Ok(Some(BatchSkip::Active));
    }
    ensure!(!unknown, "{UNKNOWN_RESULT}");
    ensure!(!resumable, "本章有已提交的厂商任务，请继续原任务");
    ensure!(!stopped, "当前章节有已停止的任务，请在本章继续任务");
    Ok(None)
}

fn enqueue_book_chapter(
    studio: &Studio,
    chapter: &Chapter,
    defaults: &Voice,
) -> Result<Option<BatchSkip>> {
    if let Some(skip) = batch_skip(&studio.db.lock().unwrap(), chapter)? {
        return Ok(Some(skip));
    }
    let (engine, supplied) = studio
        .chapter_voice_with_defaults(chapter, defaults, None)?
        .context("请先选择一个语音引擎")?;
    let options = engine.provider.options(&supplied)?;
    let plan = Plan::build(studio, chapter.clone(), engine, options)?;
    let job = PreparedJob::new(studio, plan, None, false)?;
    studio.transaction(|db| {
        // Generation, editing and dispatch can change the chapter while its plan is prepared.
        if let Some(skip) = batch_skip(db, chapter)? {
            return Ok(Some(skip));
        }
        job.insert(db)?;
        Ok(None)
    })
}

pub fn enqueue_book(studio: &Studio, id: Uuid) -> Result<BatchResult> {
    // Keep the chapter order and saved overrides from this snapshot. Each job is validated at insert.
    let book = studio.book(id)?;
    let mut result = BatchResult::default();
    for chapter in &book.chapters {
        match enqueue_book_chapter(studio, chapter, &book.voice) {
            Ok(None) => {
                result.submitted += 1;
                studio.notify();
            }
            Ok(Some(BatchSkip::Complete)) => result.complete += 1,
            Ok(Some(BatchSkip::Active)) => result.active += 1,
            Err(error) => result.issues.push(BatchIssue {
                chapter: chapter.id,
                title: chapter.title.clone(),
                error: wire::diagnostic(&format!("{error:#}"), 400),
            }),
        }
    }
    Ok(result)
}

fn location_id(key: &str) -> Result<String> {
    Ok(Uuid::from_slice(&hex::decode(&key[..32])?)?.to_string())
}

pub fn load(studio: &Studio, id: Uuid) -> Result<Job> {
    load_job(&studio.db.lock().unwrap(), id)
}

fn load_job(db: &Connection, id: Uuid) -> Result<Job> {
    let (chapter, revision, engine, stopped): (String, String, String, bool) = db
        .query_row(
            "SELECT chapter, revision, engine, stopped FROM jobs WHERE id = ?1",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .context("任务不存在")?;
    let mut statement = db.prepare(
        "SELECT idx, state, error, audio, checkpoint IS NOT NULL
        FROM segments WHERE job = ?1 ORDER BY idx",
    )?;
    let segments = statement
        .query_map([id.to_string()], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get(4)?,
            ))
        })?
        .map(|row| {
            let (index, state, error, audio, resumable) = row?;
            Ok(JobSegment {
                index,
                state,
                error,
                audio: audio.map(|id| id.parse()).transpose()?,
                resumable,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let done = segments
        .iter()
        .filter(|part| matches!(part.state.as_str(), "done" | "skipped"))
        .count();
    let active = segments
        .iter()
        .any(|part| part.state == "running" || (!stopped && part.state == "queued"));
    Ok(Job {
        id,
        chapter: chapter.parse()?,
        revision: revision.parse()?,
        engine: engine.parse()?,
        stopped,
        total: segments.len(),
        done,
        active,
        segments,
    })
}

pub fn stop(studio: &Studio, id: Uuid) -> Result<Job> {
    studio.db.lock().unwrap().execute(
        "UPDATE jobs SET stopped = 1 WHERE id = ?1",
        [id.to_string()],
    )?;
    studio.notify();
    load(studio, id)
}

pub fn retry(studio: &Studio, id: Uuid, allow_unknown: bool) -> Result<Job> {
    studio.transaction(|db| {
        let job = id.to_string();
        let other: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM jobs a JOIN jobs b ON b.chapter = a.chapter
            JOIN segments s ON s.job = b.id WHERE a.id = ?1 AND a.id != b.id AND
                (s.state = 'running' OR (b.stopped = 0 AND s.state = 'queued')))",
            [&job], |row| row.get(0))?;
        ensure!(!other, "本章已有另一个任务执行或等待中");
        let conflict: bool = db.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM segments waiting WHERE waiting.job = ?1
                AND waiting.state IN ('queued', 'failed') AND waiting.checkpoint IS NULL
                AND {OTHER_UNKNOWN_SEGMENT})"),
            [&job],
            |row| row.get(0),
        )?;
        ensure!(!conflict, "{UNKNOWN_RESULT}");
        db.execute("UPDATE segments SET state = 'queued', ready_at = 0, retries = 0, error = NULL,
            attempt = CASE WHEN state = 'failed' AND checkpoint IS NULL THEN lower(hex(randomblob(16))) ELSE attempt END
            WHERE job = ?1 AND (state = 'failed' OR (state = 'unknown' AND (?2 OR checkpoint IS NOT NULL)))",
            params![job, allow_unknown])?;
        db.execute("UPDATE jobs SET stopped = 0 WHERE id = ?1", [&job])?;
        Ok(())
    })?;
    studio.notify();
    load(studio, id)
}

pub async fn export(studio: &Studio, chapter: Uuid, voice: Option<&Voice>) -> Result<Audio> {
    let _guard = studio.export_lock.lock().await;
    let chapter = studio.chapter(chapter)?;
    let (engine, supplied) = studio.voice(&chapter, voice)?.context("请先选择语音引擎")?;
    let options = engine.provider.options(&supplied)?;
    let plan = Plan::build(studio, chapter.clone(), engine.clone(), options.clone());
    let current = match &plan {
        Ok(plan) => plan.files(studio)?,
        Err(_) => None,
    };
    let files = if let Some(files) = current {
        files
    } else if let Some(files) = finished_files(studio, &chapter, Some((&engine, &options)))? {
        files
    } else {
        plan?;
        anyhow::bail!("当前章节还有片段未生成或音频文件损坏");
    };
    let name = audio::chapter_filename(chapter.position, &chapter.title);
    let audio = audio::export(&studio.root, chapter.book, &name, files).await?;
    studio.save_artifact(&audio)?;
    Ok(audio)
}

fn finished_files(
    studio: &Studio,
    chapter: &Chapter,
    voice: Option<(&Engine, &Options)>,
) -> Result<Option<Vec<Audio>>> {
    let version = voice.map(|(engine, _)| engine.version.to_string());
    let candidates: Vec<(String, String)> = {
        let db = studio.db.lock().unwrap();
        let mut statement = db.prepare(
            "SELECT j.id, j.options FROM jobs j WHERE j.chapter = ?1 AND j.revision = ?2 AND j.whole = 1
             AND (?3 IS NULL OR j.version = ?3)
             AND NOT EXISTS(SELECT 1 FROM segments s WHERE s.job = j.id AND s.state NOT IN ('done', 'skipped'))
             ORDER BY j.rowid DESC",
        )?;
        statement
            .query_map(
                params![
                    chapter.id.to_string(),
                    chapter.revision.to_string(),
                    version,
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?
    };
    for (job, stored) in candidates {
        if let Some((engine, options)) = voice
            && !engine
                .provider
                .equivalent_options(options, &serde_json::from_str(&stored)?)
        {
            continue;
        }
        let keys: Vec<String> = {
            let db = studio.db.lock().unwrap();
            let mut statement = db.prepare(
                "SELECT cache_key FROM segments WHERE job = ?1 AND state = 'done' ORDER BY idx",
            )?;
            statement
                .query_map([job], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut files = Vec::with_capacity(keys.len());
        for key in &keys {
            let Some((_, file)) = studio.cached(std::slice::from_ref(key))? else {
                break;
            };
            files.push(file);
        }
        if !files.is_empty() && files.len() == keys.len() {
            return Ok(Some(files));
        }
    }
    Ok(None)
}

#[derive(Serialize)]
pub struct Archive {
    pub id: Uuid,
    pub chapters: usize,
}

pub async fn export_book(studio: &Studio, book: Uuid) -> Result<Archive> {
    let _guard = studio.export_lock.lock().await;
    let mut chapters = Vec::new();
    for chapter in studio.book(book)?.chapters {
        let files = match finished_files(studio, &chapter, None)? {
            Some(files) => Some(files),
            // A chapter can also be assembled from individually generated segments.
            None => match Plan::new(studio, chapter.clone(), None) {
                Ok(Some(plan)) => plan.files(studio)?,
                _ => None,
            },
        };
        if let Some(files) = files {
            chapters.push((
                audio::chapter_filename(chapter.position, &chapter.title),
                files,
            ));
        }
    }
    ensure!(!chapters.is_empty(), "这本书还没有完整生成的章节音频");
    let archive = Archive {
        id: Uuid::new_v4(),
        chapters: chapters.len(),
    };
    let path = studio.root.join(audio::bundle_path(book, archive.id));
    audio::bundle(&studio.root, path, chapters).await?;
    Ok(archive)
}

struct Task {
    job: String,
    idx: usize,
    start: usize,
    end: usize,
    attempt: Uuid,
    base: String,
    cache_key: String,
    checkpoint: Option<Checkpoint>,
    revision: Uuid,
    engine: Engine,
    options: Options,
    retries: u32,
}

const SELECT: &str = "SELECT s.job, s.idx, s.start, s.end, s.attempt, j.book, s.segment,
    s.cache_key, s.checkpoint, j.revision, v.doc, j.options, s.retries
    FROM segments s JOIN jobs j ON s.job = j.id JOIN versions v ON j.version = v.id";

fn tasks(db: &Connection, condition: &str, bindings: impl Params) -> Result<Vec<Task>> {
    let mut statement = db.prepare(&format!("{SELECT} {condition}"))?;
    let rows = statement.query_map(bindings, |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, String>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, String>(11)?,
            row.get(12)?,
        ))
    })?;
    rows.map(|row| {
        let (
            job,
            idx,
            start,
            end,
            attempt,
            book,
            segment,
            cache_key,
            checkpoint,
            revision,
            engine,
            options,
            retries,
        ) = row?;
        let attempt: Uuid = attempt.parse()?;
        Ok(Task {
            job,
            idx,
            start,
            end,
            attempt,
            base: format!("books/{book}/audio/{segment}/{attempt}"),
            cache_key,
            checkpoint: checkpoint
                .map(|raw| serde_json::from_str(&raw))
                .transpose()?,
            revision: revision.parse()?,
            engine: serde_json::from_str(&engine)?,
            options: serde_json::from_str(&options)?,
            retries,
        })
    })
    .collect()
}

fn claim(studio: &Studio, active_engines: &[Uuid]) -> Result<Option<Task>> {
    let active_engines = serde_json::to_string(active_engines)?;
    studio.transaction(|db| {
        let task = tasks(db, "WHERE s.state = 'queued' AND s.ready_at <= CAST(unixepoch('subsec') * 1000 AS INTEGER) AND j.stopped = 0
            AND (SELECT COUNT(*) FROM json_each(?1) WHERE value = j.engine) < j.concurrency
            AND NOT EXISTS(SELECT 1 FROM segments w WHERE w.state = 'running' AND w.cache_key = s.cache_key)
            AND NOT EXISTS(SELECT 1 FROM segments w WHERE w.state = 'queued' AND w.cache_key = s.cache_key
                AND w.job = s.job AND w.idx < s.idx)
            ORDER BY j.rowid, s.idx LIMIT 1", [&active_engines])?.pop();
        if let Some(task) = &task {
            db.execute("UPDATE segments SET state = 'running', error = NULL WHERE job = ?1 AND idx = ?2",
                params![task.job, task.idx])?;
        }
        Ok(task)
    })
}

fn done(studio: &Studio, task: &Task, audio: &Audio) -> Result<()> {
    studio.transaction(|db| {
        store::put_audio(db, audio, Some(&task.cache_key))?;
        db.execute(
            "UPDATE segments SET state = 'done', audio = ?1, error = NULL, checkpoint = NULL
            WHERE job = ?2 AND (idx = ?3 OR (
                cache_key = ?4 AND (state = 'blocked' OR (state = 'queued' AND checkpoint IS NULL AND retries = 0))
            ))",
            params![audio.id.to_string(), task.job, task.idx, task.cache_key],
        )?;
        Ok(())
    })?;
    studio.notify();
    Ok(())
}

async fn run(studio: &Studio, task: &Task, has_checkpoint: &mut bool) -> Result<()> {
    let text = studio.text(task.revision)?;
    let sample = text.get(task.start..task.end).context("片段原文范围无效")?;
    let id = task.attempt.to_string();
    let tokens = studio.tokens(
        &task.engine.credentials,
        &task.engine.provider.required_credentials(),
    )?;
    let bytes = studio
        .executor()
        .synthesize(
            &task.engine,
            RequestContext {
                text: sample,
                options: &task.options,
                tokens: &tokens,
                id: &id,
                resume: task.checkpoint.clone(),
            },
            |checkpoint| {
                studio.db.lock().unwrap().execute(
                    "UPDATE segments SET checkpoint = ?1 WHERE job = ?2 AND idx = ?3",
                    params![store::encode(&checkpoint)?, task.job, task.idx],
                )?;
                *has_checkpoint = true;
                Ok(())
            },
        )
        .await?;
    let _write = studio.segment_writes.read().await;
    let job_exists: bool = studio.db.lock().unwrap().query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs WHERE id = ?1)",
        [&task.job],
        |row| row.get(0),
    )?;
    if !job_exists {
        return Ok(());
    }
    let artifact = audio::save(&studio.root, &task.base, task.attempt, bytes).await?;
    done(studio, task, &artifact)
}

fn block_duplicate_submissions(db: &rusqlite::Connection, job: Option<&str>) -> Result<()> {
    db.execute(
        "UPDATE segments AS waiting SET state = 'blocked'
        WHERE waiting.state = 'queued' AND waiting.checkpoint IS NULL
            AND (?1 IS NULL OR waiting.job = ?1)
            AND EXISTS (SELECT 1 FROM segments AS submitted
                WHERE submitted.cache_key = waiting.cache_key AND submitted.job = waiting.job
                    AND submitted.state = 'unknown')",
        [job],
    )?;
    Ok(())
}

fn status(
    studio: &Studio,
    task: &Task,
    state: &str,
    message: &str,
    retry_delay: Option<Duration>,
) -> Result<()> {
    let delay_ms = retry_delay.map(|delay| delay.as_millis() as i64);
    studio.transaction(|db| {
        db.execute(
            "UPDATE segments SET state = ?1, error = ?2,
            ready_at = COALESCE(CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?3, 0),
            retries = retries + (?3 IS NOT NULL) WHERE job = ?4 AND idx = ?5",
            params![state, message, delay_ms, task.job, task.idx],
        )?;
        if state == "unknown" {
            block_duplicate_submissions(db, Some(&task.job))?;
        }
        Ok(())
    })?;
    studio.notify();
    Ok(())
}

async fn process(studio: &Studio, task: &Task) -> Result<()> {
    let mut has_checkpoint = task.checkpoint.is_some();
    if let Err(error) = run(studio, task, &mut has_checkpoint).await {
        let message = wire::diagnostic(&format!("{error:#}"), 400);
        if error.is::<crate::provider::TerminalFailure>() {
            studio.db.lock().unwrap().execute(
                "UPDATE segments SET checkpoint = NULL WHERE job = ?1 AND idx = ?2",
                params![task.job, task.idx],
            )?;
        }
        let safely_repeatable =
            has_checkpoint || task.engine.provider.request.idempotency_header.is_some();
        if let Some(wait) =
            studio
                .settings()
                .network
                .retry_wait(task.retries, &error, safely_repeatable)
        {
            return status(studio, task, "queued", &message, Some(wait));
        }
        let state = if wire::is_uncertain(&error) {
            "unknown"
        } else {
            "failed"
        };
        status(studio, task, state, &message, None)?;
    }
    Ok(())
}

pub async fn start(studio: App) -> Result<()> {
    let interrupted = tasks(&studio.db.lock().unwrap(), "WHERE s.state = 'running'", [])?;
    for task in interrupted {
        if let Some(audio) = audio::recover(&studio.root, &task.base, task.attempt).await? {
            done(&studio, &task, &audio)?;
        } else if task.checkpoint.is_some()
            || task.engine.provider.request.idempotency_header.is_some()
        {
            status(&studio, &task, "queued", "正在恢复厂商任务", None)?;
        } else {
            status(
                &studio,
                &task,
                "unknown",
                "上次请求结果未知，请确认是否重新提交",
                None,
            )?;
        }
    }
    studio.transaction(|db| {
        block_duplicate_submissions(db, None)?;
        // Pause conflicts already queued by an earlier process before dispatch starts.
        db.execute(
            &format!(
                "UPDATE jobs SET stopped = 1 WHERE stopped = 0 AND id IN (
                    SELECT waiting.job FROM segments waiting
                    WHERE waiting.state = 'queued' AND waiting.checkpoint IS NULL
                        AND {OTHER_UNKNOWN_SEGMENT})"
            ),
            [],
        )?;
        Ok(())
    })?;
    tokio::spawn(dispatch(studio));
    Ok(())
}

async fn dispatch(studio: App) {
    let mut active = tokio::task::JoinSet::new();
    // A worker can outlive the book and job rows that started it.
    let mut worker_engines = HashMap::new();
    loop {
        let ready = studio.work.notified();
        while active.len() < studio.settings().network.parallelism() {
            let active_engines = worker_engines.values().copied().collect::<Vec<_>>();
            match claim(&studio, &active_engines) {
                Ok(Some(task)) => {
                    let engine = task.engine.id;
                    studio.notify();
                    let studio = studio.clone();
                    let worker = active.spawn(async move {
                        if let Err(error) = process(&studio, &task).await {
                            eprintln!(
                                "Could not save the result for synthesis job {}: {}",
                                task.job,
                                crate::config::terminal_error(&error)
                            );
                        }
                    });
                    worker_engines.insert(worker.id(), engine);
                }
                Ok(None) => break,
                Err(error) => {
                    eprintln!(
                        "Could not read the synthesis queue: {}",
                        crate::config::terminal_error(&error)
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    break;
                }
            }
        }
        tokio::select! {
            Some(result) = active.join_next_with_id(), if !active.is_empty() => {
                let worker = match result {
                    Ok((id, ())) => id,
                    Err(error) => {
                        eprintln!("A synthesis worker exited unexpectedly: {error}");
                        error.id()
                    }
                };
                worker_engines.remove(&worker);
            }
            _ = ready => {}
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
}
