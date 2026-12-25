"""Fail-closed completion gate for host-owned desktop readback.

The model's DONE is a proposal. The host supplies a readback callback that
returns the literal ``True`` only when persisted application state satisfies
the request. A live readback is provisional until a second, post-close check.
"""

from collections.abc import Callable, MutableMapping
from typing import Any


VERSION = "persisted-v1"
RETRY_SUFFIX = (
    "\nCompletion was not independently confirmed. Recheck the same observation "
    "and choose one action, ASK, or DONE."
)


def retry_prompt(original: str) -> str:
    """Give one generic retry without disclosing the host's verifier."""
    return original + RETRY_SUFFIX


class DesktopCompletionGate:
    """Own the transition from a proposed DONE to verified completion.

    ``readback`` receives a shallow copy of the evidence record with a
    candidate DONE status; the live record never has that status during a
    readback. Call ``attempt`` for each proposed DONE, then ``post_close``
    after the host has closed its desktop and set ``record['closed'] = True``.
    The caller may ask the model once more after the first rejected attempt.
    """

    def __init__(self, record: MutableMapping[str, Any], readback: Callable[[dict[str, Any]], bool]):
        if record.get("status") != "RUNNING" or record.get("closed") is True or not callable(readback):
            raise ValueError("completion gate requires an open running record and readback")
        self.record = record
        self.readback = readback
        self.retry_used = False
        self.pending = False

    def _readback(self) -> bool:
        # The callback can inspect candidate status, but cannot promote the
        # live record by changing that top-level field.
        candidate = dict(self.record, status="DONE")
        try:
            return self.readback(candidate) is True
        except Exception:
            return False

    def attempt(self) -> dict[str, bool]:
        """Check a proposed DONE; expose only an audit-friendly acceptance bit."""
        if self.pending or self.record.get("closed") is True or self.record.get("status") != "RUNNING":
            self.record["status"] = "GUARD_STOP"
            self.record["verified"] = False
            raise ValueError("completion attempt outside running desktop")
        self.record["verified"] = False
        accepted = self._readback()
        if accepted:
            self.pending = True
            self.record["status"] = "VERIFYING"
        elif self.retry_used:
            self.record["status"] = "GUARD_STOP"
        else:
            self.retry_used = True
            self.record["status"] = "RUNNING"
        return {"accepted": accepted}

    def post_close(self) -> dict[str, bool]:
        """Recheck persisted state after closure and promote only on success."""
        if not self.pending or self.record.get("closed") is not True or self.record.get("status") != "VERIFYING":
            self.pending = False
            self.record["status"] = "GUARD_STOP"
            self.record["verified"] = False
            raise ValueError("post-close check requires accepted live readback and closure")
        # Fail closed before the callback, including if it raises or mutates
        # its candidate. The final DONE assignment is the only promotion.
        self.record["status"] = "GUARD_STOP"
        self.record["verified"] = False
        accepted = self._readback()
        self.record["post_close_guard"] = {"accepted": accepted}
        self.record["verified"] = accepted
        if accepted:
            self.record["status"] = "DONE"
        self.pending = False
        return {"accepted": accepted}
