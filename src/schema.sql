BEGIN;
CREATE TABLE versions (id TEXT PRIMARY KEY, doc TEXT NOT NULL);
CREATE TABLE engines (id TEXT PRIMARY KEY, version TEXT NOT NULL REFERENCES versions(id));
CREATE TABLE text_profiles (id TEXT PRIMARY KEY, doc TEXT NOT NULL);
CREATE TABLE drafts (id TEXT PRIMARY KEY, revision TEXT NOT NULL, doc TEXT NOT NULL);
CREATE TABLE books (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    voice TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE chapters (
    id TEXT PRIMARY KEY,
    book TEXT NOT NULL REFERENCES books(id),
    position INTEGER NOT NULL,
    title TEXT NOT NULL,
    revision TEXT NOT NULL,
    voice TEXT,
    archived INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX chapters_book ON chapters(book, archived, position);
CREATE TABLE revisions (
    id TEXT PRIMARY KEY,
    chapter TEXT NOT NULL REFERENCES chapters(id),
    path TEXT NOT NULL UNIQUE,
    sha256 TEXT NOT NULL
);
CREATE TABLE audio (id TEXT PRIMARY KEY, cache_key TEXT, doc TEXT NOT NULL);
CREATE INDEX audio_cache ON audio(cache_key);
CREATE TABLE jobs (
    id TEXT PRIMARY KEY,
    book TEXT NOT NULL REFERENCES books(id),
    chapter TEXT NOT NULL REFERENCES chapters(id),
    revision TEXT NOT NULL REFERENCES revisions(id),
    engine TEXT NOT NULL,
    version TEXT NOT NULL REFERENCES versions(id),
    concurrency INTEGER NOT NULL,
    options TEXT NOT NULL,
    whole INTEGER NOT NULL,
    stopped INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX jobs_chapter ON jobs(chapter, revision);
CREATE TABLE segments (
    job TEXT NOT NULL REFERENCES jobs(id),
    idx INTEGER NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    segment TEXT NOT NULL,
    attempt TEXT NOT NULL,
    cache_key TEXT NOT NULL,
    state TEXT NOT NULL,
    ready_at INTEGER NOT NULL DEFAULT 0,
    retries INTEGER NOT NULL DEFAULT 0,
    checkpoint TEXT,
    error TEXT,
    audio TEXT REFERENCES audio(id),
    PRIMARY KEY (job, idx)
);
CREATE INDEX segments_queue ON segments(state, ready_at);
CREATE INDEX segments_cache ON segments(cache_key, state);
PRAGMA user_version = 1;
COMMIT;
