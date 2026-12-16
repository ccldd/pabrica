-- Claude usage per turn and model (DECISIONS U3). Not tied to sessions by foreign key, so
-- totals survive pruned sessions and deleted chats.
CREATE TABLE usage (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    row_id    TEXT,
    operation TEXT NOT NULL,
    model     TEXT NOT NULL,
    data      TEXT NOT NULL
);
CREATE INDEX usage_at ON usage(at);
