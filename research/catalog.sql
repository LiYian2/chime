-- Versioned research catalog. A fresh random library ID is the only initial row.
PRAGMA foreign_keys = ON;
PRAGMA trusted_schema = OFF;
BEGIN IMMEDIATE;

-- Canonical events are append-only. SQL views expose each level and its
-- immutable report, even if the same file is rewritten in a later review.
CREATE TABLE library (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    id TEXT NOT NULL UNIQUE
) STRICT;
INSERT INTO library VALUES(1, lower(hex(randomblob(16))));
CREATE TABLE publications (
    id TEXT PRIMARY KEY, actor TEXT NOT NULL, recorded_at TEXT NOT NULL,
    plan TEXT NOT NULL UNIQUE, count INTEGER NOT NULL CHECK(count>0)
) STRICT;
CREATE TABLE instruments (
    id INTEGER PRIMARY KEY, market TEXT NOT NULL, code TEXT NOT NULL, currency TEXT NOT NULL,
    UNIQUE(market,code)
) STRICT;
CREATE TABLE reports (
    id TEXT PRIMARY KEY, title TEXT NOT NULL, content BLOB NOT NULL, html BLOB NOT NULL,
    size INTEGER NOT NULL CHECK(size>=0)
) STRICT;
CREATE TABLE revisions (
    seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE,
    instrument INTEGER NOT NULL REFERENCES instruments(id),
    as_of TEXT NOT NULL, publication TEXT NOT NULL REFERENCES publications(id),
    previous TEXT REFERENCES revisions(id), fingerprint TEXT NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload)), origin TEXT NOT NULL CHECK(json_valid(origin))
) STRICT;
CREATE INDEX by_instrument ON revisions(instrument,as_of DESC,seq DESC);
CREATE TABLE report_links (
    revision_id TEXT NOT NULL REFERENCES revisions(id),
    position INTEGER NOT NULL, report_id TEXT NOT NULL REFERENCES reports(id),
    anchor TEXT NOT NULL, source_path TEXT NOT NULL,
    PRIMARY KEY(revision_id, position)
) STRICT;
CREATE VIEW latest AS
    SELECT r.*, i.market, i.code, i.currency, p.recorded_at, p.actor
    FROM revisions r JOIN instruments i ON i.id=r.instrument
    JOIN publications p ON p.id=r.publication
    WHERE r.seq=(SELECT s.seq FROM revisions s WHERE s.instrument=i.id ORDER BY s.as_of DESC,s.seq DESC LIMIT 1);
CREATE VIEW target_levels AS
    SELECT r.seq, r.id AS revision_id, i.market, i.code, i.currency, r.as_of,
        p.recorded_at, p.actor, json_extract(r.payload,'$.status') AS status,
        json_extract(l.value,'$.key') AS level_key, json_extract(l.value,'$.label') AS label,
        json_extract(l.value,'$.price') AS price, json_extract(l.value,'$.direction') AS direction,
        json_extract(l.value,'$.role') AS role, json_extract(l.value,'$.note') AS note
    FROM revisions r JOIN instruments i ON i.id=r.instrument
    JOIN publications p ON p.id=r.publication, json_each(r.payload,'$.levels') AS l;
CREATE VIEW current_levels AS SELECT t.* FROM target_levels t JOIN latest c ON c.seq=t.seq;

-- Reject changes to published history.
CREATE TRIGGER no_UPDATE_library BEFORE UPDATE ON library
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_DELETE_library BEFORE DELETE ON library
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_UPDATE_publications BEFORE UPDATE ON publications
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_DELETE_publications BEFORE DELETE ON publications
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_UPDATE_instruments BEFORE UPDATE ON instruments
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_DELETE_instruments BEFORE DELETE ON instruments
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_UPDATE_revisions BEFORE UPDATE ON revisions
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_DELETE_revisions BEFORE DELETE ON revisions
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_UPDATE_reports BEFORE UPDATE ON reports
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_DELETE_reports BEFORE DELETE ON reports
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_UPDATE_report_links BEFORE UPDATE ON report_links
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;
CREATE TRIGGER no_DELETE_report_links BEFORE DELETE ON report_links
    BEGIN SELECT RAISE(ABORT, 'append-only'); END;

PRAGMA application_id = 0x43525331;
PRAGMA user_version = 1;
COMMIT;
