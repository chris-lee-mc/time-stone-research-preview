"""Drive a standalone Rust controller through Freefall's and Hermes's real client loaders."""

import argparse
import asyncio
from contextlib import contextmanager
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import selectors
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
from qualify_rust_parity import assert_equal, command, inventory, manage, run_json, seed


MODEL = 'time-stone-inspection'
SPEC = f'structured:openai-compatible:{MODEL}'
READY = 'Is the inspection ready?'
ACTION = 'Which advisory resume action is appropriate?'


class LoopbackTransport:
    key_envs = {'openai-compatible': []}
    reasoning_effort = ''

    def __init__(self, url, credential):
        self._url = url
        self._credential = credential

    def base_url(self, vendor):
        assert_equal(vendor, 'openai-compatible', 'Freefall transport vendor')
        return self._url

    def api_key(self, vendor):
        assert_equal(vendor, 'openai-compatible', 'Freefall credential vendor')
        return self._credential

    def ollama_think(self, _model):
        return True


@contextmanager
def loopback_decider(bin_dir, authority, grant):
    args = [command(bin_dir, 'verify-decider'), '--authority-dir', authority, '--grant-id', grant, '--dry-run']
    with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as process:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout, selectors.EVENT_READ)
                if not selector.select(15):
                    raise TimeoutError('Rust decider did not report a loopback URL')
            status = json.loads(process.stdout.readline())
            endpoint = urlsplit(status['base_url'])
            if (endpoint.scheme, endpoint.hostname, endpoint.path) != ('http', '127.0.0.1', '/v1') or not endpoint.port:
                raise AssertionError('invalid Rust decider loopback URL')
            if endpoint.username or endpoint.password or endpoint.query or endpoint.fragment:
                raise AssertionError('unexpected Rust decider URL fields')
            assert_equal((status['dry_run'], status['executed'], status['model']), (True, False, MODEL),
                         'Rust decider startup mode')
            yield status['base_url']
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()


def check(origin, eligible, call, authority):
    before = inventory(authority)
    result = call()
    assert_equal(result, eligible, f'{origin} eligibility')
    assert_equal(inventory(authority), before, f'{origin} modified authority')


def provision(bin_dir, authority, grant, credential, *, replacement=False):
    args = ['--grant-id', grant, '--credential-file', credential]
    if not replacement:
        args.extend(['--host-id', 'disposable-client'])
    result = manage(bin_dir, 'replace' if replacement else 'provision', authority, *args)
    assert_equal(result['credential_active'], True, 'credential activation')
    assert_equal(credential.stat().st_mode & 0o777, 0o600, 'credential file permissions')


