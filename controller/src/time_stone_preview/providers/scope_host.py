"""Application-owned account and record evidence for disposable Time Stone AX sessions."""

from collections.abc import Mapping
from contextlib import closing, contextmanager
from dataclasses import dataclass
import os
from pathlib import Path
import sqlite3
from uuid import uuid4

from ..commands import element_name
from ..elements import ElementTable, MAX_ELEMENTS, MAX_TEXT
from ..types import Frame
from .base import ProviderError
from .scope import Enrollment, Scope, ScopedAXProvider, guarded, snapshot
from .unified import VALUES, parse


_SCHEMA = """
CREATE TABLE ff_scope_store (id TEXT PRIMARY KEY NOT NULL);
CREATE TABLE ff_scope_accounts (account TEXT PRIMARY KEY NOT NULL, generation TEXT NOT NULL);
CREATE TABLE ff_scope_records (
    account TEXT NOT NULL REFERENCES ff_scope_accounts(account),
    record TEXT NOT NULL, generation TEXT NOT NULL, PRIMARY KEY (account, record)
);
CREATE TABLE ff_scope_controls (
    control TEXT PRIMARY KEY NOT NULL, account TEXT NOT NULL, record TEXT NOT NULL,
    title TEXT NOT NULL, role TEXT NOT NULL,
    FOREIGN KEY (account, record) REFERENCES ff_scope_records(account, record)
);
CREATE INDEX ff_scope_controls_by_record ON ff_scope_controls(account, record, control);
CREATE TABLE ff_scope_active (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    account TEXT NOT NULL, record TEXT NOT NULL, generation TEXT NOT NULL,
    FOREIGN KEY (account, record) REFERENCES ff_scope_records(account, record)
);
"""

_ACTIVE = """
SELECT active.account, active.record, active.generation, account.generation, record.generation
FROM main.ff_scope_active AS active
JOIN main.ff_scope_accounts AS account ON account.account = active.account
JOIN main.ff_scope_records AS record ON record.account = active.account AND record.record = active.record
WHERE active.singleton = 1 LIMIT 2
"""

_CONTROLS = """
SELECT control, title, role FROM main.ff_scope_controls
WHERE account = ? AND record = ? ORDER BY control LIMIT ?
"""

_READ_ERRORS = (OSError, sqlite3.Error, TypeError, ValueError, ProviderError)


def _text(value):
    return (
        type(value) is str and 0 < len(value) <= MAX_TEXT and value.isprintable() and value == " ".join(value.split())
    )


def _key(value):
    if not _text(value):
        raise ProviderError("Invalid scope identifier")
    return value


