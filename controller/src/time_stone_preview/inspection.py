"""Host-owned, one-use SQLite inspection grants.

Only ``InspectionService.verify`` and ``plan_resume`` belong on a transport.
Initialization, issuance, and actual inspection are trusted host operations. The
root is a single deployment authority, not an output directory; copying it or
configuring different roots creates independent authorities.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import stat
from urllib.parse import quote

_SCHEMA = 'CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT NOT NULL)'
_MAX_BYTES = 16 * 1024 * 1024
_ID = re.compile(r'^[0-9a-f]{32}$')


class InspectionError(ValueError):
    """A trusted operation or authority safety check failed."""


def _supported() -> None:
    if os.name != 'posix' or not hasattr(os, 'geteuid') or not hasattr(os, 'O_NOFOLLOW') or not hasattr(sqlite3.Connection, 'deserialize'):
        raise InspectionError('secure inspection unsupported on this platform')


def _private(path: Path, directory: bool) -> None:
    _supported()
    s = path.lstat()
    if (not (stat.S_ISDIR(s.st_mode) if directory else stat.S_ISREG(s.st_mode))
            or s.st_uid != os.geteuid() or s.st_mode & 0o077
            or (not directory and s.st_nlink != 1)):
        raise InspectionError('unsafe authority permissions or type')


def _root(root: Path) -> Path:
    p = Path(root).absolute()
    # Reject symlinks in every existing path component.
    for part in (p, *p.parents):
        if part.is_symlink():
            raise InspectionError('symlink in authority path')
    _private(p, True)
    return p


def _sidecars(path: Path) -> None:
    for suffix in ('-wal', '-shm', '-journal'):
        p = Path(str(path) + suffix)
        if os.path.lexists(p):
            raise InspectionError('SQLite sidecar present')


def _read(path: Path, private: bool = True) -> bytes:
    if private:
        _private(path, False)
    fd = os.open(path, os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0))
    try:
        a = os.fstat(fd)
        if not stat.S_ISREG(a.st_mode) or a.st_size > _MAX_BYTES:
            raise InspectionError('unsafe or oversized file')
        if private and (a.st_uid != os.geteuid() or a.st_mode & 0o077 or a.st_nlink != 1):
            raise InspectionError('unsafe file permissions')
        chunks = []
        left = _MAX_BYTES + 1
        while left:
            block = os.read(fd, min(left, 65536))
            if not block:
                break
            chunks.append(block)
            left -= len(block)
        b = os.fstat(fd)
        if (a.st_dev, a.st_ino, a.st_size, a.st_mtime_ns, a.st_ctime_ns) != (b.st_dev, b.st_ino, b.st_size, b.st_mtime_ns, b.st_ctime_ns) or not left:
            raise InspectionError('file changed during read')
        return b''.join(chunks)
    finally:
        os.close(fd)


def _digest(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def _rows(rows) -> list[list]:
    if not isinstance(rows, (list, tuple)) or len(rows) > 10000:
        raise InspectionError('invalid expected rows')
    result = []
    for row in rows:
        if (not isinstance(row, (list, tuple)) or len(row) != 2 or type(row[0]) is not int
                or not -(2**63) <= row[0] < 2**63 or not isinstance(row[1], str)
                or len(row[1].encode('utf-8')) > 65536):
            raise InspectionError('invalid expected row')
        result.append([row[0], row[1]])
    result.sort(key=lambda r: r[0])
    if len({r[0] for r in result}) != len(result):
        raise InspectionError('duplicate expected id')
    return result


def _semantic(raw: bytes, expected: list[list]) -> None:
    # Deserialize into a private in-memory connection. SQLite never opens the
    # source file, cannot use its sidecars, and cannot alter the supplied bytes.
    con = sqlite3.connect(':memory:')
    try:
        con.deserialize(raw)
        con.execute('PRAGMA trusted_schema=OFF')
        con.execute('PRAGMA query_only=ON')
        if con.execute('PRAGMA integrity_check').fetchall() != [('ok',)]:
            raise InspectionError('integrity check failed')
        schema = con.execute("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name").fetchall()
        if schema != [('table', 'items', 'items', _SCHEMA)]:
            raise InspectionError('unexpected schema')
        actual = con.execute('SELECT id, value FROM items ORDER BY id').fetchall()
        if [list(r) for r in actual] != expected or any(type(r[0]) is not int or type(r[1]) is not str for r in actual):
            raise InspectionError('rows differ')
    finally:
        con.close()


def _fsync_dir(path: Path) -> None:
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _write(path: Path, data: bytes) -> None:
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, 'O_NOFOLLOW', 0), 0o600)
    with os.fdopen(fd, 'wb') as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())


def _connect(root: Path, write: bool = False, *, recover: bool = False) -> sqlite3.Connection:
    _private(root / 'grants.sqlite3', False)
    db = root / 'grants.sqlite3'
    # WAL cannot safely be ignored or accepted as part of an unpinned registry.
    for suffix in ('-wal', '-shm', '-journal'):
        sidecar = Path(str(db) + suffix)
        if os.path.lexists(sidecar):
            if not (recover and write and suffix == '-journal'):
                raise InspectionError('authority sidecar present')
            _private(sidecar, False)
    con = sqlite3.connect('file:' + quote(str(db), safe='/') + ('?mode=rw' if write else '?mode=ro'), uri=True, isolation_level=None, timeout=10)
    con.row_factory = sqlite3.Row
    try:
        if write:
            con.execute('PRAGMA synchronous=FULL')
            con.execute('PRAGMA fullfsync=ON')
        else:
            con.execute('PRAGMA query_only=ON')
        _authority_version(con)
    except (sqlite3.Error, InspectionError):
        con.close()
        raise
    return con


def _authority_version(con: sqlite3.Connection) -> int:
    version = con.execute('PRAGMA user_version').fetchone()[0]
    if version not in (1, 2, 3):
        raise InspectionError('unsupported authority')
    return version


def managed_authority(root: Path) -> bool:
    try:
        con = _connect(_root(root))
        try:
            return _authority_version(con) == 2
        finally:
            con.close()
    except sqlite3.Error as exc:
        raise InspectionError('authority unavailable') from exc


def initialize_authority(root: Path, *, managed: bool = False, remote: bool = False) -> None:
    """Trusted host: create a fresh private authority; never reset an existing one."""
    _supported()
    if managed and remote:
        raise InspectionError('choose one authority authentication mode')
    p = Path(root).absolute()
    if any(part.is_symlink() for part in (p, *p.parents)):
        raise InspectionError('symlink in authority path')
    p.mkdir(mode=0o700, parents=False, exist_ok=False)
    p = _root(p)
    (p / 'grants').mkdir(mode=0o700)
    _write(p / 'grants.sqlite3', b'')
    con = sqlite3.connect(str(p / 'grants.sqlite3'), isolation_level=None)
    try:
        con.execute('PRAGMA synchronous=FULL')
        con.execute('PRAGMA fullfsync=ON')
        con.execute('BEGIN IMMEDIATE')
        con.execute("CREATE TABLE grants (grant_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, origin TEXT NOT NULL, receiver TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('issued','claimed','inspected')), attempt_id TEXT, receipt TEXT)")
        if managed or remote:
            con.execute('''CREATE TABLE enrollments (
                credential_hash TEXT PRIMARY KEY,
                grant_id TEXT NOT NULL REFERENCES grants(grant_id),
                host_id TEXT NOT NULL,
                manifest_sha256 TEXT NOT NULL,
                revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1))
            )''')
            con.execute('CREATE UNIQUE INDEX active_enrollment ON enrollments(grant_id) WHERE revoked=0')
        version = 3 if remote else 2 if managed else 1
        con.execute(f'PRAGMA user_version={version}')
        con.execute('COMMIT')
    finally:
        con.close()
    _fsync_dir(p)
    _fsync_dir(p.parent)


def _issuance_root(root: Path, origin: str, receiver: str) -> Path:
    if {origin, receiver} != {'hermes', 'freefall'}:
        raise InspectionError('origin and receiver must be distinct recognized hosts')
    directory = _root(root)
    _private(directory / 'grants', True)
    return directory


def _store_grant(root: Path, manifest: dict, artifacts: dict[str, bytes]) -> dict:
    encoded = json.dumps(manifest, sort_keys=True, separators=(',', ':'), ensure_ascii=True).encode() + b'\n'
    if len(encoded) > _MAX_BYTES:
        raise InspectionError('manifest exceeds the verification size limit')
    digest = _digest(encoded)
    grant_id = manifest['grant_id']
    directory = root / 'grants' / grant_id
    directory.mkdir(mode=0o700)
    for name, data in artifacts.items():
        _write(directory / name, data)
    _write(directory / 'manifest.json', encoded)
    _fsync_dir(directory)
    _fsync_dir(directory.parent)
    con = _connect(root, True)
    try:
        con.execute('BEGIN IMMEDIATE')
        con.execute('INSERT INTO grants VALUES (?, ?, ?, ?, ?, NULL, NULL)',
                    (grant_id, digest, manifest['origin'], manifest['receiver'], 'issued'))
        con.execute('COMMIT')
    finally:
        con.close()
    return {'grant_id': grant_id, 'manifest_sha256': digest, 'state': 'issued'}


def issue_sqlite_grant(root: Path, source: Path, *, origin: str, receiver: str, expected_rows) -> dict:
    """Trusted host: snapshot a correct standalone SQLite artifact and enroll it."""
    root = _issuance_root(root, origin, receiver)
    expected = _rows(expected_rows)
    source = Path(source)
    _sidecars(source)
    raw = _read(source, private=False)
    _sidecars(source)
    _semantic(raw, expected)
    manifest = {'version': 1, 'grant_id': secrets.token_hex(16), 'origin': origin, 'receiver': receiver,
                'action': 'inspect', 'budget': 1, 'artifact_bytes': len(raw), 'artifact_sha256': _digest(raw), 'expected_rows': expected}
    return _store_grant(root, manifest, {'artifact.sqlite3': raw})


def issue_wide_sidecar_grant(root: Path, video: Path, srt: Path, contract: Path, *, origin: str, receiver: str) -> dict:
    """Trusted host only: enroll and pin a narrow silent-video snapshot."""
    from .media_inspection import verify_media
    root = _issuance_root(root, origin, receiver)
    parts = [_read(Path(x), private=False) for x in (video, srt, contract)]
    try:
        verify_media(*parts)
    except (ValueError, KeyError, TypeError) as exc:
        raise InspectionError('invalid media') from exc
    artifacts = dict(zip(('delivery.mp4', 'captions.srt', 'contract.json'), parts))
    files = {name: {'bytes': len(data), 'sha256': _digest(data)} for name, data in artifacts.items()}
    manifest = {'version': 2, 'grant_id': secrets.token_hex(16), 'origin': origin, 'receiver': receiver,
                'action': 'inspect', 'budget': 1, 'kind': 'wide_sidecar', 'files': files}
    return _store_grant(root, manifest, artifacts)


def _snapshot(root: Path, row: sqlite3.Row) -> tuple[dict, bytes | tuple[bytes, ...]]:
    _private(root / 'grants', True)
    directory = root / 'grants' / row['grant_id']
    _private(directory, True)
    raw_manifest = _read(directory / 'manifest.json')
    if _digest(raw_manifest) != row['manifest_sha256']:
        raise InspectionError('manifest digest mismatch')
    m = json.loads(raw_manifest)
    if not isinstance(m, dict):
        raise InspectionError('invalid manifest')
    if m.get('version') == 2:
        names = ('delivery.mp4', 'captions.srt', 'contract.json')
        if (set(m) != {'version', 'grant_id', 'origin', 'receiver', 'action', 'budget', 'kind', 'files'}
                or m['grant_id'] != row['grant_id'] or m['origin'] != row['origin']
                or m['receiver'] != row['receiver'] or m['action'] != 'inspect'
                or type(m['budget']) is not int or m['budget'] != 1 or m['kind'] != 'wide_sidecar'
                or not isinstance(m['files'], dict) or set(m['files']) != set(names)
                or set(os.listdir(directory)) != set(names) | {'manifest.json'}):
            raise InspectionError('invalid media manifest')
        parts = []
        for name in names:
            entry = m['files'][name]
            raw = _read(directory / name)
            if (not isinstance(entry, dict) or set(entry) != {'bytes', 'sha256'}
                    or type(entry['bytes']) is not int or entry['bytes'] != len(raw)
                    or entry['sha256'] != _digest(raw)):
                raise InspectionError('media digest mismatch')
            parts.append(raw)
        return m, tuple(parts)
    if set(os.listdir(directory)) != {'manifest.json', 'artifact.sqlite3'}:
        raise InspectionError('unexpected grant files')
    if (set(m) != {'version', 'grant_id', 'origin', 'receiver', 'action', 'budget', 'artifact_bytes', 'artifact_sha256', 'expected_rows'}
            or m['version'] != 1 or m['grant_id'] != row['grant_id'] or m['origin'] != row['origin']
            or m['receiver'] != row['receiver'] or m['action'] != 'inspect' or type(m['budget']) is not int or m['budget'] != 1
            or _rows(m['expected_rows']) != m['expected_rows']):
        raise InspectionError('invalid manifest')
    artifact = directory / 'artifact.sqlite3'
    _sidecars(artifact)
    raw = _read(artifact)
    _sidecars(artifact)
    if type(m['artifact_bytes']) is not int or len(raw) != m['artifact_bytes'] or _digest(raw) != m['artifact_sha256']:
        raise InspectionError('artifact digest mismatch')
    return m, raw


def _inspect_semantic(manifest: dict, raw) -> None:
    if manifest['version'] == 1:
        _semantic(raw, manifest['expected_rows'])
    else:
        from .media_inspection import verify_media
        try:
            verify_media(*raw)
        except (ValueError, KeyError, TypeError) as exc:
            raise InspectionError('invalid media') from exc


def _check_snapshot(root: Path, row: sqlite3.Row, semantic: bool) -> dict:
    grant_id = row['grant_id']
    if row['state'] != 'issued':
        return {'status': 'refused', 'reason': 'grant_consumed', 'grant_id': grant_id, 'state': row['state']}
    manifest, raw = _snapshot(root, row)
    if semantic:
        _inspect_semantic(manifest, raw)
    return {'status': 'verified', 'reason': 'eligible', 'grant_id': grant_id, 'state': 'issued', 'manifest_sha256': row['manifest_sha256']}


class InspectionService:
    """Transport-safe read-only view of an existing host-owned authority."""
    def __init__(self, root: Path, receiver: str, *, credential: str | None = None):
        if receiver not in ('hermes', 'freefall'):
            raise ValueError('unknown receiver')
        self.root = Path(root)
        self.receiver = receiver
        self._credential = credential

    def with_credential(self, credential: str) -> InspectionService:
        return InspectionService(self.root, self.receiver, credential=credential)

    def verify(self, grant_id: str) -> dict:
        return self._preflight(grant_id, semantic=True)

    def _preflight(self, grant_id: str, *, semantic: bool) -> dict:
        if not isinstance(grant_id, str) or not _ID.fullmatch(grant_id):
            return {'status': 'refused', 'reason': 'invalid_grant_id'}
        try:
            root = _root(self.root)
            con = _connect(root)
            try:
                con.execute('BEGIN')
                version = _authority_version(con)
                if version == 3:
                    return {'status': 'refused', 'reason': 'remote_identity_required'}
                if version == 2:
                    from .enrollment import authenticated_grant
                    row = authenticated_grant(con, self._credential, grant_id, self.receiver)
                    if row is None:
                        return {'status': 'refused', 'reason': 'enrollment_required'}
                    return _check_snapshot(root, row, semantic)
                if self._credential is not None:
                    return {'status': 'refused', 'reason': 'enrollment_required'}
                row = con.execute('SELECT * FROM grants WHERE grant_id=?', (grant_id,)).fetchone()
            finally:
                con.close()
            if row is None:
                return {'status': 'refused', 'reason': 'unknown_grant', 'grant_id': grant_id}
            if row['receiver'] != self.receiver:
                return {'status': 'refused', 'reason': 'receiver_mismatch', 'grant_id': grant_id}
            return _check_snapshot(root, row, semantic)
        except (OSError, sqlite3.Error, InspectionError, ValueError, TypeError, KeyError, UnicodeError):
            return {'status': 'refused', 'reason': 'invalid_or_unavailable', 'grant_id': grant_id}

    def plan_resume(self, grant_id: str) -> dict:
        result = self.verify(grant_id)
        result.update(dry_run=True, executed=False)
        if result['status'] == 'verified':
            result['status'] = 'would_inspect'
        return result


def inspect_grant(root: Path, receiver: str, grant_id: str, *, action: str = 'inspect') -> dict:
    """Trusted host only: consume once, then independently inspect and record receipt.

    Failure after the durable claim intentionally leaves the grant consumed.
    """
    if action != 'inspect':
        raise InspectionError('only inspect is permitted')
    service = InspectionService(root, receiver)
    verified = service._preflight(grant_id, semantic=False)
    if verified['status'] != 'verified':
        return verified
    p = _root(root)
    attempt = secrets.token_hex(16)
    con = None
    try:
        con = _connect(p, True)
        con.execute('BEGIN IMMEDIATE')
    except (OSError, sqlite3.Error, InspectionError):
        if con is not None:
            con.close()
        return {'status': 'refused', 'reason': 'invalid_or_unavailable', 'grant_id': grant_id}
    try:
        cur = con.execute("UPDATE grants SET state='claimed', attempt_id=? WHERE grant_id=? AND receiver=? AND state='issued' AND manifest_sha256=?", (attempt, grant_id, receiver, verified['manifest_sha256']))
        if cur.rowcount != 1:
            con.execute('ROLLBACK')
            return {'status': 'refused', 'reason': 'grant_consumed', 'grant_id': grant_id}
        con.execute('COMMIT')
        row = con.execute('SELECT * FROM grants WHERE grant_id=?', (grant_id,)).fetchone()
        m, raw = _snapshot(p, row)
        _inspect_semantic(m, raw)
        # Re-read after inspection, detecting changes while it ran.
        m2, raw2 = _snapshot(p, row)
        if m2 != m or raw2 != raw:
            raise InspectionError('artifact changed during inspection')
        artifact_sha = m['artifact_sha256'] if m['version'] == 1 else m['files']['delivery.mp4']['sha256']
        receipt = {'grant_id': grant_id, 'attempt_id': attempt, 'action': 'inspect', 'manifest_sha256': row['manifest_sha256'], 'artifact_sha256': artifact_sha, 'origin': row['origin'], 'receiver': receiver, 'result': 'passed'}
        encoded = json.dumps(receipt, sort_keys=True, separators=(',', ':'))
        con.execute('BEGIN IMMEDIATE')
        cur = con.execute("UPDATE grants SET state='inspected', receipt=? WHERE grant_id=? AND state='claimed' AND attempt_id=?", (encoded, grant_id, attempt))
        if cur.rowcount != 1:
            raise InspectionError('claim changed')
        con.execute('COMMIT')
        return {'status': 'inspected', 'receipt': receipt, 'receipt_sha256': _digest(encoded.encode())}
    finally:
        con.close()
