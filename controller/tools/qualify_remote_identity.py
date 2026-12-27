"""Exercise the installed remote authority and both real client paths."""

import argparse
import asyncio
from contextlib import closing, contextmanager
import importlib.metadata
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import shutil
import signal
import sqlite3
import ssl
import subprocess
import sys
from tempfile import TemporaryFile
from time import monotonic, sleep
from unittest.mock import patch

from time_stone_preview.freefall_inspection import _inspection_session, _validate_profile
from time_stone_preview.inspection import InspectionService
from time_stone_preview.inspection_cli import seed_demo
from time_stone_preview.remote_inspection import LocalSessionGate, RemoteInspectionClient


def checked(stage, argv, **kwargs):
    result = subprocess.run(argv, text=True, capture_output=True, timeout=45, **kwargs)
    if result.returncode:
        detail = ''
        for description in ('Permission denied', 'Operation not permitted', 'invalid argument',
                            'unknown option', 'No such file', 'illegal user name', 'unknown user'):
            if description.casefold() in result.stderr.casefold():
                detail = f' reason={description.replace(" ", "_")}'
                break
        frames = re.findall(r'File "[^"]*/([A-Za-z_][A-Za-z0-9_.-]*\.py)", line (\d+)', result.stderr)
        if frames:
            detail += f' child={frames[-1][0]}:{frames[-1][1]}'
        print(f'fixture-failure stage={stage} exit={result.returncode}{detail}', file=sys.stderr)
        raise RuntimeError('fixture operation failed')
    return result


def subprocess_result(stage, argv, **kwargs):
    result = checked(stage, argv, **kwargs)
    return json.loads(result.stdout.splitlines()[-1])


def operator(verb, directory, *args):
    return subprocess_result('operator-' + verb, [sys.executable, '-IB', '-m', 'time_stone_preview.remote_inspection',
                              verb, '--authority-dir', directory, *args])


def openssl(stage, *args):
    checked(stage, ['openssl', *args])


def ca(folder, name):
    folder.mkdir(mode=0o700)
    config = folder / 'issuer.cnf'
    config.write_text('[req]\ndistinguished_name=dn\n[dn]\n[ca_ext]\n'
                      'basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n')
    openssl('issuer', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-sha256', '-days', '1',
            '-subj', f'/CN={name}', '-config', config, '-extensions', 'ca_ext',
            '-keyout', folder / 'key.pem', '-out', folder / 'ca.pem')
    return folder


def leaf(directory, name, issuer, *, server=False):
    folder = directory / name
    folder.mkdir(mode=0o700)
    shutil.copyfile(issuer / 'ca.pem', folder / 'ca.pem')
    key, csr = folder / 'key.pem', folder / 'certificate.csr'
    extensions = folder / 'leaf.cnf'
    usage = 'serverAuth\nsubjectAltName=DNS:localhost\n' if server else 'clientAuth\n'
    extensions.write_text('basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n'
                          'extendedKeyUsage=' + usage)
    openssl('csr', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-subj', f'/CN={name}',
            '-keyout', key, '-out', csr)
    openssl('leaf', 'x509', '-req', '-in', csr, '-CA', issuer / 'ca.pem', '-CAkey', issuer / 'key.pem',
            '-set_serial', '0x' + secrets.token_hex(16), '-days', '1', '-sha256',
            '-extfile', extensions, '-out', folder / 'cert.pem')
    key.chmod(0o600)
    return folder


def tls_options(folder):
    return ['--ca', folder / 'ca.pem', '--cert', folder / 'cert.pem', '--key', folder / 'key.pem']