async def exercise_freefall(bin_dir, authority, home, grant, foreign_credential, original, replacement):
    from freefall.config import load_config
    from freefall.decide import Question, get_decider
    from freefall.providers._http import client
    from freefall.providers.base import ProviderError

    profile = home / 'time-stone.toml'
    profile.write_text(f'decider = "{SPEC}"\ndry_run = true\n', encoding='utf-8')
    profile.chmod(0o600)
    config = load_config(profile)
    assert_equal((config.decider, config.dry_run), (SPEC, True), 'Freefall profile mode')

    def check_wrapper(credential, eligible):
        before = inventory(authority)
        result = run_json(command(bin_dir, 'freefall-inspection'), '--authority-dir', authority,
                          '--grant-id', grant, '--profile', profile, '--credential-file', credential,
                          '--freefall-python', sys.executable, code=int(not eligible))
        assert_equal(result, {'ready': eligible, 'advice': 'inspect' if eligible else 'decline',
                              'dry_run': True, 'executed': False}, 'protected Freefall command')
        assert_equal(inventory(authority), before, 'protected Freefall command changed authority')

    async def decide(decider, eligible):
        before = inventory(authority)
        questions = [Question('inspection_ready', 'predicate', READY),
                     Question('resume_action', 'choice', ACTION, ['inspect', 'decline'])]
        rows = await asyncio.wait_for(decider.decide(questions), timeout=10)
        assert_equal((rows[0].probability, rows[1].choice),
                     (float(eligible), 'inspect' if eligible else 'decline'), 'Freefall advisory decisions')
        assert_equal(inventory(authority), before, 'Freefall changed authority')

    async def connection(url):
        http = client(url)
        if http.trust_env or http.follow_redirects:
            await http.aclose()
            raise AssertionError('Freefall client can redirect or use environment proxies')
        return http

    with loopback_decider(bin_dir, authority, grant) as url:
        http = await connection(url)
        try:
            def client_for(credential):
                return get_decider(config.decider, LoopbackTransport(url, credential.read_text().strip()))

            await decide(client_for(foreign_credential), False)
            provision(bin_dir, authority, grant, original)
            old = client_for(original)
            await decide(old, True)
            check_wrapper(original, True)
            before = inventory(authority)
            try:
                await asyncio.wait_for(old.decide([Question('unsupported', 'predicate', READY)]), timeout=10)
            except ProviderError as error:
                assert_equal(error.status, 400, 'unsupported advisory question')
            else:
                raise AssertionError('unsupported advisory question was accepted')
            assert_equal(inventory(authority), before, 'invalid question changed authority')
            provision(bin_dir, authority, grant, replacement, replacement=True)
            await decide(old, False)
            check_wrapper(original, False)
            new = client_for(replacement)
            await decide(new, True)
            manage(bin_dir, 'revoke', authority, '--grant-id', grant)
            await decide(new, False)
            check_wrapper(replacement, False)
        finally:
            await http.aclose()
    with loopback_decider(bin_dir, authority, grant) as url:
        http = await connection(url)
        try:
            await decide(get_decider(config.decider, LoopbackTransport(url, replacement.read_text().strip())), False)
        finally:
            await http.aclose()
    return {'profile': 'normal TOML', 'transport': 'structured decider',
            'protected_command': 'passed', 'unsupported_question_refused': True}


def exercise_hermes(bin_dir, authority, home, grant, foreign, foreign_credential, original, replacement):
    from tools.mcp import manager
    from tools.registry import registry

    expected = {'mcp__time_stone__verify', 'mcp__time_stone__plan_resume'}

    def connect(credential):
        options = {'command': str(command(bin_dir, 'verify-mcp')),
                   'args': ['--authority-dir', str(authority), '--credential-file', str(credential)],
                   'trust': 'untrusted', 'lazy': False, 'tools': {'include': ['verify', 'plan_resume']}}
        (home / 'config.yaml').write_text(json.dumps({'mcp_servers': {'time_stone': options}}), encoding='utf-8')
        assert_equal(set(manager.discover_mcp_tools(allowed_mcp_names=['time_stone'])), expected, 'Hermes tools')

    def decision(grant_id):
        result = []
        for tool in ('verify', 'plan_resume'):
            reply = registry.dispatch(f'mcp__time_stone__{tool}', {'grant_id': grant_id})
            decoded = json.loads(reply) if isinstance(reply, str) else reply
            if isinstance(decoded.get('result'), str):
                decoded = json.loads(decoded['result'])
            if tool == 'plan_resume':
                assert_equal((decoded['dry_run'], decoded['executed']), (True, False), 'Hermes plan flags')
            result.append(decoded['status'])
        return result

    def compare(eligible, grant_id=grant):
        status = ['verified', 'would_inspect'] if eligible else ['refused', 'refused']
        check('Hermes', status, lambda: decision(grant_id), authority)

    try:
        with patch('approval.prompt.request_elicitation_consent', return_value='accept'):
            connect(foreign_credential)
            compare(False)
            manager.shutdown_all_managers()
            provision(bin_dir, authority, grant, original)
            connect(original)
            compare(True)
            compare(False, foreign)
            provision(bin_dir, authority, grant, replacement, replacement=True)
            compare(False)
            manager.shutdown_all_managers()
            connect(replacement)
            compare(True)
            manage(bin_dir, 'revoke', authority, '--grant-id', grant)
            compare(False)
            manager.shutdown_all_managers()
            connect(replacement)
            compare(False)
    finally:
        manager.shutdown_all_managers()
    return {'profile': 'normal config.yaml', 'transport': 'MCP tool registry', 'consent': 'simulated accept',
            'mcp_sdk': importlib.metadata.version('mcp')}


