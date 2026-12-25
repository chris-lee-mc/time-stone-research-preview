"""Copy the reviewed source subset from the exact R3 wheel and source tar."""

import argparse
import ast
import hashlib
import json
from pathlib import Path
import tarfile
from zipfile import ZipFile


ROOT = Path(__file__).resolve().parents[1]
WHEEL_HASH = "6f09647d8af100bd0ce2f59aad6d85094ef63ee937447447a3be3c998e9c9b7a"
SOURCE_HASH = "780168ecc5e4352b12ba034d73ca82f2e4c602928d517a063d76b2554e8b66a5"
MODULES = (
    "act/keys.py",
    "commands.py",
    "draw.py",
    "elements.py",
    "open_links.py",
    "providers/base.py",
    "providers/conditional_dispatch.py",
    "providers/desktop_completion.py",
    "providers/scope.py",
    "providers/scope_host.py",
    "providers/scoped_settings.py",
    "providers/session_evidence.py",
    "providers/unified.py",
    "redact.py",
    "tlds.py",
    "typed_text.py",
    "types.py",
)
LICENSE = "freefall-0.3.1.dist-info/licenses/LICENSE"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def collect(wheel, source):
    if sha(wheel.read_bytes()) != WHEEL_HASH or sha(source.read_bytes()) != SOURCE_HASH:
        raise SystemExit("R3 archive digest mismatch")
    manifest = {
        "r3_wheel_sha256": WHEEL_HASH,
        "r3_source_sha256": SOURCE_HASH,
        "files": {},
    }
    files = {}

    def record(dest, origin, member, original, data=None):
        files[dest] = original if data is None else data
        manifest["files"][dest] = {
            "archive": origin,
            "member": member,
            "original_sha256": sha(original),
            "sha256": sha(files[dest]),
        }

    with ZipFile(wheel) as archive:
        for name in MODULES:
            member = "freefall/" + name
            record(
                "src/time_stone_preview/" + name, "wheel", member, archive.read(member)
            )
        record("LICENSE", "wheel", LICENSE, archive.read(LICENSE))
        member = "freefall/config.py"
        original = archive.read(member)
        source_text = original.decode()
        (assignment,) = (
            node
            for node in ast.parse(source_text).body
            if isinstance(node, ast.AnnAssign)
            and isinstance(node.target, ast.Name)
            and node.target.id == "DEFAULT_KEY_ENVS"
        )
        table = ast.get_source_segment(source_text, assignment)
        data = (
            '"""R3 key environment names used by local error redaction."""\n\n'
            + table
            + "\n"
        ).encode()
        record("src/time_stone_preview/config.py", "wheel", member, original, data)
    with tarfile.open(source, "r:") as archive:
        for member, dest in (
            ("research/timecube/unified/train.py", "src/time_stone_preview/fit.py"),
            ("tests/test_desktop_completion.py", "tests/test_r3_completion.py"),
        ):
            handle = archive.extractfile(member)
            if handle is None:
                raise SystemExit(f"R3 source member absent: {member}")
            content = handle.read()
            if content.count(b"from freefall.") != 1:
                raise SystemExit(f"Unexpected import in {member}")
            record(
                dest,
                "source",
                member,
                content,
                content.replace(b"from freefall.", b"from time_stone_preview."),
            )
    files["R3-FILES.json"] = (
        json.dumps(manifest, sort_keys=True, indent=2) + "\n"
    ).encode()
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wheel", required=True, type=Path)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    files = collect(args.wheel, args.source)
    for name, content in files.items():
        path = ROOT / name
        if args.check:
            if path.read_bytes() != content:
                raise SystemExit(f"Package differs from recorded R3 source: {name}")
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
    print(f"Verified {len(files) - 1} R3-derived files")


if __name__ == "__main__":
    main()