class SQLiteScopeStore:
    """Private application fixture with durable, independently read scope authority.

    Its methods are called by the application host on authenticated lifecycle
    events and private control routes. Keep the store outside client control.
    """

    @classmethod
    def create(cls, path):
        """Provision a new file exclusively. Existing files are never initialized here."""
        path = Path(path).absolute()
        fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        os.close(fd)
        with closing(sqlite3.connect(path.as_uri() + "?mode=rw", uri=True)) as db, db:
            db.executescript(_SCHEMA)
            db.execute("INSERT INTO ff_scope_store VALUES (?)", (uuid4().hex,))
        return cls(path)

    def __init__(self, path):
        self._path = Path(path).resolve(strict=True)
        self._file = self._file_identity()
        with self._connect("ro") as db:
            rows = self._store_ids(db)
        if len(rows) != 1 or not _text(rows[0][0]) or self._file_identity() != self._file:
            raise ProviderError("Unavailable scope store")
        self._id = rows[0][0]

    @property
    def path(self):
        return self._path

    def _file_identity(self):
        stat = self._path.stat()
        return stat.st_dev, stat.st_ino

    @contextmanager
    def _connect(self, mode):
        with closing(sqlite3.connect(self._path.as_uri() + "?mode=" + mode, uri=True, timeout=0.05)) as db:
            yield db

    @staticmethod
    def _store_ids(db):
        return db.execute("SELECT id FROM main.ff_scope_store LIMIT 2").fetchall()

    def _same_store(self, db):
        main = next((path for _, name, path in db.execute("PRAGMA database_list") if name == "main"), None)
        return (
            bool(main)
            and Path(main) == self._path
            and self._file_identity() == self._file
            and self._store_ids(db) == [(self._id,)]
            and self._file_identity() == self._file
        )

    @contextmanager
    def _write(self):
        with self._connect("rw") as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("BEGIN IMMEDIATE")
            if not self._same_store(db):
                raise ProviderError("Scope store changed")
            yield db
            if self._file_identity() != self._file:
                raise ProviderError("Scope store changed")

    def add_account(self, account):
        """Register a fixture account using an application-issued identifier."""
        with self._write() as db:
            db.execute("INSERT INTO ff_scope_accounts VALUES (?, ?)", (_key(account), uuid4().hex))

    def add_record(self, account, record, controls):
        """Provision an account-owned record with {opaque control ID: (title, AX role)}."""
        account, record = _key(account), _key(record)
        if not isinstance(controls, Mapping) or not 1 <= len(controls) <= MAX_ELEMENTS:
            raise ProviderError("Invalid scope controls")
        rows = []
        for control, descriptor in controls.items():
            if type(descriptor) is not tuple or len(descriptor) != 2:
                raise ProviderError("Invalid scope control")
            title, role = descriptor
            if not _text(title) or type(role) is not str or role not in VALUES:
                raise ProviderError("Invalid scope control")
            rows.append((_key(control), account, record, title, role))
        with self._write() as db:
            db.execute("INSERT INTO ff_scope_records VALUES (?, ?, ?)", (account, record, uuid4().hex))
            db.executemany("INSERT INTO ff_scope_controls VALUES (?, ?, ?, ?, ?)", rows)

    def activate(self, account, record):
        """Record an authenticated application selection. Repeated activation rotates it."""
        with self._write() as db:
            db.execute(
                "INSERT OR REPLACE INTO ff_scope_active VALUES (1, ?, ?, ?)",
                (_key(account), _key(record), uuid4().hex),
            )

    def deactivate(self):
        """End the current application selection."""
        with self._write() as db:
            db.execute("DELETE FROM ff_scope_active")

    def rotate_account(self, account):
        """Invalidate existing enrollments after an account identity change."""
        with self._write() as db:
            if (
                db.execute(
                    "UPDATE ff_scope_accounts SET generation = ? WHERE account = ?", (uuid4().hex, _key(account))
                ).rowcount
                != 1
            ):
                raise ProviderError("Unknown scope account")
            db.execute("DELETE FROM ff_scope_active WHERE account = ?", (account,))

    def rotate_record(self, account, record):
        """Invalidate existing enrollments after an application record is replaced."""
        with self._write() as db:
            if (
                db.execute(
                    "UPDATE ff_scope_records SET generation = ? WHERE account = ? AND record = ?",
                    (uuid4().hex, _key(account), _key(record)),
                ).rowcount
                != 1
            ):
                raise ProviderError("Unknown scope record")
            db.execute("DELETE FROM ff_scope_active WHERE account = ? AND record = ?", (account, record))

    def _proof(self, db):
        if not self._same_store(db):
            return None
        rows = db.execute(_ACTIVE).fetchall()
        if len(rows) != 1 or not all(_text(value) for value in rows[0]):
            return None
        active = rows[0]
        controls = tuple(db.execute(_CONTROLS, (*active[:2], MAX_ELEMENTS + 1)))
        if not 1 <= len(controls) <= MAX_ELEMENTS or self._file_identity() != self._file:
            return None
        if any(not _text(control) or not _text(title) or role not in VALUES for control, title, role in controls):
            return None
        return active, controls

    def _read_proof(self):
        with self._connect("ro") as db:
            db.execute("BEGIN")
            return self._proof(db)

    def enroll(self, account, record, task):
        """Bind explicit intended account, record and task to the application's active identity."""
        scope = Scope(_key(account), _key(record))
        if type(task) is not str or len(task) > 1000:
            raise ProviderError("Invalid scope task")
        parse(task)
        try:
            proof = self._read_proof()
        except _READ_ERRORS:
            proof = None
        if proof is None or proof[0][:2] != (scope.account, scope.section):
            raise ProviderError("Application scope enrollment refused")
        return ScopeSession(self, scope, task, proof)


