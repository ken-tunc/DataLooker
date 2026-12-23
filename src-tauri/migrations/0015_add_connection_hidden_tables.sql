-- Which tables the schema tree leaves out, as the reader typed them: a pattern
-- a line. The window reads them, since nothing but the tree is held to them.
ALTER TABLE connections ADD COLUMN hidden_tables TEXT NOT NULL DEFAULT '';
