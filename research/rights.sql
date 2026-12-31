-- Host-only grants to add watch rules. Store separately from the web service.
PRAGMA foreign_keys = ON;
PRAGMA trusted_schema = OFF;
BEGIN IMMEDIATE;

CREATE TABLE events (
    id INTEGER PRIMARY KEY, device TEXT NOT NULL, identity TEXT NOT NULL,
    event TEXT NOT NULL CHECK(event IN ('grant','revoke')), at TEXT NOT NULL
) STRICT;
CREATE INDEX by_device ON events(device, id DESC);

PRAGMA application_id = 0x43524731;
PRAGMA user_version = 1;
COMMIT;
