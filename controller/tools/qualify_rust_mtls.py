"""Check both rc5/Rust directions over actual TCP/TLS using disposable fixtures."""

import argparse
from contextlib import closing, contextmanager
import http.client
import json
import os
from pathlib import Path
import selectors
import ssl
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread
from urllib.parse import urlsplit

from qualify_remote_identity import ca, leaf, tls_options
from qualify_rust_parity import assert_equal, command, inventory, run_json, seed
from time_stone_preview.enrollment import _enroll_digest, _revoke_identity
from time_stone_preview.inspection import initialize_authority
from time_stone_preview.inspection_cli import seed_demo
from time_stone_preview.remote_inspection import RemoteInspectionClient, _fingerprint, make_remote_server


REFUSED = {'status': 'refused', 'dry_run': True, 'executed': False}
OPS = ('verify', 'plan_resume')


def expected(eligible):
    return [{**REFUSED, 'status': status} for status in (
        ('verified', 'would_inspect') if eligible else ('refused', 'refused')
    )]


@contextmanager
def broker(runtime, binaries, authority, credentials):
    if runtime == 'python':
        with make_remote_server(authority, credentials / 'ca.pem', credentials / 'cert.pem',
                                credentials / 'key.pem') as server:
            worker = Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                yield f'https://localhost:{server.server_port}'
            finally:
                server.shutdown()
                worker.join(timeout=5)
        return

    argv = [command(binaries, 'remote-inspection'), 'serve', '--authority-dir', authority,
            '--dry-run', *tls_options(credentials)]
    with subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout, selectors.EVENT_READ)
                if not selector.select(15):
                    raise TimeoutError('Rust broker did not report a port')
            startup = json.loads(process.stdout.readline())
            assert_equal(startup['dry_run'], True, 'Rust broker startup mode')
            yield f'https://localhost:{startup["port"]}'
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()


def inspect_python(endpoint, credentials, grant, receiver='hermes'):
    service = RemoteInspectionClient(endpoint, credentials / 'ca.pem', credentials / 'cert.pem',
                                     credentials / 'key.pem', receiver)
    return [getattr(service, operation)(grant) for operation in OPS]


def inspect_rust(binaries, endpoint, credentials, grant):
    requests = ''.join(json.dumps({
        'jsonrpc': '2.0', 'id': index, 'method': 'tools/call',
        'params': {'name': name, 'arguments': {'grant_id': grant}},
    }) + '\n' for index, name in enumerate(OPS))
    argv = [command(binaries, 'remote-inspection'), 'hermes', '--endpoint', endpoint,
            *tls_options(credentials)]
    process = subprocess.run(argv, input=requests, text=True, capture_output=True, timeout=20, check=True)
    messages = [json.loads(line) for line in process.stdout.splitlines()]
    assert_equal([message['id'] for message in messages], list(range(len(OPS))), 'remote stdio IDs')
    assert_equal([message['result']['isError'] for message in messages],
                 [False] * len(OPS), 'remote stdio errors')
    return [json.loads(message['result']['content'][0]['text']) for message in messages]


def transport_refuses(endpoint, credentials, *, no_identity=False, legacy_tls=False):
    parsed = urlsplit(endpoint)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile=credentials / 'ca.pem')
    context.minimum_version = ssl.TLSVersion.TLSv1_2 if legacy_tls else ssl.TLSVersion.TLSv1_3
    if legacy_tls:
        context.maximum_version = ssl.TLSVersion.TLSv1_2
    if not no_identity:
        context.load_cert_chain(credentials / 'cert.pem', credentials / 'key.pem')
    with closing(http.client.HTTPSConnection(parsed.hostname, parsed.port, context=context, timeout=5)) as connection:
        try:
            connection.request('POST', '/v1/inspection', '{}', {'Content-Type': 'application/json'})
            connection.getresponse()
        except (OSError, http.client.HTTPException):
            return
    raise AssertionError('peer outside the negotiated TLS policy reached the broker')


