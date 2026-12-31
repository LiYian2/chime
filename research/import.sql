-- Empty staging database for a private converter. Keep it separate from the catalog.
PRAGMA foreign_keys = ON;
PRAGMA trusted_schema = OFF;
BEGIN IMMEDIATE;

CREATE TABLE export_rows (
    seq INTEGER PRIMARY KEY CHECK (seq >= 1),
    payload TEXT NOT NULL CHECK (json_valid(payload))
) STRICT;
CREATE TABLE files (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    sha256 TEXT NOT NULL
) STRICT;
CREATE TABLE levels (
    seq INTEGER NOT NULL REFERENCES export_rows(seq),
    key TEXT NOT NULL,
    file_id INTEGER NOT NULL REFERENCES files(id),
    row_num INTEGER NOT NULL CHECK (row_num >= 1),
    column_name TEXT NOT NULL,
    price TEXT NOT NULL,
    PRIMARY KEY (seq, key)
) STRICT;

COMMIT;
