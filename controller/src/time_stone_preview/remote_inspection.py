"""Operate or connect to a mutual-TLS, dry-run inspection authority."""

from __future__ import annotations

import argparse
import asyncio
from contextlib import closing
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import ipaddress
import json
from pathlib import Path
import re
import secrets
import sqlite3
import ssl
from urllib.parse import urlsplit

from .decision_server import _NumericHTTPServer
from .enrollment import _authenticated_digest, _enroll_digest, _operator_transaction, _revoke_identity, _rotate_digest
from .inspection import (
    InspectionError, _ID, _authority_version, _check_snapshot, _connect, _digest,
    _private, _read, _root, initialize_authority,
)


_PATH = '/v1/inspection'
_LIMIT = 4096
_REFUSED = {'status': 'refused', 'dry_run': True, 'executed': False}
_PEM = re.compile(r'-----BEGIN CERTIFICATE-----\r?\n[A-Za-z0-9+/=\r\n]+-----END CERTIFICATE-----')


def _file(path: Path) -> Path:
    path = Path(path).absolute()
    _root(path.parent)
    _private(path, False)
    return path


def _fingerprint(certificate: Path) -> str:
    pem = _read(_file(certificate)).decode('ascii').strip()
    if not _PEM.fullmatch(pem):
        raise InspectionError('provide one leaf certificate')
    return _digest(ssl.PEM_cert_to_DER_cert(pem))


def _tls(ca: Path, cert: Path, key: Path, *, server: bool) -> ssl.SSLContext:
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER if server else ssl.PROTOCOL_TLS_CLIENT)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.verify_mode = ssl.CERT_REQUIRED
    context.load_verify_locations(cafile=str(_file(ca)))
    context.load_cert_chain(str(_file(cert)), str(_file(key)))
    return context


def _inspection(root: Path, request, peer_certificate: bytes | None) -> dict:
    if (not peer_certificate or not isinstance(request, dict)
            or set(request) != {'operation', 'grant_id', 'receiver'}):
        return dict(_REFUSED)
    operation, grant, receiver = request['operation'], request['grant_id'], request['receiver']
    if (operation not in ('verify', 'plan_resume') or receiver not in ('freefall', 'hermes')
            or not isinstance(grant, str) or not _ID.fullmatch(grant)):
        return dict(_REFUSED)
    try:
        with closing(_connect(_root(root))) as con:
            con.execute('BEGIN')
            if _authority_version(con) != 3:
                return dict(_REFUSED)
            row = _authenticated_digest(con, _digest(peer_certificate), grant, receiver)
            if row is not None and _check_snapshot(root, row, True)['status'] == 'verified':
                return {**_REFUSED, 'status': 'verified' if operation == 'verify' else 'would_inspect'}
    except (OSError, sqlite3.Error, ValueError, TypeError, KeyError):
        pass
    return dict(_REFUSED)


def make_remote_server(root: Path, ca: Path, cert: Path, key: Path, *,
                       host: str = '127.0.0.1', port: int = 0) -> ThreadingHTTPServer:
    """Accept only verified TLS client certificates and read-only operations."""
    root = _root(root)
    with closing(_connect(root)) as con:
        if _authority_version(con) != 3:
            raise InspectionError('a remote-only authority is required')
    address = str(ipaddress.IPv4Address(host))
    context = _tls(ca, cert, key, server=True)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format, *args):
            pass

        def do_POST(self):
            response = _REFUSED
            try:
                lengths = self.headers.get_all('Content-Length', [])
                if (self.path == _PATH and len(lengths) == 1
                        and self.headers.get_content_type() == 'application/json'
                        and not any(name in self.headers for name in (
                            'Transfer-Encoding', 'Authorization', 'X-Client-Cert',
                            'X-Forwarded-Client-Cert', 'Forwarded',
                        ))):
                    length = int(lengths[0])
                    if 0 < length <= _LIMIT:
                        request = json.loads(self.rfile.read(length))
                        response = _inspection(root, request, self.connection.getpeercert(binary_form=True))
            except (OSError, ValueError, RecursionError):
                pass
            body = json.dumps(response, separators=(',', ':')).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    class Server(_NumericHTTPServer):
        def finish_request(self, stream, client_address):
            stream.settimeout(5)
            try:
                with context.wrap_socket(stream, server_side=True) as peer:
                    super().finish_request(peer, client_address)
            except (OSError, ssl.SSLError):
                pass

    return Server((address, port), Handler)


