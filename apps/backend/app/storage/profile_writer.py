"""Exclusive profile ownership shared with the Rust Core and maintenance tools."""
from __future__ import annotations

import os
import sqlite3
import threading
from contextlib import contextmanager
from pathlib import Path
from typing import Iterator

_owners = threading.local()


def default_profile_root() -> Path:
    if root := os.getenv("NEUROASIST_APP_DATA_DIR"):
        return Path(root).expanduser()
    if local_app_data := os.getenv("LOCALAPPDATA"):
        return Path(local_app_data) / "NeuroAsist"
    return Path.home() / ".local" / "share" / "NeuroAsist"


@contextmanager
def profile_writer(root: Path) -> Iterator[None]:
    """Hold the same SQLite write lock as Rust for the entire operation.

    Nested calls on the owning thread share the outer lock, including desktop
    recovery, application construction and the server lifespan.
    """
    root = root.resolve()
    held = getattr(_owners, "profiles", None)
    if held is None:
        held = _owners.profiles = set()
    if root in held:
        yield
        return

    root.mkdir(parents=True, exist_ok=True)
    connection = sqlite3.connect(root / ".core-writer.sqlite3", timeout=0, isolation_level=None)
    try:
        try:
            connection.execute("BEGIN IMMEDIATE")
        except sqlite3.OperationalError as error:
            if error.sqlite_errorcode in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
                raise RuntimeError("Профиль уже используется другим ядром или обслуживанием") from error
            raise
        held.add(root)
        try:
            yield
        finally:
            held.remove(root)
    finally:
        connection.close()
