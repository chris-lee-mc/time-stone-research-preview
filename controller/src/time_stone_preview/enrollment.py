"""Operator-managed credentials for local, read-only inspection."""

from __future__ import annotations

import argparse
from contextlib import closing, contextmanager
import json
from pathlib import Path
import re
import secrets
import sqlite3

from .inspection import (
    InspectionError, _ID, _authority_version, _connect, _digest, _fsync_dir,
    _read, _root, _write, initialize_authority,
)


_CREDENTIAL = re.compile(r'ts1_[A-Za-z0-9_-]{43}\Z')
_HOST_ID = re.compile(r'[A-Za-z0-9][A-Za-z0-9._:-]{0,127}\Z')


def _credential_hash(credential: str | None) -> str | None:
    if isinstance(credential, str) and _CREDENTIAL.fullmatch(credential):
        return _digest(credential.encode('ascii'))
    return None


def read_credential(path: Path) -> str:
    path = Path(path).absolute()
    _root(path.parent)
    credential = _read(path).decode('ascii').removesuffix('\n')
    if _credential_hash(credential) is None:
        raise InspectionError('invalid enrollment credential')
    return credential


def mint_credential(path: Path) -> None:
    """Create a private credential file for the operator to provision."""
    path = Path(path).absolute()
    _root(path.parent)
    _write(path, ('ts1_' + secrets.token_urlsafe(32) + '\n').encode('ascii'))
    _fsync_dir(path.parent)


def authenticated_grant(
    con: sqlite3.Connection, credential: str | None, grant_id: str, receiver: str
) -> sqlite3.Row | None:
    """Check the enrollment and grant in the same inspection read transaction."""
    digest = _credential_hash(credential)
    if digest is None:
        return None
    return _authenticated_digest(con, digest, grant_id, receiver)


def _authenticated_digest(con: sqlite3.Connection, digest: str, grant_id: str, receiver: str):
    return con.execute(
        '''SELECT grants.* FROM enrollments JOIN grants USING (grant_id)
           WHERE enrollments.credential_hash = ? AND enrollments.revoked = 0
             AND grants.grant_id = ? AND grants.receiver = ?
             AND grants.manifest_sha256 = enrollments.manifest_sha256''',
        (digest, grant_id, receiver),
    ).fetchone()


@contextmanager
def _operator_transaction(root: Path, *, version: int = 2):
    with closing(_connect(_root(root), write=True, recover=True)) as con:
        if _authority_version(con) != version:
            raise InspectionError('authority authentication mode does not match')
        con.execute('BEGIN IMMEDIATE')
        yield con
        con.execute('COMMIT')


def _grant(con: sqlite3.Connection, grant_id: str) -> sqlite3.Row:
    if not isinstance(grant_id, str) or not _ID.fullmatch(grant_id):
        raise InspectionError('invalid grant id')
    row = con.execute(
        'SELECT * FROM grants WHERE grant_id=? AND state=\'issued\'', (grant_id,)
    ).fetchone()
    if row is None:
        raise InspectionError('an issued grant is required')
    return row


def _active(con: sqlite3.Connection, grant_id: str) -> sqlite3.Row | None:
    return con.execute(
        'SELECT * FROM enrollments WHERE grant_id=? AND revoked=0', (grant_id,)
    ).fetchone()


def _insert(con: sqlite3.Connection, grant: sqlite3.Row, host_id: str, digest: str | None) -> None:
    if digest is None:
        raise InspectionError('invalid enrollment credential')
    if con.execute('SELECT 1 FROM enrollments WHERE credential_hash=?', (digest,)).fetchone():
        raise InspectionError('credential has already been provisioned')
    con.execute(
        '''INSERT INTO enrollments (credential_hash, grant_id, host_id, manifest_sha256)
           VALUES (?, ?, ?, ?)''',
        (digest, grant['grant_id'], host_id, grant['manifest_sha256']),
    )


def enroll(root: Path, grant_id: str, host_id: str, credential: str) -> None:
    """Enroll one credential for a previously unenrolled saved artifact."""
    _enroll_digest(root, grant_id, host_id, _credential_hash(credential))


def _enroll_digest(root: Path, grant_id: str, host_id: str, digest: str | None, *, version: int = 2) -> None:
    if not isinstance(host_id, str) or not _HOST_ID.fullmatch(host_id):
        raise InspectionError('invalid host identifier')
    with _operator_transaction(root, version=version) as con:
        grant = _grant(con, grant_id)
        if con.execute('SELECT 1 FROM enrollments WHERE grant_id=?', (grant_id,)).fetchone():
            raise InspectionError('grant already has enrollment history')
        _insert(con, grant, host_id, digest)