@dataclass(frozen=True)
class _View:
    frame: Frame
    table: ElementTable
    seq: int
    observed: str
    routes: tuple
    pending_control: str | None

    def matches(self, frame, table):
        return (
            self.frame is frame
            and self.table is table
            and self.seq == frame.seq == table.frame_seq
            and table.fits(frame.width, frame.height)
            and snapshot(table) == self.observed
        )


class ScopeSession:
    """One enrolled task and provider, with private application routing for each frame."""

    def __init__(self, store, scope, task, proof):
        self._store, self._scope, self._task, self._proof = store, scope, task, proof
        self._controls = {control: (title, role) for control, title, role in proof[1]}
        self._provider = None
        self._view = None
        self._revoked = False

    def bind(self, provider):
        """Bind a new AX provider before observation."""
        if self._provider is not None or not isinstance(provider, ScopedAXProvider) or not self.current():
            raise ProviderError("Invalid application scope binding")
        provider.bind_scope(self._scope, self.resolve_scope)
        self._provider = provider

    def revoke(self):
        """End this enrollment. Application-wide revocation uses the durable store."""
        self._revoked = True
        self._view = None
        if self._provider is not None:
            self._provider.revoke_scope()

    def current(self):
        if self._revoked:
            return False
        try:
            if self._store._read_proof() == self._proof:
                return not self._revoked
        except _READ_ERRORS:
            pass
        self.revoke()
        return False

    def observe(self, frame, table, by_handle):
        """Publish a current view using handle routes obtained privately from the application."""
        try:
            if (
                not self.current()
                or type(frame) is not Frame
                or type(table) is not ElementTable
                or type(frame.seq) is not int
                or frame.seq <= 0
                or table.frame_seq != frame.seq
                or not table.fits(frame.width, frame.height)
                or table.truncated
                or not 1 <= len(table.elements) <= MAX_ELEMENTS
                or not isinstance(by_handle, Mapping)
                or not 1 <= len(by_handle) <= MAX_ELEMENTS
            ):
                raise ProviderError("Invalid application view")
            routes = {}
            for handle, control in by_handle.items():
                if type(handle) is not int or handle <= 0 or not _text(control):
                    raise ProviderError("Invalid application route")
                el = table.get(handle)
                if el is None or self._controls.get(control) != (element_name(el), el.get("role")):
                    raise ProviderError("Application route conflicts with observation")
                routes[handle] = control
            if len(routes) != len(by_handle) or len(set(routes.values())) != len(routes):
                raise ProviderError("Ambiguous application route")
            evidence = Enrollment.capture(self._task, table, self._scope, dict.fromkeys(routes, self._scope))
            pending = guarded(self._task, table, evidence, learned=True)
            view = _View(
                frame,
                table,
                frame.seq,
                evidence.observed,
                tuple(sorted(routes.items())),
                routes[pending.handle] if pending is not None else None,
            )
            if self._view is not None and view.seq <= self._view.seq:
                if self._view.matches(frame, table) and self._view.routes == view.routes:
                    return
                raise ProviderError("Replayed application view")
            self._view = view
        except (AttributeError, KeyError, *_READ_ERRORS):
            self.revoke()
            raise ProviderError("Application view enrollment refused") from None

    def resolve_scope(self, task, frame, table):
        """Resolve only the exact, currently enrolled task and host-published objects."""
        try:
            view = self._view
            if (
                type(task) is str
                and task == self._task
                and view
                and self.current()
                and view is self._view
                and view.matches(frame, table)
            ):
                return dict.fromkeys((handle for handle, _ in view.routes), self._scope)
        except _READ_ERRORS:
            pass
        self.revoke()
        return None

    def allows(self, db, account, record, control):
        """Authorize the next routed control inside the application's SQLite writer transaction."""
        if (
            self._revoked
            or self._view is None
            or type(account) is not str
            or type(record) is not str
            or (account, record) != (self._scope.account, self._scope.section)
        ):
            return False
        view = self._view
        if type(control) is not str or control != view.pending_control:
            return False
        try:
            if (
                db.in_transaction
                and self._store._proof(db) == self._proof
                and not self._revoked
                and view is self._view
                and view.matches(view.frame, view.table)
            ):
                return True
        except (AttributeError, *_READ_ERRORS):
            pass
        self.revoke()
        return False
