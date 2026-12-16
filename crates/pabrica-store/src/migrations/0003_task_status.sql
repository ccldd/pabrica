-- Every task status change, for the row Timeline.
CREATE TABLE task_status (
    id      INTEGER PRIMARY KEY,
    row_id  TEXT NOT NULL REFERENCES rows(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL,
    at      INTEGER NOT NULL,
    data    TEXT NOT NULL
);
CREATE INDEX task_status_row ON task_status(row_id, at);
