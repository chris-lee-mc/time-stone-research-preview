"""Exercise the installed enrollment candidate through one pinned client."""

import argparse
import asyncio
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from unittest.mock import patch


def operator(env, *args):
    result = subprocess.check_output([env / 'bin/time-stone-enrollment', *args], text=True)
    return json.loads(result)


def seed(env, authority, receiver):
    result = subprocess.check_output([
        env / 'bin/time-stone-inspection', '--authority-dir', authority,
        'seed-demo', '--receiver', receiver,
    ], text=True)
    return json.loads(result)['grant_id']


def inventory(root):
    return {str(path.relative_to(root)): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(root.rglob('*')) if path.is_file()}


def fixture(env, root, client):
    authority = root / 'authority'
    operator(env, 'init', '--authority-dir', authority)
    grant = seed(env, authority, client)
    foreign = seed(env, authority, 'freefall' if client == 'hermes' else 'hermes')
    credentials = tuple(root / name for name in ('original', 'replacement', 'foreign'))
    authorize(env, 'provision', authority, foreign, credentials[2])
    return authority, grant, foreign, credentials


def authorize(env, command, authority, grant, path=None):
    args = [command, '--authority-dir', authority, '--grant-id', grant]
    if path:
        args.extend(['--credential-file', path])
    if command == 'provision':
        args.extend(['--host-id', 'disposable-enrolled-client'])
    result = operator(env, *args)
    if command in ('provision', 'replace'):
        assert result['credential_active'] is True
        assert path.stat().st_mode & 0o777 == 0o600
        assert path.read_text().strip() not in os.environ.values()
    return result


def with_unmodified_authority(authority, call):
    before = inventory(authority)
    call()
    assert inventory(authority) == before, 'client modified the authority'


def freefall(env, root, authority, grant, foreign, credentials):
    from time_stone_preview.decision_server import MODEL
    from time_stone_preview.freefall_inspection import InspectionError, protected_inspection

    config_path = root / 'operator-freefall.toml'
    config_path.write_text(f'decider = "structured:openai-compatible:{MODEL}"\ndry_run = true\n')
    config_path.chmod(0o600)
    original, replacement, foreign_credential = credentials

    async def check(decide, eligible):
        before = inventory(authority)
        result = await decide()
        assert result == {'ready': eligible, 'advice': 'inspect' if eligible else 'decline',
                          'dry_run': True, 'executed': False}, result
        assert inventory(authority) == before, 'client modified the authority'

    async def exercise():
        override = {'FREEFALL_OPENAI_COMPATIBLE_BASE_URL': 'http://127.0.0.1:1/v1'}
        with patch.dict(os.environ, override):
            try:
                async with protected_inspection(authority, grant, config_path, root / 'absent'):
                    raise AssertionError('endpoint override accepted')
            except InspectionError as exc:
                assert 'endpoint override' in str(exc)
        async with protected_inspection(authority, grant, config_path, foreign_credential) as call:
            await check(call, False)
        authorize(env, 'provision', authority, grant, original)
        async with protected_inspection(authority, grant, config_path, original) as old:
            await check(old, True)
            authorize(env, 'replace', authority, grant, replacement)
            await check(old, False)
        async with protected_inspection(authority, grant, config_path, replacement) as new:
            await check(new, True)
            authorize(env, 'revoke', authority, grant)
            await check(new, False)
        async with protected_inspection(authority, grant, config_path, replacement) as reopened:
            await check(reopened, False)

    asyncio.run(exercise())


