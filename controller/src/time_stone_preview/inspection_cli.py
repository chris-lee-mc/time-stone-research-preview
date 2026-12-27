"""Create a disposable inspection fixture or query it without consuming a grant."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory

from .inspection import InspectionService, initialize_authority, issue_sqlite_grant


def seed_demo(authority_dir: Path, receiver: str) -> dict:
    origin = "freefall" if receiver == "hermes" else "hermes"
    rows = [(1, "draft retained"), (2, "inspection pending")]
    with TemporaryDirectory(prefix="time-stone-fixture-") as work:
        source = Path(work) / "draft.sqlite3"
        with closing(sqlite3.connect(source)) as conn, conn:
            conn.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT NOT NULL)")
            conn.executemany("INSERT INTO items VALUES (?, ?)", rows)
        if not os.path.lexists(authority_dir):
            initialize_authority(authority_dir)
        return issue_sqlite_grant(
            authority_dir, source, origin=origin, receiver=receiver, expected_rows=rows
        )


def seed_media_demo(authority_dir: Path, receiver: str) -> dict:
    from .inspection import issue_wide_sidecar_grant
    from .media_inspection import make_wide_sidecar_fixture

    origin = "freefall" if receiver == "hermes" else "hermes"
    with TemporaryDirectory(prefix="time-stone-media-fixture-") as work:
        folder = Path(work).resolve()
        video, captions, contract = (folder / name for name in ("delivery.mp4", "captions.srt", "contract.json"))
        make_wide_sidecar_fixture(video, captions, contract)
        if not os.path.lexists(authority_dir):
            initialize_authority(authority_dir)
        return issue_wide_sidecar_grant(authority_dir, video, captions, contract, origin=origin, receiver=receiver)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--authority-dir", required=True, type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("seed-demo", "seed-media-demo", "verify", "plan-resume"):
        options = commands.add_parser(command)
        options.add_argument("--receiver", required=True, choices=("freefall", "hermes"))
        if command in ("verify", "plan-resume"):
            options.add_argument("--grant-id", required=True)
    args = parser.parse_args()

    if args.command == "seed-demo":
        report = seed_demo(args.authority_dir, args.receiver)
    elif args.command == "seed-media-demo":
        report = seed_media_demo(args.authority_dir, args.receiver)
    else:
        service = InspectionService(args.authority_dir, args.receiver)
        operation = service.verify if args.command == "verify" else service.plan_resume
        report = operation(args.grant_id)
    print(json.dumps(report, sort_keys=True, allow_nan=False))
    return int(report.get("status") == "refused")


if __name__ == "__main__":
    raise SystemExit(main())