class RemoteInspectionClient:
    """Use explicit trust roots, hostname verification and a private client key."""

    def __init__(self, endpoint: str, ca: Path, cert: Path, key: Path, receiver: str):
        url = urlsplit(endpoint)
        if (url.scheme != 'https' or not url.hostname or not url.port
                or url.path not in ('', '/') or url.username is not None or url.password is not None
                or url.query or url.fragment or receiver not in ('freefall', 'hermes')):
            raise InspectionError('invalid remote inspection endpoint or receiver')
        self._host, self._port = url.hostname, url.port
        self._receiver = receiver
        self._context = _tls(ca, cert, key, server=False)

    def _call(self, operation: str, grant_id: str) -> dict:
        connection = http.client.HTTPSConnection(
            self._host, self._port, context=self._context, timeout=5
        )
        try:
            connection.request(
                'POST', _PATH, json.dumps({
                    'operation': operation, 'grant_id': grant_id, 'receiver': self._receiver,
                }), {'Content-Type': 'application/json'},
            )
            response = connection.getresponse()
            if response.status == 200:
                result = json.loads(response.read(_LIMIT + 1))
                permitted = 'verified' if operation == 'verify' else 'would_inspect'
                if (isinstance(result, dict) and result.get('status') == permitted
                        and result.get('dry_run') is True and result.get('executed') is False):
                    return {**_REFUSED, 'status': permitted}
        except (OSError, http.client.HTTPException, ValueError, RecursionError):
            pass
        finally:
            connection.close()
        return dict(_REFUSED)

    def verify(self, grant_id: str) -> dict:
        return self._call('verify', grant_id)

    def plan_resume(self, grant_id: str) -> dict:
        return self._call('plan_resume', grant_id)


class LocalSessionGate:
    """Authorize the ephemeral Freefall bridge without handing it a TLS key."""

    def __init__(self, remote: RemoteInspectionClient, credential: str):
        self._remote = remote
        self._credential = credential

    def with_credential(self, proposed: str):
        if proposed.isascii() and secrets.compare_digest(proposed, self._credential):
            return self._remote
        return self

    def verify(self, grant_id: str) -> dict:
        return dict(_REFUSED)

    def plan_resume(self, grant_id: str) -> dict:
        return dict(_REFUSED)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    for name in ('init', 'enroll', 'rotate', 'revoke', 'recover', 'serve', 'freefall', 'hermes'):
        command = commands.add_parser(name)
        if name not in ('freefall', 'hermes'):
            command.add_argument('--authority-dir', required=True, type=Path)
        if name in ('enroll', 'rotate', 'revoke', 'freefall'):
            command.add_argument('--grant-id', required=True)
        if name in ('enroll', 'rotate', 'serve', 'freefall', 'hermes'):
            command.add_argument('--cert', required=True, type=Path)
        if name in ('serve', 'freefall', 'hermes'):
            command.add_argument('--key', required=True, type=Path)
            command.add_argument('--ca', required=True, type=Path)
        if name in ('freefall', 'hermes'):
            command.add_argument('--endpoint', required=True)
        if name == 'enroll':
            command.add_argument('--host-id', required=True)
        if name == 'serve':
            command.add_argument('--listen-address', default='127.0.0.1')
            command.add_argument('--port', type=int, default=0)
            command.add_argument('--dry-run', action='store_true', required=True)
        if name == 'freefall':
            command.add_argument('--profile', required=True, type=Path)
    args = parser.parse_args()

    try:
        if args.command == 'serve':
            with make_remote_server(args.authority_dir, args.ca, args.cert, args.key,
                                    host=args.listen_address, port=args.port) as server:
                print(json.dumps({'port': server.server_port, 'dry_run': True}), flush=True)
                try:
                    server.serve_forever()
                except KeyboardInterrupt:
                    pass
            return
        if args.command == 'hermes':
            from .mcp_server import serve
            serve(RemoteInspectionClient(args.endpoint, args.ca, args.cert, args.key, 'hermes'))
            return
        if args.command == 'freefall':
            from .freefall_inspection import _inspection_session, _validate_profile

            async def decide():
                _validate_profile(args.profile)
                remote = RemoteInspectionClient(args.endpoint, args.ca, args.cert, args.key, 'freefall')
                credential = secrets.token_urlsafe(32)
                async with _inspection_session(LocalSessionGate(remote, credential), args.grant_id, credential) as read:
                    return await read()

            result = asyncio.run(decide())
            print(json.dumps(result, sort_keys=True))
            if not result['ready'] or result['advice'] != 'inspect':
                raise SystemExit(1)
            return
        if args.command == 'init':
            initialize_authority(args.authority_dir, remote=True)
        elif args.command == 'enroll':
            _enroll_digest(args.authority_dir, args.grant_id, args.host_id, _fingerprint(args.cert), version=3)
        elif args.command == 'rotate':
            _rotate_digest(args.authority_dir, args.grant_id, _fingerprint(args.cert), version=3)
        elif args.command == 'revoke':
            _revoke_identity(args.authority_dir, args.grant_id, version=3)
        elif args.command == 'recover':
            with _operator_transaction(args.authority_dir, version=3):
                pass
    except (OSError, ValueError, ImportError, RuntimeError, sqlite3.Error) as exc:
        parser.error(str(exc) if isinstance(exc, InspectionError) else 'remote inspection unavailable')
    print(json.dumps({'status': args.command, 'dry_run': True}, sort_keys=True))


if __name__ == '__main__':
    main()