def native_fingerprint(bin_dir, suffixes):
    fingerprints = {}
    for suffix in suffixes:
        path = command(bin_dir, suffix)
        with path.open('rb') as stream:
            if stream.read(4) not in (b'\xcf\xfa\xed\xfe', b'\x7fELF'):
                raise RuntimeError(f'{path.name} is not a native Mach-O or ELF binary')
            stream.seek(0)
            fingerprints[path.name] = hashlib.file_digest(stream, 'sha256').hexdigest()
    return fingerprints


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('client', choices=['freefall', 'hermes'])
    parser.add_argument('--rust-bin', type=Path, required=True)
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--expected-revision', required=True)
    parser.add_argument('--client-site', type=Path, action='append', default=[])
    args = parser.parse_args()
    suffix = 'verify-decider' if args.client == 'freefall' else 'verify-mcp'
    binaries = args.rust_bin.resolve(strict=True)
    suffixes = ('inspection', 'enrollment', suffix)
    if args.client == 'freefall':
        suffixes += ('freefall-inspection',)
    hashes = native_fingerprint(binaries, suffixes)
    checkout = args.source.resolve(strict=True)
    revision = subprocess.check_output(['git', '-C', checkout, 'rev-parse', 'HEAD'], text=True).strip()
    assert_equal(revision, args.expected_revision, 'client revision')
    assert_equal(subprocess.check_output(['git', '-C', checkout, 'status', '--porcelain'], text=True),
                 '', 'client checkout is clean')
    for path in args.client_site:
        sys.path.append(str(path.resolve(strict=True)))
    sys.path.insert(0, str(checkout / 'src' if args.client == 'freefall' else checkout))
    with TemporaryDirectory(prefix='time-stone-rust-clients-') as folder:
        root = Path(folder).resolve()
        home = root / 'profile'
        home.mkdir(mode=0o700)
        os.environ.update(HOME=str(home), HERMES_HOME=str(home), XDG_CONFIG_HOME=str(home))
        os.environ.pop('FREEFALL_OPENAI_COMPATIBLE_BASE_URL', None)
        os.environ.pop('FREEFALL_DECIDER', None)
        authority = root / 'authority'
        manage(binaries, 'init', authority)
        grant = seed(binaries, authority, args.client)
        foreign = seed(binaries, authority, 'freefall' if args.client == 'hermes' else 'hermes')
        original, replacement, foreign_credential = [root / name for name in ('original', 'replacement', 'foreign')]
        provision(binaries, authority, foreign, foreign_credential)
        if args.client == 'freefall':
            embedded_source = subprocess.check_output([
                sys.executable, '-I', '-B', '-c', 'import freefall; print(freefall.__file__)',
            ], text=True).strip()
            assert_equal(Path(embedded_source).resolve(), checkout / 'src/freefall/__init__.py',
                         'Freefall helper uses the pinned checkout')
            result = asyncio.run(exercise_freefall(binaries, authority, home, grant, foreign_credential,
                                                   original, replacement))
            client_module = 'freefall'
        else:
            result = exercise_hermes(binaries, authority, home, grant, foreign, foreign_credential, original, replacement)
            client_module = 'tools.mcp.manager'
        uri = (authority / 'grants.sqlite3').as_uri() + '?mode=ro'
        with sqlite3.connect(uri, uri=True) as connection:
            rows = connection.execute('SELECT state, attempt_id, receipt FROM grants').fetchall()
        assert_equal(rows, [('issued', None, None)] * 2, 'no client claims or receipts')
    if not Path(sys.modules[client_module].__file__).resolve().is_relative_to(checkout):
        raise RuntimeError('client module was not imported from its pinned checkout')
    assert_equal(native_fingerprint(binaries, suffixes), hashes, 'native binaries changed during test')
    if any(module == 'time_stone_preview' or module.startswith('time_stone_preview.') for module in sys.modules):
        raise RuntimeError('the Python Time Stone controller was imported')
    result.update(client=args.client, client_revision=revision, sha256=hashes, claims=0, receipts=0,
                  enrollment='passed', rotation='passed', revoked_after_restart=True, cross_receiver='refused')
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