@contextmanager
def broker(authority, credentials):
    entry = ('import faulthandler, signal; '
             'faulthandler.register(signal.SIGUSR1); '
             'from time_stone_preview.remote_inspection import main; main()')
    argv = [sys.executable, '-IBu', '-c', entry, 'serve', '--authority-dir', authority,
            '--dry-run', *tls_options(credentials)]
    with TemporaryFile() as startup, TemporaryFile() as errors, subprocess.Popen(
        argv, stdin=subprocess.DEVNULL, stdout=startup, stderr=errors,
        cwd=authority.parent, start_new_session=True,
    ) as process:
        try:
            deadline = monotonic() + 25
            ready = None
            while monotonic() < deadline and process.poll() is None:
                line = os.pread(startup.fileno(), 1024, 0)
                if b'\n' in line:
                    ready = json.loads(line.splitlines()[0])
                    break
                sleep(.05)
            if ready is None:
                if process.poll() is None:
                    process.send_signal(signal.SIGUSR1)
                    sleep(.3)
                trace = os.pread(errors.fileno(), 8192, 0).decode(errors='replace')
                frames = re.findall(r'File "[^"]*/([A-Za-z_][A-Za-z0-9_.-]*\.py)", line (\d+)', trace)
                for file, line in frames[:8]:
                    print(f'broker-frame {file}:{line}', file=sys.stderr)
                raise RuntimeError('broker readiness failed')
            assert ready['dry_run'] is True
            yield f'https://localhost:{ready["port"]}'
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=10)


def denied(path):
    try:
        with path.open('rb'):
            return False
    except PermissionError:
        return True


def client_probe(client, folder, source, endpoint, grants, label):
    credentials = folder / label
    grant, other = grants
    sys.path.insert(0, str(source / 'src' if client == 'freefall' else source))
    if client == 'freefall':
        profile = folder / 'profile.toml'
        profile.write_text('decider = "structured:openai-compatible:time-stone-inspection"\ndry_run = true\n')
        _validate_profile(profile)

        async def check(grant_id):
            remote = RemoteInspectionClient(endpoint, credentials / 'ca.pem',
                                            credentials / 'cert.pem', credentials / 'key.pem', client)
            token = secrets.token_urlsafe(32)
            async with _inspection_session(LocalSessionGate(remote, token), grant_id, token) as decide:
                result = await decide()
                assert result['dry_run'] and not result['executed']
                return result['ready'] and result['advice'] == 'inspect'

        return {'eligible': asyncio.run(check(grant)), 'other_refused': not asyncio.run(check(other))}

    from tools.mcp import manager
    from tools.registry import registry

    profile = Path(os.environ['HERMES_HOME']) / 'config.yaml'
    profile.write_text(json.dumps({'mcp_servers': {'stone': {
        'command': sys.executable,
        'args': ['-IB', '-m', 'time_stone_preview.remote_inspection', 'hermes',
                 '--endpoint', endpoint, *map(str, tls_options(credentials))],
        'trust': 'untrusted', 'lazy': False, 'tools': {'include': ['verify', 'plan_resume']},
    }}}))

    def eligible(grant_id):
        states = []
        for op in ('verify', 'plan_resume'):
            result = registry.dispatch('mcp__stone__' + op, {'grant_id': grant_id})
            result = json.loads(result) if isinstance(result, str) else result
            if isinstance(result.get('result'), str):
                result = json.loads(result['result'])
            assert result['dry_run'] and not result['executed']
            states.append(result['status'])
        assert states in (['verified', 'would_inspect'], ['refused', 'refused'])
        return states[0] == 'verified'

    try:
        assert set(manager.discover_mcp_tools(allowed_mcp_names=['stone'])) == {
            'mcp__stone__verify', 'mcp__stone__plan_resume',
        }
        with patch('approval.prompt.request_elicitation_consent', return_value='accept'):
            return {'eligible': eligible(grant), 'other_refused': not eligible(other)}
    finally:
        manager.shutdown_all_managers()


