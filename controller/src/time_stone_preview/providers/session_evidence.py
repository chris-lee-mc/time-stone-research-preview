"""Run-local checks for observed dry-run commands at Freefall's wire boundary."""

import asyncio
from copy import deepcopy
from dataclasses import dataclass


@dataclass(frozen=True)
class Effect:
    command_id: str
    verb: str
    frame_seq: int
    handle: int | None


class ObservedRun:
    """The trusted fixture supplies readback. No callback is taken from the wire or planner."""

    def __init__(self, session, task, verify):
        self.session = session
        self.scope = (session.id, session.target_app, session.capture_mode)
        self.client = session.ws
        self.ring = session.ring
        self.store = session.elements
        self.task = task
        self.verify = verify
        self.effects = []
        self.failed = False

    def current(self):
        s = self.session
        owner = asyncio.current_task()
        return (
            not self.failed
            and not (owner and owner.cancelling())
            and self.client is not None
            and s.ws is self.client
            and s.mode == "dry-run"
            and s.capture_mode == "app"
            and bool(s.target_app)
            and (s.id, s.target_app, s.capture_mode) == self.scope
            and s.ring is self.ring
            and s.elements is self.store
        )

    def readback(self, *, final):
        if not self.current():
            return False
        if self.verify is None:
            return not final
        try:
            accepted = self.verify(self.task, tuple(self.effects), final)
        except Exception:
            accepted = False
        if accepted is not True or not self.current():
            self.failed = True
        return not self.failed

    def guard(self, frame, previous):
        table = self.store.latest
        snapshot = deepcopy(table)
        seq = frame.seq
        command_id = self.session.cmd_id

        def current():
            return (
                (previous is None or previous() is True)
                and self.current()
                and self.session.cmd_id == command_id
                and frame is self.ring.newest()
                and frame.seq == seq
                and table is not None
                and self.store.latest is table
                and table == snapshot
                and not table.truncated
                and table.frame_seq == seq
                and table.fits(frame.width, frame.height)
            )

        return current
