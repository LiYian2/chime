"""Private files and short transactions shared by the two host-side stores."""

from __future__ import annotations

import os
import sqlite3
import stat
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path


def utc_now() -> str:
    return (
        datetime.now(timezone.utc)
        .isoformat(timespec="microseconds")
        .replace("+00:00", "Z")
    )


def private_dir(path: Path) -> None:
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    s = path.lstat()
    if not stat.S_ISDIR(s.st_mode) or s.st_uid != os.geteuid() or s.st_mode & 0o077:
        raise ValueError("请使用本用户独占的目录，权限 0700")


def private_file(path: Path) -> None:
    s = path.lstat()
    if (
        not stat.S_ISREG(s.st_mode)
        or s.st_uid != os.geteuid()
        or s.st_mode & 0o077
        or s.st_nlink != 1
    ):
        raise ValueError("请使用本用户独占的普通文件，权限 0600")


class Store:
    def __init__(self, path: Path, *, readonly: bool, schema: str, app_id: int):
        self.path = path.absolute()
        self.readonly = readonly
        self.app_id = app_id
        if not readonly:
            private_dir(self.path.parent)
            try:
                fd = os.open(self.path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            except FileExistsError:
                pass
            else:
                os.close(fd)
                with self.connection(initial=True) as db:
                    db.executescript(
                        "BEGIN IMMEDIATE;\n"
                        + schema
                        + f"\nPRAGMA application_id={app_id}; PRAGMA user_version=1; COMMIT;"
                    )
        with self.connection():
            pass

    @contextmanager
    def connection(self, *, write=False, initial=False):
        if write and self.readonly:
            raise ValueError("只读数据库")
        private_file(self.path)
        mode = "ro" if self.readonly else "rw"
        db = sqlite3.connect(
            self.path.as_uri() + "?mode=" + mode,
            uri=True,
            isolation_level=None,
            timeout=8,
        )
        db.row_factory = sqlite3.Row
        try:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("PRAGMA trusted_schema=OFF")
            if not initial:
                if (
                    db.execute("PRAGMA application_id").fetchone()[0] != self.app_id
                    or db.execute("PRAGMA user_version").fetchone()[0] != 1
                ):
                    raise ValueError("数据库类型或版本不匹配")
                db.execute("BEGIN IMMEDIATE" if write else "BEGIN")
            yield db
            db.commit()
        finally:
            db.close()
