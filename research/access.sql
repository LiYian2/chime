-- Browser invitations, hashed session credentials and pairing history. Start empty.
PRAGMA foreign_keys = ON;
PRAGMA trusted_schema = OFF;
BEGIN IMMEDIATE;

CREATE TABLE devices (
    device TEXT PRIMARY KEY, label TEXT NOT NULL, created INTEGER NOT NULL,
    code TEXT UNIQUE, paired INTEGER, token TEXT UNIQUE, expires INTEGER NOT NULL,
    revoked INTEGER
) STRICT;
CREATE TABLE audit (
    id INTEGER PRIMARY KEY, device TEXT NOT NULL REFERENCES devices(device),
    event TEXT NOT NULL, at INTEGER NOT NULL
) STRICT;

PRAGMA application_id = 0x43524131;
PRAGMA user_version = 1;
COMMIT;
