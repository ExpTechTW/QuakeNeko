-- qn-store table layout, user_version 1 (docs/STATE.md, section 3.3).
--
-- Applied once, inside the migration transaction, when `PRAGMA user_version`
-- is 0. The connection pragmas (WAL, synchronous, foreign keys, busy timeout)
-- are set in code, because journal_mode cannot change inside a transaction.

-- Store bookkeeping: revision, created_by, last_opened_by,
-- legacy_imported.<section>, migrated.<file>.
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- One JSON document per section (docs/SETTINGS_FORMAT.md, section 4).
CREATE TABLE settings (
    section    TEXT PRIMARY KEY,   -- stable section name
    schema     INTEGER NOT NULL,   -- that section's data schema
    data       TEXT NOT NULL,      -- JSON object; unknown fields preserved
    revision   INTEGER NOT NULL,   -- meta.revision at the last write
    updated_at INTEGER NOT NULL    -- unix ms
);

-- INFO STREAMS cache. Regenerable, never exported, emptied by clear_caches.
CREATE TABLE cache_seedlink_streams (
    host         TEXT PRIMARY KEY,
    fetched_at   INTEGER NOT NULL,
    stream_count INTEGER NOT NULL,
    data         TEXT NOT NULL
);
