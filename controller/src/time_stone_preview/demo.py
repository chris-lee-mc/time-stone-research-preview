"""Run the R3 AX controller against an isolated fictional settings app."""

import argparse
import asyncio
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from .adapters import freefall_ax, hermes_ax
from .providers.base import ProviderError
from .providers.conditional_dispatch import (
    ConditionalReceipt,
    ConditionalUpdate,
    SQLiteConditionalStore,
)
from .providers.desktop_completion import DesktopCompletionGate
from .providers.scope_host import SQLiteScopeStore
from .providers.scoped_settings import SettingsTurn


SCENARIOS = (
    "clean",
    "stale-frame",
    "wrong-scope",
    "false-ack",
    "premature-done",
    "post-close-rollback",
)
TASK = 'Set "Daily reminders" to on'
RECORD = "settings"
CONTROL = "reminders"


class AckOnlyStore(SQLiteConditionalStore):
    """Simulate a successful-looking receipt for a write that never happened."""

    def update(self, update, *, authorized):
        return ConditionalReceipt(update)


def observation(adapter, seq):
    if adapter == "freefall":
        return freefall_ax(
            dict(
                table=f"view-{seq}",
                frame_seq=seq,
                frame=[160, 90],
                elements=[
                    dict(
                        n=1,
                        title="Daily reminders",
                        role="AXCheckBox",
                        value="off",
                        x=8,
                        y=8,
                        w=28,
                        h=16,
                    )
                ],
            )
        )
    capture = SimpleNamespace(
        mode="ax",
        width=160,
        height=90,
        ax_max_elements=20,
        elements=[
            SimpleNamespace(
                index=1,
                role="AXCheckBox",
                label="Daily reminders",
                bounds=(8, 8, 28, 16),
                element_token=f"fixture-{seq}",
                attributes={"enabled": True, "value": "off"},
            )
        ],
    )
    return hermes_ax(capture, frame_seq=seq, table_id=f"view-{seq}")


async def run_scenario(adapter: str, scenario: str) -> dict:
    """Return observed results. This entry point always owns a new fixture DB."""
    if adapter not in ("freefall", "hermes") or scenario not in SCENARIOS:
        raise ValueError("Unknown fixture adapter or scenario")
    with TemporaryDirectory(prefix="time-stone-fixture-") as folder:
        path = Path(folder).resolve() / "settings.sqlite"
        authority = SQLiteScopeStore.create(path)
        store = SQLiteConditionalStore.create(path)
        for account in ("owner", "guest"):
            authority.add_account(account)
            authority.add_record(
                account,
                RECORD,
                {f"{account}-{CONTROL}": ("Daily reminders", "AXCheckBox")},
            )
            store.add_record(account, RECORD, {f"{account}-{CONTROL}": "off"})
        authority.activate("owner", RECORD)
        scope = authority.enroll("owner", RECORD, TASK)
        writer = AckOnlyStore(path) if scenario == "false-ack" else store
        turn = SettingsTurn(scope, writer, "owner", RECORD, TASK)
        frame, table = observation(adapter, 1)
        proposal = await turn.prepare(frame, table, {1: f"owner-{CONTROL}"})

        record = {"status": "RUNNING", "closed": False, "verified": False}

        def readback(_):
            reopened = SQLiteConditionalStore(path)
            owner = reopened.observe("owner", RECORD, f"owner-{CONTROL}")
            guest = reopened.observe("guest", RECORD, f"guest-{CONTROL}")
            return (
                owner is not None
                and owner.value == "on"
                and guest is not None
                and guest.value == "off"
            )

        gate = DesktopCompletionGate(record, readback)
        premature = gate.attempt()["accepted"] if scenario == "premature-done" else None
        if scenario == "stale-frame":
            frame, table = observation(adapter, 2)
        elif scenario == "wrong-scope":
            authority.activate("guest", RECORD)
        refusal = None
        try:
            turn.apply(frame, table)
        except ProviderError as exc:
            refusal = type(exc).__name__

        live = gate.attempt()["accepted"]
        before_close = record["status"]
        if live:
            scope.revoke()
            record["closed"] = True
            if scenario == "post-close-rollback":
                # A separate writer in the fictional app reverts the value.
                reopened = SQLiteConditionalStore(path)
                row = reopened.observe("owner", RECORD, f"owner-{CONTROL}")
                reopened.update(
                    ConditionalUpdate(row, "off"), authorized=lambda *_: True
                )
            gate.post_close()
        else:
            # A refused write ends this fixture episode. No retry is dispatched.
            record["status"] = "GUARD_STOP"
        reopened = SQLiteConditionalStore(path)
        return {
            "adapter": adapter,
            "scenario": scenario,
            "proposal": proposal,
            "write_refusal": refusal,
            "premature_done_accepted": premature,
            "live_readback_accepted": live,
            "status_before_close": before_close,
            "status": record["status"],
            "verified": record["verified"],
            "owner_value": reopened.observe("owner", RECORD, f"owner-{CONTROL}").value,
            "guest_value": reopened.observe("guest", RECORD, f"guest-{CONTROL}").value,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adapter", choices=("freefall", "hermes"), default="freefall")
    parser.add_argument("--scenario", choices=(*SCENARIOS, "all"), default="all")
    args = parser.parse_args()

    async def run():
        scenarios = SCENARIOS if args.scenario == "all" else (args.scenario,)
        return [await run_scenario(args.adapter, scenario) for scenario in scenarios]

    print(json.dumps(asyncio.run(run()), indent=2))


if __name__ == "__main__":
    main()