def hermes(env, root, authority, grant, foreign, credentials):
    from tools.mcp import manager
    from tools.registry import registry

    original, replacement, foreign_credential = credentials
    profile = Path(os.environ['HERMES_HOME']) / 'config.yaml'
    names = {'mcp__time_stone__verify', 'mcp__time_stone__plan_resume'}

    def discover(path):
        config = {'mcp_servers': {'time_stone': {
            'command': str(env / 'bin/time-stone-verify-mcp'),
            'args': ['--authority-dir', str(authority), '--credential-file', str(path)],
            'trust': 'untrusted', 'lazy': False, 'tools': {'include': ['verify', 'plan_resume']},
        }}}
        profile.write_text(json.dumps(config))
        assert set(manager.discover_mcp_tools(allowed_mcp_names=['time_stone'])) == names

    def check(eligible, check_grant=grant):
        def call():
            for tool in ('verify', 'plan_resume'):
                reply = registry.dispatch(f'mcp__time_stone__{tool}', {'grant_id': check_grant})
                decoded = json.loads(reply) if isinstance(reply, str) else reply
                if isinstance(decoded.get('result'), str):
                    decoded = json.loads(decoded['result'])
                expected = ('verified' if tool == 'verify' else 'would_inspect') if eligible else 'refused'
                assert decoded['status'] == expected, decoded
                if tool == 'plan_resume':
                    assert decoded['dry_run'] is True and decoded['executed'] is False

        with_unmodified_authority(authority, call)

    try:
        with patch('approval.prompt.request_elicitation_consent', return_value='accept'):
            discover(foreign_credential)
            check(False)
            manager.shutdown_all_managers()
            authorize(env, 'provision', authority, grant, original)
            discover(original)
            check(True)
            check(False, foreign)
            authorize(env, 'replace', authority, grant, replacement)
            check(False)
            manager.shutdown_all_managers()
            discover(replacement)
            check(True)
            authorize(env, 'revoke', authority, grant)
            check(False)
            manager.shutdown_all_managers()
            discover(replacement)
            check(False)
    finally:
        manager.shutdown_all_managers()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('client', choices=['freefall', 'hermes'])
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--plugin-env', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    source, env, root = (path.resolve() for path in (args.source, args.plugin_env, args.output))
    root.mkdir(mode=0o700)
    profile = root / 'profile'
    profile.mkdir(mode=0o700)
    os.environ.update(HOME=str(profile), HERMES_HOME=str(profile), XDG_CONFIG_HOME=str(profile))
    os.environ.pop('FREEFALL_OPENAI_COMPATIBLE_BASE_URL', None)
    os.environ.pop('FREEFALL_DECIDER', None)
    sys.path.insert(0, str(source / 'src' if args.client == 'freefall' else source))
    if args.client == 'freefall':
        sys.path.insert(1, str(env / 'lib' / f'python{sys.version_info.major}.{sys.version_info.minor}' / 'site-packages'))
        import time_stone_preview
        assert Path(time_stone_preview.__file__).resolve().is_relative_to(env)
    authority, grant, foreign, credentials = fixture(env, root, args.client)
    probe = freefall if args.client == 'freefall' else hermes
    probe(env, root, authority, grant, foreign, credentials)
    with sqlite3.connect((authority / 'grants.sqlite3').as_uri() + '?mode=ro', uri=True) as con:
        assert con.execute('SELECT state, attempt_id, receipt FROM grants').fetchall() == [
            ('issued', None, None), ('issued', None, None),
        ]
    results = {'client': args.client, 'enrollment': 'passed', 'cross_receiver': 'refused',
               'rotated_credential': 'refused', 'replacement': 'accepted_until_revoked',
               'revoked_credential': 'refused', 'authority_unchanged_during_client_calls': True,
               'claims': 0, 'receipts': 0, 'protected_provisioning': True,
               'credentials_in_process_environment': False, 'revocation_after_reconnect': 'refused',
               'version': subprocess.check_output([env / 'bin/python', '-I', '-c',
                                                    'import importlib.metadata as m; '
                                                    'print(m.version("time-stone-controller-preview"))'],
                                                   text=True).strip()}
    if args.client == 'hermes':
        results['mcp_sdk'] = importlib.metadata.version('mcp')
    print(json.dumps(results, sort_keys=True))


if __name__ == '__main__':
    main()