def rotate(root: Path, grant_id: str, credential: str) -> None:
    """Replace an active credential and retire the old one in one commit."""
    _rotate_digest(root, grant_id, _credential_hash(credential))


def _rotate_digest(root: Path, grant_id: str, digest: str | None, *, version: int = 2) -> None:
    with _operator_transaction(root, version=version) as con:
        grant = _grant(con, grant_id)
        current = _active(con, grant_id)
        if current is None:
            raise InspectionError('an active enrollment is required')
        if current['manifest_sha256'] != grant['manifest_sha256']:
            raise InspectionError('grant revision no longer matches its enrollment')
        con.execute('UPDATE enrollments SET revoked=1 WHERE grant_id=? AND revoked=0', (grant_id,))
        _insert(con, grant, current['host_id'], digest)


def revoke(root: Path, grant_id: str) -> None:
    """Permanently revoke an enrolled grant. Safe to repeat after a lost reply."""
    _revoke_identity(root, grant_id)


def _revoke_identity(root: Path, grant_id: str, *, version: int = 2) -> None:
    with _operator_transaction(root, version=version) as con:
        _grant(con, grant_id)
        if not con.execute('SELECT 1 FROM enrollments WHERE grant_id=?', (grant_id,)).fetchone():
            raise InspectionError('grant has no enrollment')
        con.execute('UPDATE enrollments SET revoked=1 WHERE grant_id=? AND revoked=0', (grant_id,))


def provision(root: Path, grant_id: str, path: Path, *, host_id: str | None = None) -> None:
    """Stage a new private file, then enroll it or rotate the existing credential."""
    # The file is durable before the registry can point at it. It remains for
    # operator reconciliation if the outcome of the database commit is unknown.
    mint_credential(path)
    credential = read_credential(path)
    if host_id is None:
        rotate(root, grant_id, credential)
    else:
        enroll(root, grant_id, host_id, credential)


def status(root: Path, grant_id: str, *, credential: str | None = None) -> dict:
    """Report enrollment state without revealing credentials or their hashes."""
    with closing(_connect(_root(root))) as con:
        con.execute('BEGIN')
        if _authority_version(con) != 2:
            raise InspectionError('a managed authority is required')
        grant = _grant(con, grant_id)
        row = con.execute(
            'SELECT host_id, revoked FROM enrollments WHERE grant_id=? ORDER BY revoked LIMIT 1',
            (grant_id,),
        ).fetchone()
        state = 'unenrolled' if row is None else 'revoked' if row['revoked'] else 'active'
        result = {'grant_id': grant_id, 'receiver': grant['receiver'], 'status': state,
                  'host_id': row['host_id'] if row is not None else None}
        if credential is not None:
            result['credential_active'] = (
                authenticated_grant(con, credential, grant_id, grant['receiver']) is not None
            )
        return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    for name in ('init', 'mint', 'enroll', 'rotate', 'provision', 'replace', 'revoke', 'status', 'recover'):
        command = commands.add_parser(name)
        if name != 'mint':
            command.add_argument('--authority-dir', required=True, type=Path)
        if name not in ('init', 'mint', 'recover'):
            command.add_argument('--grant-id', required=True)
        if name in ('mint', 'enroll', 'rotate', 'provision', 'replace'):
            command.add_argument('--credential-file', required=True, type=Path)
        if name == 'status':
            command.add_argument('--credential-file', type=Path)
        if name in ('enroll', 'provision'):
            command.add_argument('--host-id', required=True)
    args = parser.parse_args()
    try:
        if args.command == 'mint':
            mint_credential(args.credential_file)
            report = {'status': 'credential_created'}
        elif args.command == 'init':
            initialize_authority(args.authority_dir, managed=True)
            report = {'status': 'initialized', 'dry_run_only': True}
        elif args.command == 'recover':
            with _operator_transaction(args.authority_dir):
                pass
            report = {'status': 'authority_available'}
        else:
            root, grant = args.authority_dir, args.grant_id
            if args.command == 'enroll':
                enroll(root, grant, args.host_id, read_credential(args.credential_file))
            elif args.command == 'rotate':
                rotate(root, grant, read_credential(args.credential_file))
            elif args.command in ('provision', 'replace'):
                provision(root, grant, args.credential_file, host_id=getattr(args, 'host_id', None))
            elif args.command == 'revoke':
                revoke(root, grant)
            path = getattr(args, 'credential_file', None)
            report = status(root, grant, credential=read_credential(path) if path is not None else None)
    except (InspectionError, OSError, sqlite3.Error, UnicodeError) as exc:
        parser.error(str(exc) if isinstance(exc, InspectionError) else 'enrollment operation unavailable')
    print(json.dumps(report, sort_keys=True))


if __name__ == '__main__':
    main()
