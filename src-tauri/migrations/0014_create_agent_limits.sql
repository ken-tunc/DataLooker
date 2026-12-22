-- Columns whose values no agent is given. By name rather than by the server's
-- own id, which BigQuery has none of; a name that is no longer there stops
-- agents until the reader takes it out, since the column may only have been
-- renamed.
CREATE TABLE agent_hidden_columns (
    connection_id TEXT NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    schema_name   TEXT NOT NULL,
    table_name    TEXT NOT NULL,
    column_name   TEXT NOT NULL,
    PRIMARY KEY (connection_id, schema_name, table_name, column_name)
);

-- The most bytes agents' statements may scan in a day, or nothing for no
-- limit. BigQuery's alone: PostgreSQL bills nothing by the byte.
ALTER TABLE connections ADD COLUMN agent_scan_limit INTEGER;

-- What agents' statements scanned each day, by BigQuery's estimate. Kept apart
-- from `query_history`, which drops its oldest runs.
CREATE TABLE agent_scans (
    connection_id TEXT    NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    -- The reader's own day, as this Mac's clock has it.
    day           TEXT    NOT NULL,
    bytes         INTEGER NOT NULL,
    PRIMARY KEY (connection_id, day)
);
