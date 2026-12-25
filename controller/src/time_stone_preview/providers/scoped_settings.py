"""One-use bridge for an application-owned, disposable SQLite settings surface."""

import sqlite3

from ..commands import parse_line
from .base import ProviderError
from .conditional_dispatch import ConditionalReceipt, ConditionalUpdate, SQLiteConditionalStore
from .scope import ScopedAXProvider
from .unified import decide


class SettingsOutcomeUnverified(ProviderError):
    """An attempted update requires read-only reconciliation."""

    def __init__(self, operation_id):
        super().__init__("Application outcome unverified")
        self.operation_id = operation_id


def _read_receipt(store, update):
    receipt = store.receipt(update.operation_id)
    if type(receipt) is not ConditionalReceipt or receipt.update != update:
        raise SettingsOutcomeUnverified(update.operation_id)
    return receipt


class SettingsTurn:
    """Keep authority, the AX proposal and the record revision together for one press."""

    def __init__(self, session, store, account, record, task):
        self.provider = ScopedAXProvider()
        session.bind(self.provider)
        self.session = session
        self.store = store
        self.account = account
        self.record = record
        self.task = task
        self._permit = None
        self._started = False
        self._attempted_update = None

    @property
    def attempted_operation_id(self):
        """Identify the write attempt even if the receipt could not be read."""
        return self._attempted_update.operation_id if self._attempted_update is not None else None

    async def prepare(self, frame, table, control_ids):
        """The application supplies opaque control IDs from its own rendering map."""
        if self._started:
            raise ProviderError("Start a fresh settings turn")
        self._started = True
        routes = dict(control_ids)
        self.session.observe(frame, table, routes)
        decision = decide(self.task, table)
        if decision is None or decision.handle not in routes:
            raise ProviderError("Pending setting required")
        if set(routes) != set(table.elements) or len(set(routes.values())) != len(routes):
            raise ProviderError("Incomplete settings surface")
        snapshots = {}
        for handle, control in routes.items():
            row = self.store.observe(self.account, self.record, control)
            if row is None or row.value != table.get(handle).get("value"):
                raise ProviderError("Application state differs from rendered settings")
            snapshots[handle] = row
        target = snapshots[decision.handle]
        if any((s.generation, s.revision) != (target.generation, target.revision) for s in snapshots.values()):
            raise ProviderError("Settings changed during capture")
        self.provider.observe(self.task, frame, table, [])
        line = "".join([part async for part in self.provider.stream([], images=[frame])]).strip()
        if line != f"press #{decision.handle}":
            raise ProviderError("Inconsistent setting proposal")
        command = parse_line(line, elements=table)
        self._permit = frame, table, command, ConditionalUpdate(target, decision.wanted)
        return line

    def apply(self, current_frame, current_table):
        """Attempt once. A missing receipt requires independent reconciliation."""
        permit, self._permit = self._permit, None
        if permit is None:
            raise ProviderError("No pending setting")
        frame, table, command, update = permit
        if current_table is not table or not self.provider.consume(command, frame, current_frame, table):
            raise ProviderError("Stale setting proposal")
        self._attempted_update = update
        try:
            receipt = self.store.update(update, authorized=self.session.allows)
            if receipt is None:
                raise ProviderError("Conditional update refused")
            if (
                type(receipt) is not ConditionalReceipt
                or receipt != _read_receipt(self.store, update)
                or self.store.observe(self.account, self.record, update.before.control) != receipt.after
                or not self.session.current()
            ):
                raise SettingsOutcomeUnverified(update.operation_id)
        except (OSError, sqlite3.Error, ValueError) as exc:
            raise SettingsOutcomeUnverified(update.operation_id) from exc
        return receipt

    def reconcile(self, operation_id):
        """Reopen the exact attempted commit receipt without dispatching again."""
        update = self._attempted_update
        if update is None or type(operation_id) is not str or operation_id != update.operation_id:
            raise ProviderError("No matching attempted setting")
        try:
            return _read_receipt(SQLiteConditionalStore(self.store.path), update)
        except (OSError, sqlite3.Error, ValueError) as exc:
            raise SettingsOutcomeUnverified(operation_id) from exc
