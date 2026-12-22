-- What the reader knows about a table that its schema does not say. Kept here
-- and never written to the database, comments included. An agent may suggest
-- one, which stays unapproved until the reader keeps it.
CREATE TABLE table_notes (
    id            TEXT    PRIMARY KEY NOT NULL,
    connection_id TEXT    NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    schema_name   TEXT    NOT NULL,
    table_name    TEXT    NOT NULL,
    -- NULL for a note about the whole table.
    column_name   TEXT,
    note          TEXT    NOT NULL,
    -- How the agent that suggested it came to it; NULL when the reader wrote it.
    reason        TEXT,
    approved      INTEGER NOT NULL
);

-- An expression, because a unique index takes every NULL for a different value.
CREATE UNIQUE INDEX table_notes_once ON table_notes
    (connection_id, schema_name, table_name, IFNULL(column_name, ''), note);