def worker(args):
    role, folder, source, endpoint, grant, other_grant, label, other_key, db = args
    folder, source = Path(folder), Path(source)
    os.umask(0o077)
    home = folder / 'home'
    home.mkdir(mode=0o700, exist_ok=True)
    os.environ.update(HOME=str(home), HERMES_HOME=str(home), XDG_CONFIG_HOME=str(home))
    report = client_probe(role, folder, source, endpoint, (grant, other_grant), label)
    report.update(uid=os.geteuid(), cross_uid_denied=denied(Path(other_key)),
                  authority_fs_denied=denied(Path(db)))
    print(json.dumps(report, sort_keys=True))


def transport_negatives(endpoint, client_cert, foreign, control_grant, foreign_grant):
    def client(url, folder, trust, grant):
        return RemoteInspectionClient(url, trust / 'ca.pem', folder / 'cert.pem',
                                      folder / 'key.pem', 'freefall').verify(grant)['status']

    unmatched = endpoint.replace('localhost', '127.0.0.1')
    assert client(endpoint, client_cert, client_cert, control_grant) == 'verified'
    assert client(unmatched, client_cert, client_cert, control_grant) == 'refused'
    assert client(endpoint, foreign, client_cert, foreign_grant) == 'refused'
    import http.client
    from urllib.parse import urlsplit
    url = urlsplit(endpoint)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile=str(client_cert / 'ca.pem'))
    with closing(http.client.HTTPSConnection(url.hostname, url.port, context=context, timeout=5)) as con:
        try:
            con.request('POST', '/v1/inspection', '{}', {'Content-Type': 'application/json'})
            con.getresponse()
        except (OSError, http.client.HTTPException):
            pass
        else:
            raise AssertionError('TLS client without certificate reached the inspection handler')


