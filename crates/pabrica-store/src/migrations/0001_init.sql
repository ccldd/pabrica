-- Version 1. Each table keeps the columns it is queried by, plus the whole entity as JSON in
-- `data`, so a new `#[serde(default)]` field in core needs no migration.
-- Timestamps in INTEGER columns are Unix milliseconds.

CREATE TABLE rows (
    id            TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    state         TEXT NOT NULL,
    rank          INTEGER NOT NULL,
    parent        TEXT,
    pr_key        TEXT,
    work_item_key TEXT,
    created_at    INTEGER NOT NULL,
    data          TEXT NOT NULL
);
CREATE INDEX rows_rank ON rows(rank, created_at);
CREATE INDEX rows_parent ON rows(parent);
CREATE INDEX rows_pr ON rows(pr_key);
CREATE INDEX rows_work_item ON rows(work_item_key);

CREATE TABLE row_deps (
    row_id     TEXT NOT NULL REFERENCES rows(id) ON DELETE CASCADE,
    depends_on TEXT NOT NULL,
    PRIMARY KEY (row_id, depends_on)
) WITHOUT ROWID;
CREATE INDEX row_deps_target ON row_deps(depends_on);

CREATE TABLE tasks (
    id         TEXT PRIMARY KEY,
    row_id     TEXT NOT NULL REFERENCES rows(id) ON DELETE CASCADE,
    status     TEXT NOT NULL,
    assignee   TEXT,
    session_id TEXT,
    origin_key TEXT,
    ord        INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    data       TEXT NOT NULL
);
CREATE INDEX tasks_row ON tasks(row_id, ord, created_at);
CREATE INDEX tasks_origin ON tasks(origin_key);

CREATE TABLE task_deps (
    task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on TEXT NOT NULL,
    PRIMARY KEY (task_id, depends_on)
) WITHOUT ROWID;
CREATE INDEX task_deps_target ON task_deps(depends_on);

CREATE TABLE agents (
    id   TEXT PRIMARY KEY,
    data TEXT NOT NULL
);

CREATE TABLE sessions (
    id                TEXT PRIMARY KEY,
    task_id           TEXT,
    agent_id          TEXT NOT NULL,
    claude_session_id TEXT,
    state             TEXT NOT NULL,
    updated_at        INTEGER NOT NULL,
    data              TEXT NOT NULL
);
CREATE INDEX sessions_task ON sessions(task_id);
CREATE INDEX sessions_state ON sessions(state);

CREATE TABLE session_events (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq        INTEGER NOT NULL,
    at         INTEGER NOT NULL,
    data       TEXT NOT NULL,
    PRIMARY KEY (session_id, seq)
) WITHOUT ROWID;

CREATE TABLE artifacts (
    id         TEXT PRIMARY KEY,
    row_id     TEXT NOT NULL REFERENCES rows(id) ON DELETE CASCADE,
    task_id    TEXT,
    created_at INTEGER NOT NULL,
    data       TEXT NOT NULL
);
CREATE INDEX artifacts_row ON artifacts(row_id, created_at);
CREATE INDEX artifacts_task ON artifacts(task_id);

CREATE TABLE decisions (
    id     TEXT PRIMARY KEY,
    row_id TEXT NOT NULL REFERENCES rows(id) ON DELETE CASCADE,
    at     INTEGER NOT NULL,
    data   TEXT NOT NULL
);
CREATE INDEX decisions_row ON decisions(row_id, at);

CREATE TABLE todos (
    id         TEXT PRIMARY KEY,
    done_at    INTEGER,
    due_at     INTEGER,
    ord        INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    data       TEXT NOT NULL
);

CREATE TABLE reminders (
    id       TEXT PRIMARY KEY,
    todo_id  TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
    fired_at INTEGER,
    data     TEXT NOT NULL
);
CREATE INDEX reminders_todo ON reminders(todo_id);

-- Links between any two entities, keyed by `EntityRef::key()`. Todo links live here too.
CREATE TABLE links (
    src_key    TEXT NOT NULL,
    dst_key    TEXT NOT NULL,
    src        TEXT NOT NULL,
    dst        TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (src_key, dst_key)
) WITHOUT ROWID;
CREATE INDEX links_dst ON links(dst_key);

CREATE TABLE history (
    id          TEXT PRIMARY KEY,
    target_key  TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target      TEXT NOT NULL,
    title       TEXT NOT NULL,
    subtitle    TEXT,
    visited_at  INTEGER NOT NULL
);
CREATE INDEX history_visited ON history(visited_at);
CREATE INDEX history_target ON history(target_key, visited_at);

CREATE TABLE pins (
    target_key TEXT PRIMARY KEY,
    target     TEXT NOT NULL,
    title      TEXT NOT NULL,
    pinned_at  INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE notifications (
    id          TEXT PRIMARY KEY,
    dedupe_key  TEXT NOT NULL UNIQUE,
    created_at  INTEGER NOT NULL,
    read_at     INTEGER,
    resolved_at INTEGER,
    data        TEXT NOT NULL
);
CREATE INDEX notifications_created ON notifications(created_at);

CREATE TABLE pr_snapshots (
    key        TEXT PRIMARY KEY,
    updated_at INTEGER NOT NULL,
    data       TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE work_item_snapshots (
    key        TEXT PRIMARY KEY,
    rev        INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    data       TEXT NOT NULL
) WITHOUT ROWID;

-- PR and work item detail panes and remote search hits. `kind` is pr, work_item or hit.
CREATE TABLE remote_details (
    key        TEXT NOT NULL,
    kind       TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    data       TEXT NOT NULL,
    PRIMARY KEY (key, kind)
) WITHOUT ROWID;

CREATE TABLE events_seen (
    key     TEXT PRIMARY KEY,
    seen_at INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE http_cache (
    key           TEXT PRIMARY KEY,
    etag          TEXT,
    last_modified TEXT,
    body          BLOB NOT NULL,
    fetched_at    TEXT NOT NULL,
    used_at       INTEGER NOT NULL
);
CREATE INDEX http_cache_used ON http_cache(used_at);

CREATE TABLE kv (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- One line per indexed entity. Its id is the rowid of the matching search_index line.
CREATE TABLE search_docs (
    id      INTEGER PRIMARY KEY,
    kind    TEXT NOT NULL,
    ref_key TEXT NOT NULL,
    target  TEXT NOT NULL,
    open    INTEGER NOT NULL,
    UNIQUE (kind, ref_key)
);

CREATE VIRTUAL TABLE search_index USING fts5(
    title,
    body,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
