"""Application-owned conditional settings writes for a disposable SQLite store."""

from contextlib import closing
from dataclasses import dataclass, field, replace
from collections.abc import Mapping
from pathlib import Path
import sqlite3
from uuid import uuid4


def _strings(*values):
    return all(type(value) is str and value.strip() for value in values)


@dataclass(frozen=True)
class ConditionalSnapshot:
    account: str
    record: str
    control: str
    generation: str
    revision: int
    value: str

    def __post_init__(self):
        if not _strings(self.account, self.record, self.control, self.generation, self.value):
            raise ValueError("Incomplete conditional state")
        if type(self.revision) is not int or not 0 <= self.revision < 2**63:
            raise ValueError("Invalid conditional revision")


@dataclass(frozen=True)
class ConditionalUpdate:
    before: ConditionalSnapshot
    value: str
    operation_id: str = field(default_factory=lambda: uuid4().hex)

    def __post_init__(self):
        if (
            type(self.before) is not ConditionalSnapshot
            or not _strings(self.value, self.operation_id)
            or self.value == self.before.value
            or self.before.revision == 2**63 - 1
        ):
            raise ValueError("Invalid conditional update")


@dataclass(frozen=True)
class ConditionalReceipt:
    update: ConditionalUpdate

    @property
    def after(self):
        before = self.update.before
        return replace(before, revision=before.revision + 1, value=self.update.value)


class SQLiteConditionalStore:
    """A cooperating fixture application owns this store and its scope check.

    Every writer advances the shared record revision. Enrollment revocation,
    state comparison, mutation and receipt insertion serialize in the same DB.
    """

    def __init__(self, path):
        self.path = Path(path).absolute()

    def _connect(self, mode):
        return sqlite3.connect(f"{self.path.as_uri()}?mode={mode}", uri=True)

    @classmethod
    def create(cls, path):
        """Install the fixture schema, optionally in an existing scope DB."""
        store = cls(path)
        with closing(store._connect("rwc")) as db:
            db.executescript("""
                BEGIN IMMEDIATE;
                CREATE TABLE conditional_records (
                    account TEXT NOT NULL,
                    record TEXT NOT NULL,
                    generation TEXT NOT NULL,
                    revision INTEGER NOT NULL CHECK (typeof(revision) = 'integer' AND revision >= 0),
                    PRIMARY KEY (account, record)
                );
                CREATE TABLE conditional_controls (
                    account TEXT NOT NULL,
                    record TEXT NOT NULL,
                    control TEXT NOT NULL,
                    value TEXT NOT NULL,
                    PRIMARY KEY (account, record, control),
                    FOREIGN KEY (account, record) REFERENCES conditional_records ON DELETE CASCADE
                );
                CREATE TABLE conditional_receipts (
                    operation_id TEXT PRIMARY KEY NOT NULL,
                    account TEXT NOT NULL,
                    record TEXT NOT NULL,
                    control TEXT NOT NULL,
                    generation TEXT NOT NULL,
                    prior_revision INTEGER NOT NULL,
                    prior_value TEXT NOT NULL,
                    value TEXT NOT NULL
                );
                COMMIT;
            """)
        return store

    def add_record(self, account, record, controls):
        if (
            not _strings(account, record)
            or not isinstance(controls, Mapping)
            or not controls
            or not all(_strings(*pair) for pair in controls.items())
        ):
            raise ValueError("Invalid conditional record")
        with closing(self._connect("rw")) as db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("BEGIN IMMEDIATE")
            db.execute("INSERT INTO conditional_records VALUES (?, ?, ?, 0)", (account, record, uuid4().hex))
            db.executemany(
                "INSERT INTO conditional_controls VALUES (?, ?, ?, ?)",
                ((account, record, control, value) for control, value in controls.items()),
            )
            db.commit()

    @staticmethod
    def _observe(db, account, record, control):
        row = db.execute(
            """SELECT r.generation, r.revision, c.value FROM conditional_records r
               JOIN conditional_controls c USING (account, record)
               WHERE r.account=? AND r.record=? AND c.control=?""",
            (account, record, control),
        ).fetchone()
        return ConditionalSnapshot(account, record, control, *row) if row is not None else None

    def observe(self, account, record, control):
        if not _strings(account, record, control):
            return None
        with closing(self._connect("ro")) as db:
            return self._observe(db, account, record, control)

    def update(self, update, *, authorized):
        """Write an approved update only if authority and the snapshot still match.

        The trusted application supplies a read-only authority check. It must
        read its durable enrollment through the supplied write transaction.
        A refusal returns None. Database errors propagate to the host.
        """
        if type(update) is not ConditionalUpdate or not callable(authorized):
            return None
        before = update.before
        key = (before.account, before.record, before.control)
        with closing(self._connect("rw")) as db:
            db.execute("BEGIN IMMEDIATE")
            if self._observe(db, *key) != before or authorized(db, *key) is not True:
                return None
            recorded = db.execute(
                """INSERT INTO conditional_receipts VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT (operation_id) DO NOTHING""",
                (update.operation_id, *key, before.generation, before.revision, before.value, update.value),
            ).rowcount
            if recorded != 1:
                return None
            changed = db.execute(
                "UPDATE conditional_controls SET value=? WHERE account=? AND record=? AND control=? AND value=?",
                (update.value, *key, before.value),
            ).rowcount
            versioned = db.execute(
                """UPDATE conditional_records SET revision=revision+1
                   WHERE account=? AND record=? AND generation=? AND revision=?""",
                (before.account, before.record, before.generation, before.revision),
            ).rowcount
            if changed != 1 or versioned != 1:
                return None
            db.commit()
        return ConditionalReceipt(update)

    def receipt(self, operation_id):
        if not _strings(operation_id):
            return None
        with closing(self._connect("ro")) as db:
            row = db.execute(
                """SELECT account, record, control, generation, prior_revision, prior_value, value
                   FROM conditional_receipts WHERE operation_id=?""",
                (operation_id,),
            ).fetchone()
        if row is None:
            return None
        account, record, control, generation, revision, prior_value, value = row
        snapshot = ConditionalSnapshot(account, record, control, generation, revision, prior_value)
        return ConditionalReceipt(ConditionalUpdate(snapshot, value, operation_id))