def qualify(args, scratch, owned):
    roles = ('freefall', 'hermes')
    principal = {role: getattr(args, role + '_user') for role in roles}
    isolated = not args.same_uid
    uids = {role: pwd.getpwnam(name).pw_uid if isolated else os.geteuid()
            for role, name in principal.items()}
    if isolated:
        assert len({os.geteuid(), *uids.values()}) == 3 and min(uids.values()) > 0
    private = scratch / 'broker'
    private.mkdir(mode=0o700)
    issuer = ca(private / 'issuer', 'ephemeral qualification issuer')
    other_issuer = ca(private / 'other-issuer', 'unrelated qualification issuer')
    server = leaf(private, 'server', issuer, server=True)
    untrusted = leaf(private, 'untrusted', other_issuer)
    control = leaf(private, 'control', issuer)
    authority = private / 'authority'
    operator('init', authority)
    grants = {role: seed_demo(authority, role)['grant_id'] for role in roles}
    control_grant = seed_demo(authority, 'freefall')['grant_id']
    foreign_grant = seed_demo(authority, 'freefall')['grant_id']
    for grant, credential in ((control_grant, control), (foreign_grant, untrusted)):
        operator('enroll', authority, '--grant-id', grant, '--host-id', 'tls-negative-control',
                 '--cert', credential / 'cert.pem')
    staged = {}
    for role in roles:
        folder = scratch / role
        folder.mkdir(mode=0o700)
        for label in ('original', 'replacement'):
            issued = leaf(folder, label, issuer)
            copy = private / (role + '-' + label + '.pem')
            shutil.copyfile(issued / 'cert.pem', copy)
            staged[role, label] = copy
        if isolated:
            checked('stage-' + role, ['sudo', '-n', 'chown', '-R', principal[role], folder])
            owned.append((principal[role], folder))

    clients = {}

    def check(role, url, label, allowed):
        other = roles[1 - roles.index(role)]
        source = getattr(args, role + '_source')
        cmd = [sys.executable, '-IB', str(Path(__file__).resolve()), '--worker',
               role, scratch / role, source, url, grants[role], grants[other], label,
               scratch / other / 'original/key.pem', authority / 'grants.sqlite3']
        if isolated:
            cmd = ['sudo', '-n', '-u', principal[role], '/usr/bin/env', '-i',
                   'PATH=/usr/bin:/bin', *cmd]
        result = subprocess_result('worker-' + role, cmd, cwd=scratch)
        assert result['eligible'] == allowed and result['other_refused']
        assert result['uid'] == uids[role]
        if isolated:
            assert result['cross_uid_denied'] and result['authority_fs_denied']
        clients[role] = {key: result[key] for key in ('uid', 'cross_uid_denied', 'authority_fs_denied')}

    # Keeping content digests on the original grant directories as a read-only invariant.
    import hashlib
    snapshots = {p: hashlib.sha256(p.read_bytes()).hexdigest()
                 for p in (authority / 'grants').rglob('*') if p.is_file()}
    assert InspectionService(authority, 'freefall').verify(grants['freefall'])['status'] == 'refused'
    legacy = private / 'legacy'
    seed_demo(legacy, 'freefall')
    from time_stone_preview.remote_inspection import make_remote_server
    try:
        make_remote_server(legacy, server / 'ca.pem', server / 'cert.pem', server / 'key.pem')
    except ValueError:
        pass
    else:
        raise AssertionError('legacy authority admitted by remote broker')
    with broker(authority, server) as url:
        transport_negatives(url, control, untrusted, control_grant, foreign_grant)
        for role in roles:
            check(role, url, 'original', False)
            operator('enroll', authority, '--grant-id', grants[role], '--host-id',
                     'fixture-' + role, '--cert', staged[role, 'original'])
            check(role, url, 'original', True)
            operator('rotate', authority, '--grant-id', grants[role], '--cert', staged[role, 'replacement'])
            check(role, url, 'original', False)
            check(role, url, 'replacement', True)
            operator('revoke', authority, '--grant-id', grants[role])
            check(role, url, 'replacement', False)
    with broker(authority, server) as url:
        for role in roles:
            check(role, url, 'original', False)
            check(role, url, 'replacement', False)
            clients[role].update(enrollment='passed', rotation='passed', revocation='refused', restart='refused')
    assert all(hashlib.sha256(path.read_bytes()).hexdigest() == digest for path, digest in snapshots.items())
    with closing(sqlite3.connect((authority / 'grants.sqlite3').as_uri() + '?mode=ro', uri=True)) as con:
        assert con.execute('SELECT state, attempt_id, receipt FROM grants').fetchall() == [
            ('issued', None, None)
        ] * 4
    print(json.dumps({'dry_run': True, 'version': importlib.metadata.version('time-stone-controller-preview'),
                      'broker_uid': os.geteuid(), 'client_uids': uids, 'clients': clients,
                      'claims': 0, 'receipts': 0, 'foreign_ca_refused': True, 'hostname_mismatch_refused': True,
                      'unauthenticated_refused': True, 'legacy_authority_refused': True, 'broker_restart': True},
                     sort_keys=True))


def main():
    if sys.argv[1:2] == ['--worker']:
        worker(sys.argv[2:])
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--freefall-source', required=True, type=Path)
    parser.add_argument('--hermes-source', required=True, type=Path)
    parser.add_argument('--scratch', required=True, type=Path)
    parser.add_argument('--freefall-user')
    parser.add_argument('--hermes-user')
    parser.add_argument('--same-uid', action='store_true', help='local functional testing only')
    args = parser.parse_args()
    if not args.same_uid and not (args.freefall_user and args.hermes_user):
        parser.error('supply two existing OS users for the isolation check')
    args.freefall_source, args.hermes_source = args.freefall_source.resolve(), args.hermes_source.resolve()
    scratch = args.scratch.resolve()
    os.umask(0o077)
    scratch.mkdir(mode=0o700)
    owned = []
    try:
        if not args.same_uid:
            scratch.chmod(0o755)
        qualify(args, scratch, owned)
    finally:
        for name, path in owned:
            subprocess.run(['sudo', '-n', 'chown', '-R', str(os.geteuid()), path], check=True)
        shutil.rmtree(scratch)


if __name__ == '__main__':
    main()
