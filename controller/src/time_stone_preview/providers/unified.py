"""A bounded, dry-run policy for observable setting goals. No dispatch authority."""

from __future__ import annotations

from copy import deepcopy
from dataclasses import dataclass
from math import exp
import re

from ..commands import element_name
from .base import FencedProvider, ProviderError, StreamTiming

# Frozen weights reproduced by research.timecube.unified.train.
WEIGHTS = (
    (-8.759535, 8.704011, 6.443163, -0.100501, 9.091688, -0.376939),
    (-16.000498, 7.844124, 3.732709, -0.762678, 7.47961, 9.709061),
)
CLAUSE = re.compile(r'Set "([^"\n]{1,120})" to (on|off|ascending|descending)')
SUFFIX = " Use one press #N per turn. Check all requested settings before done."
VALUES = {"AXCheckBox": {"on", "off"}, "AXCell": {"ascending", "descending", "none"}}


def parse(task):
    parts = task.removesuffix(SUFFIX).split(" then ")
    matches = [CLAUSE.fullmatch(x) for x in parts]
    if not 1 <= len(matches) <= 6 or not all(matches):
        raise ProviderError("Unsupported setting task")
    goals = [m.groups() for m in matches]
    if len({x.casefold() for x, _ in goals}) != len(goals):
        raise ProviderError("Conflicting settings")
    return goals


def tokens(label):
    return set(re.findall(r"\w+", label.casefold()))


def features(goal, label, current, wanted):
    g, t = tokens(goal), tokens(label)
    return (
        1.0,
        float(g == t),
        len(g & t) / max(1, len(g)),
        len(g & t) / max(1, len(t)),
        float(g < t),
        float(current == wanted),
    )


def scores(x):
    return tuple(1 / (1 + exp(-sum(a * b for a, b in zip(w, x, strict=True)))) for w in WEIGHTS)


@dataclass(frozen=True)
class Decision:
    handle: int
    name: str
    value: str
    wanted: str
    confidence: float


def decide(task, table, *, learned=True, literal=False):
    """Return the first unmet goal only after grounding every clause."""
    if not table or table.truncated:
        raise ProviderError("Incomplete observation")
    used = set()
    pending = []
    for goal, wanted in parse(task):
        candidates = []
        for handle, el in table.elements.items():
            domain = VALUES.get(el.get("role"), set())
            if wanted not in domain:
                continue
            label = element_name(el)
            value = el.get("value")
            if not tokens(goal) or not tokens(goal) <= tokens(label):
                continue
            if (tokens(label) - tokens(goal)) & {"no", "not", "never", "without", "disable", "exclude", "hide", "off"}:
                raise ProviderError("Ambiguous polarity")
            if el["role"] == "AXCheckBox" and isinstance(value, str):
                value = {"1": "on", "0": "off"}.get(value, value)
            x = features(goal, label, value, wanted)
            match, satisfied = scores(x) if learned else (float(x[1]) if literal else 1.0, float(value == wanted))
            candidates.append((match, satisfied, handle, label, value, el))
        if len(candidates) != 1:
            raise ProviderError("Missing or ambiguous setting")
        match, satisfied, handle, label, value, el = candidates[0]
        if (
            handle in used
            or match < 0.8
            or not isinstance(value, str)
            or value not in VALUES[el["role"]]
            or el.get("enabled", True) is not True
            or (satisfied >= 0.5) != (value == wanted)
        ):
            raise ProviderError("Unverified setting")
        used.add(handle)
        if value != wanted:
            pending.append(Decision(handle, label, value, wanted, match))
    return pending[0] if pending else None


class UnifiedProvider(FencedProvider):
    name = "timecube:unified"
    supports_images = True
    supports_audio_in = False
    coordinate_space = "pixels"

    def __init__(self, *, learned=True, literal=False):
        self.literal = literal
        self.learned = learned
        self.timing = StreamTiming()
        self.task = None
        self.turn = None
        self.pending = None
        self.previous = None
        self.consumed = False
        self.attempts = {}
        self.seq = -1

    def bind(self, pointer, cfg):
        if not cfg.dry_run or cfg.guide or cfg.background:
            raise ProviderError("Unified provider is dry-run only")
        return None

    def observe(self, task, frame, table, confirmed):
        self.turn = (task, frame, table, tuple(confirmed))
        self.pending = None

    async def stream(self, messages, *, images=(), tools=(), max_tokens=800):
        self.timing = StreamTiming()
        if not self.turn or tools or max_tokens < 1:
            raise ProviderError("Observation required")
        task, frame, table, history = self.turn
        self.turn = None
        if (
            len(images) != 1
            or images[0] is not frame
            or frame.seq <= self.seq
            or not table
            or table.frame_seq != frame.seq
            or not table.fits(frame.width, frame.height)
            or self.task not in (None, task)
        ):
            raise ProviderError("Superseded observation")
        if self.previous:
            prefix, handle = self.previous
            if (
                not self.consumed
                or history[:-1] != prefix
                or not history
                or history[-1] not in (f"press #{handle} (ok)", f"press #{handle} (ok, simulated)")
            ):
                raise ProviderError("Uncertain submission")
        self.task, self.seq = task, frame.seq
        decision = decide(task, table, learned=self.learned, literal=self.literal)
        if decision is None:
            line = 'done "Requested settings observed"'
            self.previous = None
        else:
            n = decision.handle
            key = decision.name
            if self.attempts.get(key, 0) >= 2:
                raise ProviderError("Setting did not settle")
            self.attempts[key] = self.attempts.get(key, 0) + 1
            self.consumed = False
            # A replacement can reuse both the frame sequence and table token.
            # Preserve identity and a separate snapshot across the async gate.
            snapshot = deepcopy(table)
            self.pending = (frame, (table, snapshot), n, snapshot.get(n))
            self.previous = (history, n)
            line = f"press #{n}"
        self.timing.mark_token()
        yield line + "\n"
        self.timing.mark_done()

    def consume(self, cmd, frame, latest, table):
        permit, self.pending = self.pending, None
        if not permit or frame is not latest or not table or table.truncated:
            return False
        original, (observed, snapshot), n, element = permit
        if table is not observed or table != snapshot or not table.fits(frame.width, frame.height):
            return False
        token = snapshot.table
        try:
            decision = decide(self.task, table, learned=self.learned, literal=self.literal)
        except ProviderError:
            return False
        self.consumed = (
            frame is original
            and table.frame_seq == frame.seq
            and table.table == token
            and cmd.verb == "el_press"
            and cmd.args.get("table") == token
            and cmd.args.get("el") == n
            and table.get(n) == element == cmd.args.get("element")
            and decision is not None
            and decision.handle == n
        )
        return self.consumed