def qualify(binaries, root, freefall_python):
    issuer = ca(root / 'issuer', 'ephemeral interoperability issuer')
    unrelated = ca(root / 'unrelated', 'ephemeral unrelated issuer')
    server = leaf(root, 'server', issuer, server=True)
    old = leaf(root, 'old', issuer)
    new = leaf(root, 'new', issuer)
    freefall = leaf(root, 'freefall', issuer) if freefall_python else None
    foreign = leaf(root, 'foreign', unrelated)
    # The foreign peer trusts the broker so failure tests client authentication.
    (foreign / 'ca.pem').write_bytes((server / 'ca.pem').read_bytes())
    for bundle in filter(None, (server, old, new, foreign, freefall)):
        for name in ('ca.pem', 'cert.pem', 'key.pem'):
            (bundle / name).chmod(0o600)
    malformed = root / 'not-a-certificate.pem'
    malformed.write_text('-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n',
                         encoding='ascii')
    malformed.chmod(0o600)

    def operator(verb, authority, *args):
        return run_json(command(binaries, 'remote-inspection'), verb, '--authority-dir', authority, *args)

    rows = []
    profile = root / 'time-stone.toml'
    profile.write_text('decider = "structured:openai-compatible:time-stone-inspection"\ndry_run = true\n',
                       encoding='utf-8')
    for runtime in ('python', 'rust'):
        authority = root / f'{runtime}-authority'
        if runtime == 'python':
            initialize_authority(authority, remote=True)
            grant = seed_demo(authority, 'hermes')['grant_id']
            other = seed_demo(authority, 'freefall')['grant_id']
            operator('enroll', authority, '--grant-id', grant, '--host-id', 'rust-operator', '--cert', old / 'cert.pem')
        else:
            operator('init', authority)
            grant = seed(binaries, authority, 'hermes')
            other = seed(binaries, authority, 'freefall')
            _enroll_digest(authority, grant, 'python-operator', _fingerprint(old / 'cert.pem'), version=3)
        # A grant association cannot override the broker's CA trust policy.
        _enroll_digest(authority, other, 'untrusted-issuer', _fingerprint(foreign / 'cert.pem'), version=3)

        if freefall:
            freefall_grant = seed(binaries, authority, 'freefall')
            operator('enroll', authority, '--grant-id', freefall_grant,
                     '--host-id', 'freefall-fixture', '--cert', freefall / 'cert.pem')

        with broker(runtime, binaries, authority, server) as endpoint:
            def both(eligible, credentials, selected_grant=grant, url=endpoint):
                before = inventory(authority)
                assert_equal(inspect_python(url, credentials, selected_grant), expected(eligible), f'Python → {runtime}')
                assert_equal(inspect_rust(binaries, url, credentials, selected_grant), expected(eligible), f'Rust → {runtime}')
                assert_equal(inventory(authority), before, 'remote verifier changed authority')
                rows.append({'broker': runtime, 'eligible': eligible, 'clients': ['Python', 'Rust']})

            if freefall:
                before = inventory(authority)
                result = run_json(command(binaries, 'remote-inspection'), 'freefall',
                                  '--endpoint', endpoint, '--grant-id', freefall_grant,
                                  '--profile', profile, '--freefall-python', freefall_python,
                                  *tls_options(freefall))
                assert_equal(result, {'ready': True, 'advice': 'inspect', 'dry_run': True,
                                      'executed': False}, 'actual Freefall remote session')
                assert_equal(inventory(authority), before, 'Freefall changed remote authority')
            both(True, old)
            for invalid in (malformed, server / 'ca.pem', server / 'cert.pem'):
                before = inventory(authority)
                rejected = subprocess.run([command(binaries, 'remote-inspection'), 'rotate',
                                           '--authority-dir', authority, '--grant-id', grant, '--cert', invalid],
                                          text=True, capture_output=True, timeout=15)
                assert_equal(rejected.returncode, 2, 'invalid certificate rotation exit status')
                assert_equal(rejected.stdout, '', 'invalid certificate rotation report')
                assert 'valid TLS client leaf certificate' in rejected.stderr
                assert_equal(inventory(authority), before, 'invalid certificate changed authority')
            both(True, old)
            both(False, new)
            both(False, old, other)
            both(False, old, url=endpoint.replace('localhost', '127.0.0.1'))
            assert_equal(inspect_python(endpoint, old, grant, 'freefall'), expected(False), 'wrong receiver')
            assert_equal(inspect_python(endpoint, foreign, other, 'freefall'), expected(False), 'foreign issuer')
            transport_refuses(endpoint, old, no_identity=True)
            transport_refuses(endpoint, old, legacy_tls=True)
            operator('rotate', authority, '--grant-id', grant, '--cert', new / 'cert.pem')
            both(False, old)
            both(True, new)
            _revoke_identity(authority, grant, version=3)
            both(False, new)
    return {'matrix': rows, 'positive_and_negative_transport_controls': 'passed',
            'invalid_certificate_rotations_preserved_active_identity': 6, 'scope': 'same-host TCP/TLS', 'actual_freefall_remote': bool(freefall)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', required=True, type=Path)
    parser.add_argument('--freefall-python', type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    with TemporaryDirectory(prefix='time-stone-rust-mtls-') as scratch:
        report = qualify(args.bin_dir.resolve(), Path(scratch).resolve(), args.freefall_python)
    print(json.dumps(report, sort_keys=True))


if __name__ == '__main__':
    main()
