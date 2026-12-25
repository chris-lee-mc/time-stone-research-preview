"""Time Stone AX scope enforcement. Only the in-process host can supply the resolver."""

from dataclasses import dataclass
import json
from ..commands import element_name
from .base import ProviderError
from .unified import UnifiedProvider, VALUES, decide, parse, tokens


@dataclass(frozen=True)
class Scope:
    account: str
    section: str


def _valid_scope(value):
    return type(value) is Scope and all(type(part) is str and part.strip() for part in (value.account, value.section))


def snapshot(table):
    try:
        metadata = [getattr(table, key, None) for key in ("table", "frame_seq", "width", "height")]
        if any(type(key) is not int or key <= 0 for key in table.elements):
            raise ProviderError("Invalid handle")
        return json.dumps([metadata, table.truncated, list(table.elements.items())], sort_keys=True, allow_nan=False)
    except (ValueError, TypeError, AttributeError) as exc:
        raise ProviderError("Invalid table") from exc


@dataclass(frozen=True)
class Enrollment:
    task: str
    table: object
    observed: str
    intended: Scope
    bindings: tuple

    @classmethod
    def capture(cls, task, table, intended, by_handle):
        return cls(task, table, snapshot(table), intended, tuple(by_handle.items()))


def guarded(task, table, enrollment, *, learned=False):
    if not isinstance(enrollment, Enrollment) or task != enrollment.task or table is not enrollment.table:
        raise ProviderError("Stale scope enrollment")
    intended = enrollment.intended
    by_handle = {}
    for key, value in enrollment.bindings:
        if type(key) is not int or key not in table.elements or key in by_handle or type(value) is not Scope:
            raise ProviderError("Invalid scope binding")
        by_handle[key] = value
    if snapshot(table) != enrollment.observed or not _valid_scope(intended):
        raise ProviderError("Missing scope enrollment")
    goals = parse(task)
    if not goals:
        raise ProviderError("Missing scope goals")
    pending = decide(task, table, learned=learned)
    for goal, wanted in goals:
        handles = [
            h
            for h, el in table.elements.items()
            if wanted in VALUES.get(el.get("role"), set()) and tokens(goal) <= tokens(element_name(el))
        ]
        if len(handles) != 1 or by_handle.get(handles[0]) != intended:
            raise ProviderError("Scope conflict or missing evidence")
    return pending


class ScopedAXProvider(UnifiedProvider):
    """One host binding per dry-run provider. A refused scope cannot be revived."""

    name = "time-stone:ax"
    terminal_on_completion_refusal = True

    def __init__(self):
        super().__init__()
        self._view = None
        self._observed = None
        self._resolver = None
        self._intended = None
        self._proof = None
        self._frame = None
        self._revoked = False
        self._checking = False
        self._complete = None  # No line emitted for this observation.

    def bind_current_view(self, view):
        self._view = view

    def bind_scope(self, intended, resolve):
        """Install a trusted synchronous (task, frame, table) -> handle-to-Scope resolver."""
        if (
            self._resolver is not None
            or self._revoked
            or self.turn
            or not _valid_scope(intended)
            or not callable(resolve)
        ):
            raise ProviderError("Invalid or duplicate scope enrollment")
        self._intended, self._resolver = intended, resolve

    def revoke_scope(self):
        self._revoked = True
        self.pending = self.turn = self._proof = self._frame = self._observed = None
        self._complete = None

    def observe(self, task, frame, table, confirmed):
        if self._checking:
            self.revoke_scope()
            raise ProviderError("Reentrant observation")
        if self._revoked:
            return
        try:
            observed = snapshot(table) if table is not None else None
            super().observe(task, frame, table, confirmed)
        except Exception:
            self.revoke_scope()
            raise
        self._frame, self._observed, self._proof, self._complete = frame, observed, None, None

    def _check(self, task, frame, table, *, initial=False):
        if self._revoked or self._checking or self._resolver is None or frame is not self._frame or not table:
            self.revoke_scope()
            raise ProviderError("Missing or revoked scope enrollment")
        self._checking = True
        try:
            observed = snapshot(table)
            if observed != self._observed:
                raise ProviderError("Changed table")
            bindings = self._resolver(task, frame, table)
            evidence = Enrollment.capture(task, table, self._intended, bindings)
            if (
                self._revoked
                or frame is not self._frame
                or observed != evidence.observed
                or table.frame_seq != frame.seq
                or not table.fits(frame.width, frame.height)
            ):
                raise ProviderError("Changed observation")
            if self._view is not None:
                current_frame, current_table = self._view()
                if self._revoked or frame is not current_frame or table is not current_table:
                    raise ProviderError("Superseded view")
            if initial:
                self._proof = evidence
            elif (
                self._proof is None
                or self._proof.table is not table
                or self._proof.observed != observed
                or dict(evidence.bindings) != dict(self._proof.bindings)
            ):
                raise ProviderError("Changed scope evidence")
            return guarded(task, table, evidence, learned=True)
        except Exception:
            self.revoke_scope()
            raise ProviderError("Scope verification refused") from None
        finally:
            self._checking = False

    async def stream(self, messages, *, images=(), tools=(), max_tokens=800):
        if not self.turn:
            raise ProviderError("Observation required")
        task, frame, table, _ = self.turn
        decision = self._check(task, frame, table, initial=True)
        async for line in super().stream(messages, images=images, tools=tools, max_tokens=max_tokens):
            self._complete = decision is None
            yield line

    def scope_current(self):
        """Recheck after awaited authorization, immediately before wire send and at cleanup."""
        if self._proof is None or self._complete is None:
            return False
        try:
            decision = self._check(self.task, self._frame, self._proof.table)
            return self._complete == (decision is None)
        except ProviderError:
            return False

    def consume(self, cmd, frame, latest, table):
        if not self.scope_current():
            return False
        return super().consume(cmd, frame, latest, table)

    def completion_current(self, frame, latest, table):
        return (
            self._complete is True
            and frame is latest is self._frame
            and self._proof is not None
            and table is self._proof.table
            and self.scope_current()
        )
