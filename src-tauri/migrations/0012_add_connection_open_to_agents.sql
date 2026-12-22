-- Whether an agent may see the connection at all. A new one is closed until
-- the reader opens it. Those made while an agent could read every connection
-- stay open, so an agent already at work keeps its databases, except the ones
-- marked production, which the reader has to open knowingly.
ALTER TABLE connections ADD COLUMN open_to_agents INTEGER NOT NULL DEFAULT 0;
UPDATE connections SET open_to_agents = 1 WHERE production = 0;
