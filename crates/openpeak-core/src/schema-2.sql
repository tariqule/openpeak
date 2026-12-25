-- Local intelligence: what a model suggested, how sure it was, and how far it has read.
ALTER TABLE memory ADD COLUMN confidence REAL;                -- 0 to 1; NULL when nothing measured it
ALTER TABLE memory ADD COLUMN revision TEXT;                  -- commit the conversation started from
ALTER TABLE memory ADD COLUMN conflicts_with INTEGER REFERENCES memory(id) ON DELETE SET NULL;  -- a later statement
CREATE INDEX memory_evidence_event ON memory_evidence(event_id);
ALTER TABLE conversation ADD COLUMN suggested_title TEXT;
ALTER TABLE conversation ADD COLUMN unfinished TEXT;          -- what was left to do, as a model understood it
ALTER TABLE conversation ADD COLUMN studied_to INTEGER;       -- last event a model has read
