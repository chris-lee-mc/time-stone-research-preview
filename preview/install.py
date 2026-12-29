"""Verify and activate an offline Time Stone archive in a private prefix."""
import argparse
import fcntl
from hashlib import file_digest
import os
from pathlib import Path
import re
import stat
import tarfile
from tempfile import TemporaryDirectory


def sha256(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def check_files(root):
    inventory = root / 'MANIFEST.sha256'
    if not inventory.is_file():
        inventory = root / 'BIN-SHA256SUMS'
    entries = dict(line.split(None, 1)[::-1] for line in inventory.read_text().splitlines())
    for name, digest in entries.items():
        path = root / name
        if not path.resolve().is_relative_to(root) or not path.is_file() or path.is_symlink() or sha256(path) != digest:
            raise ValueError(f'Invalid package file: {name}')
    binaries = {p.relative_to(root).as_posix() for p in (root / 'bin').iterdir()}
    if len(binaries) not in (7, 9) or not binaries <= entries.keys():
        raise ValueError('Incomplete binary inventory')
    if inventory.name == 'MANIFEST.sha256':
        actual = {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file() and p != inventory}
        if set(entries) != actual:
            raise ValueError('Incomplete package inventory')


def activate(root, archive, checksum):
    if not re.fullmatch(r'[a-f0-9]{64}', checksum) or sha256(archive) != checksum:
        raise ValueError('Archive checksum mismatch')
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = root.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError('Use a private installation prefix')
    root = root.resolve(strict=True)
    with (root / '.install-lock').open('a+b') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        current = root / 'current'
        if current.exists() and not current.is_symlink():
            raise ValueError('current must be a managed symlink')
        version = root / checksum
        if version.is_symlink():
            raise ValueError('Version directory must not be a symlink')
        with TemporaryDirectory(prefix='.install-', dir=root) as scratch:
            temporary = Path(scratch)
            if not version.exists():
                unpacked = temporary / 'unpacked'
                unpacked.mkdir(mode=0o700)
                with tarfile.open(archive, 'r:gz') as bundle:
                    members = bundle.getmembers()
                    if any(not (member.isfile() or member.isdir()) for member in members):
                        raise ValueError('Archive must contain only files and directories')
                    bundle.extractall(unpacked, members=members, filter='data')
                check_files(unpacked)
                unpacked.rename(version)
            else:
                check_files(version)
            replacement = temporary / 'next'
            replacement.symlink_to(version.name, target_is_directory=True)
            replacement.replace(current)
    return version


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('prefix', type=Path)
    parser.add_argument('archive', type=Path)
    parser.add_argument('sha256')
    args = parser.parse_args()
    print(activate(args.prefix, args.archive, args.sha256))
