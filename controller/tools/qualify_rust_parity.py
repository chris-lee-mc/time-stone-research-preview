"""Compare installed rc5 Python commands with standalone Rust commands on shared fixtures."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import re
import selectors
import sqlite3
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import monotonic, perf_counter_ns


def run_bytes(command, *args, code=0):
    result = subprocess.run([command, *args], capture_output=True, timeout=30)
    if result.returncode != code:
        raise RuntimeError(f'{command.name} returned {result.returncode}; expected {code}')
    return result.stdout


def run_json(command, *args, code=0):
    return json.loads(run_bytes(command, *args, code=code))


def command(directory, suffix):
    return directory / f'time-stone-{suffix}'


def seed(directory, authority, receiver, *, media=False):
    return run_json(command(directory, 'inspection'), '--authority-dir', authority,
                    'seed-media-demo' if media else 'seed-demo', '--receiver', receiver)['grant_id']


def manage(directory, verb, authority, *args):
    return run_json(command(directory, 'enrollment'), verb, '--authority-dir', authority, *args)


def inventory(authority):
    hashes = {}
    for path in sorted(authority.rglob('*')):
        if path.is_file():
            with path.open('rb') as stream:
                hashes[path.relative_to(authority)] = hashlib.file_digest(stream, 'sha256').hexdigest()
    return hashes


def assert_equal(actual, expected, context):
    if actual != expected:
        raise AssertionError(f'{context}: {actual!r} != {expected!r}')


def validate_ledger(authority):
    uri = (authority / 'grants.sqlite3').as_uri() + '?mode=ro'
    with sqlite3.connect(uri, uri=True) as connection:
        rows = connection.execute('SELECT state, attempt_id, receipt FROM grants').fetchall()
    assert_equal(rows, [('issued', None, None)], 'read-only ledger')


def demo_parity(versions):
    reports = {}
    for adapter in ('freefall', 'hermes'):
        runs = [run_bytes(command(path, 'preview'), '--adapter', adapter, '--scenario', 'all')
                for path in versions.values()]
        assert_equal(runs[0], runs[1], f'{adapter} AX demo stdout bytes')
        rows = json.loads(runs[0])
        assert_equal(len(rows), 6, f'{adapter} scenario count')
        cases = {}
        for row in rows:
            scenario = row['scenario']
            single = [run_bytes(command(path, 'preview'), '--adapter', adapter, '--scenario', scenario)
                      for path in versions.values()]
            assert_equal(single[0], single[1], f'{adapter} {scenario} stdout bytes')
            assert_equal(json.loads(single[0]), [row], f'{adapter} {scenario} single and batch behavior')
            cases[scenario] = {'status': row['status'], 'stdout_sha256': hashlib.sha256(single[0]).hexdigest(),
                               'stdout_bytes': len(single[0])}
        reports[adapter] = {'scenarios': cases, 'batch_stdout_sha256': hashlib.sha256(runs[0]).hexdigest(),
                            'batch_stdout_bytes': len(runs[0])}
    defaults = [run_bytes(command(path, 'preview')) for path in versions.values()]
    assert_equal(defaults[0], defaults[1], 'default AX demo stdout bytes')
    assert_equal(hashlib.sha256(defaults[0]).hexdigest(), reports['freefall']['batch_stdout_sha256'],
                 'default adapter and scenarios')
    return reports


def cli_and_fixture_parity(versions, root, *, media):
    reports = []
    for maker, directory in versions.items():
        authority = root / f'legacy-{maker}-{media}'
        grant = seed(directory, authority, 'hermes', media=media)
        before = inventory(authority)
        for verb, receiver, grant_id, status in (
            ('verify', 'hermes', grant, 'verified'),
            ('plan-resume', 'hermes', grant, 'would_inspect'),
            ('verify', 'freefall', grant, 'refused'),
            ('verify', 'hermes', '0' * 32, 'refused'),
            ('plan-resume', 'hermes', 'not-an-id', 'refused'),
        ):
            args = ('--authority-dir', authority, verb, '--receiver', receiver, '--grant-id', grant_id)
            replies = [run_json(command(path, 'inspection'), *args, code=int(status == 'refused'))
                       for path in versions.values()]
            assert_equal(replies[0], replies[1], f'{maker} {verb} {receiver} media={media}')
            assert_equal(replies[0]['status'], status, f'{maker} {verb} status')
            reports.append((maker, verb, receiver, status))
        assert_equal(inventory(authority), before, 'legacy reads changed authority bytes')
        validate_ledger(authority)
    return reports


class McpSession:
    def __init__(self, process):
        self.process = process
        self.request_id = 0
        self.diagnostics = b''
        self.pending = bytearray()
        os.set_blocking(process.stdin.fileno(), False)
        os.set_blocking(process.stdout.fileno(), False)

    def send(self, line):
        pending = memoryview(line + b'\n')
        deadline = monotonic() + 30
        with selectors.DefaultSelector() as selector:
            selector.register(self.process.stdin, selectors.EVENT_WRITE)
            while pending:
                if not selector.select(max(0, deadline - monotonic())):
                    raise TimeoutError('MCP did not accept the complete request')
                pending = pending[os.write(self.process.stdin.fileno(), pending):]

    def receive(self):
        deadline = monotonic() + 30
        with selectors.DefaultSelector() as selector:
            selector.register(self.process.stdout, selectors.EVENT_READ)
            while (end := self.pending.find(b'\n')) < 0:
                if not selector.select(max(0, deadline - monotonic())):
                    raise TimeoutError('MCP did not answer with a complete line')
                block = os.read(self.process.stdout.fileno(), 8192)
                if not block or len(self.pending) + len(block) > 1024 * 1024:
                    raise RuntimeError('MCP response is truncated or oversized')
                self.pending.extend(block)
        reply = json.loads(self.pending[:end])
        del self.pending[:end + 1]
        return reply

    def request(self, method, params=None):
        self.request_id += 1
        message = {'jsonrpc': '2.0', 'id': self.request_id, 'method': method,
                   'params': {} if params is None else params}
        self.send(json.dumps(message).encode())
        reply = self.receive()
        assert_equal(reply['id'], self.request_id, method)
        return reply

    def call(self, name, grant):
        reply = self.request('tools/call', {'name': name, 'arguments': {'grant_id': grant}})['result']
        assert_equal(reply['isError'], False, f'MCP {name} protocol error')
        return json.loads(reply['content'][0]['text'])


@contextmanager
def mcp(directory, authority, credential, *, timer=None):
    args = [command(directory, 'verify-mcp'), '--authority-dir', authority]
    if credential is not None:
        args.extend(['--credential-file', credential])
    if timer is not None:
        args = [*timer, *args]
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          bufsize=0) as process:
        session = McpSession(process)
        try:
            yield session
            process.stdin.close()
            if process.wait(timeout=15) != 0:
                raise RuntimeError(f'MCP exited with status {process.returncode}')
            session.diagnostics = process.stderr.read()
        finally:
            if process.poll() is None:
                process.kill()


def managed_parity(versions, root):
    reports = []
    with_auth_paths = tuple(versions.values())
    for index, operator in enumerate(with_auth_paths):
        other = with_auth_paths[1 - index]
        authority = root / f'managed-{index}'
        original, replacement = [root / f'{label}-{index}' for label in ('original', 'replacement')]
        manage(operator, 'init', authority)
        grant = seed(other, authority, 'hermes')
        grant_args = ('--grant-id', grant)
        provisioned = manage(operator, 'provision', authority, *grant_args, '--host-id', 'synthetic-host',
                             '--credential-file', original)
        assert_equal(provisioned['credential_active'], True, 'provision')
        assert_equal(original.stat().st_mode & 0o777, 0o600, 'original credential permissions')
        compare_mcp(versions, authority, original, grant, 'verified')

        rotated = manage(other, 'replace', authority, *grant_args, '--credential-file', replacement)
        assert_equal(rotated['credential_active'], True, 'replace')
        assert_equal(replacement.stat().st_mode & 0o777, 0o600, 'replacement credential permissions')
        compare_mcp(versions, authority, original, grant, 'refused')
        compare_mcp(versions, authority, replacement, grant, 'verified')

        manage(operator, 'revoke', authority, *grant_args)
        compare_mcp(versions, authority, replacement, grant, 'refused')
        validate_ledger(authority)
        reports.append({'initialized_by': tuple(versions)[index], 'peer_seeded': True,
                        'peer_rotated': True, 'revocation_after_reconnect': True})
    return reports


def compare_mcp(versions, authority, credential, grant, status):
    before = inventory(authority)
    results = []
    for directory in versions.values():
        with mcp(directory, authority, credential) as session:
            init = session.request('initialize', {'protocolVersion': '2025-06-18'})['result']
            tools = session.request('tools/list')['result']['tools']
            verify = session.call('verify', grant)
            plan = session.call('plan_resume', grant)
        assert_equal(verify['status'], status, 'Verify status')
        assert_equal(plan['status'], 'would_inspect' if status == 'verified' else status, 'Plan status')
        assert_equal((plan['dry_run'], plan['executed']), (True, False), 'Plan flags')
        results.append((init['protocolVersion'], tools, verify, plan))
    assert_equal(results[0], results[1], 'managed MCP responses')
    assert_equal(inventory(authority), before, 'MCP changed authority bytes')


def mcp_protocol_parity(versions, root):
    authority = root / 'mcp-protocol'
    grant = seed(versions['python'], authority, 'hermes')
    before = inventory(authority)
    cases = [
        ('tools/call', {'name': 'execute', 'arguments': {'grant_id': grant}}, -32602),
        ('tools/call', {'name': 'verify', 'arguments': {}}, -32602),
        ('tools/call', {'name': 'verify', 'arguments': {'grant_id': 3}}, -32602),
        ('tools/call', {'name': 'verify', 'arguments': {'grant_id': grant, 'receiver': 'freefall'}}, -32602),
        ('tools/call', {'name': 'verify', 'arguments': []}, -32602),
        ('unknown', {}, -32601),
        ('initialize', {'protocolVersion': 42}, -32602),
        ('ping', [], -32602),
    ]
    envelopes = [
        (b'invalid JSON', -32700),
        (b'null', -32600),
        (b'123', -32600),
        (b'[]', -32600),
        (b'{"jsonrpc":"1.0","id":1,"method":"ping"}', -32600),
        (b'{"id":1,"method":"ping"}', -32600),
        (b'{"jsonrpc":"2.0","id":1}', -32600),
        (b'{"jsonrpc":"2.0","id":1,"method":3}', -32600),
    ]
    outcomes = []
    for directory in versions.values():
        with mcp(directory, authority, None) as session:
            replies = []
            for line, code in envelopes:
                session.send(line)
                reply = session.receive()
                assert_equal(reply['error']['code'], code, 'MCP envelope refusal')
                replies.append(reply)
            for method, params, code in cases:
                reply = session.request(method, params)
                assert_equal(reply['error']['code'], code, f'MCP malformed {method}')
                replies.append(reply)
            session.send(json.dumps({'jsonrpc': '2.0', 'method': 'tools/call',
                                     'params': {'name': 'verify', 'arguments': {'grant_id': grant}}}).encode())
            assert_equal(session.request('ping')['result'], {}, 'notifications produce no reply')
            assert_equal(session.call('verify', grant)['status'], 'verified', 'MCP remains ready')
            outcomes.append(replies)
    assert_equal(outcomes[0], outcomes[1], 'MCP refusal payload parity')
    with mcp(versions['rust'], authority, None) as native:
        over_budget = {'id': 1, 'jsonrpc': '2.0', 'method': 'ping', 'extra': ' ' * (64 * 1024)}
        native.send(json.dumps(over_budget).encode())
        refusal = native.receive()
        assert_equal((refusal['id'], refusal['error']['code']), (None, -32700), 'Rust MCP line limit')
        assert_equal(native.request('ping')['result'], {}, 'Rust recovers after long frame')
    assert_equal(inventory(authority), before, 'protocol checks changed authority')
    return {'matched_errors': len(cases) + len(envelopes), 'no_notification_reply': True,
            'bounded_native_frame': True}


def measure(versions, root, samples):
    authority = root / 'benchmark'
    grant = seed(versions['python'], authority, 'hermes')
    before = inventory(authority)
    cold = {name: [] for name in versions}
    warm = {name: [] for name in versions}
    rss = {name: [] for name in versions}
    if sys.platform == 'darwin':
        timer, pattern, multiplier = ['/usr/bin/time', '-l'], rb'(\d+)\s+maximum resident set size', 1
    else:
        timer, pattern, multiplier = ['/usr/bin/time', '-f', 'rss_kib=%M'], rb'rss_kib=(\d+)', 1024
    for index in range(samples):
        order = tuple(versions) if index % 2 == 0 else tuple(reversed(versions))
        for name in order:
            directory = versions[name]
            start = perf_counter_ns()
            result = run_json(command(directory, 'inspection'), '--authority-dir', authority,
                              'verify', '--receiver', 'hermes', '--grant-id', grant)
            cold[name].append((perf_counter_ns() - start) / 1e6)
            assert_equal(result['status'], 'verified', 'cold benchmark')
        # Use retained processes, alternate which runtime goes first, and exclude warm-up.
        if index < min(samples, 10):
            for name in order:
                with mcp(versions[name], authority, None, timer=timer) as session:
                    session.call('verify', grant)
                    for _ in range(30):
                        start = perf_counter_ns()
                        result = session.call('verify', grant)
                        warm[name].append((perf_counter_ns() - start) / 1e6)
                        assert_equal(result['status'], 'verified', 'warm benchmark')
                match = re.search(pattern, session.diagnostics)
                if match is None:
                    raise RuntimeError(f'{name} maximum RSS was unavailable from /usr/bin/time')
                rss[name].append(int(match.group(1)) * multiplier)
    assert_equal(inventory(authority), before, 'benchmark changed authority bytes')
    return {'cold_cli_ms': cold, 'warm_mcp_ms': warm, 'mcp_max_rss_bytes': rss,
            'latency_summary': {label: {name: {'p50': statistics.median(values),
                                              'p95': sorted(values)[math.ceil(.95 * len(values)) - 1]}
                                         for name, values in sample_set.items()}
                                for label, sample_set in [('cold_cli_ms', cold), ('warm_mcp_ms', warm)]}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--python-bin', type=Path, required=True)
    parser.add_argument('--rust-bin', type=Path, required=True)
    parser.add_argument('--cli-only', action='store_true')
    parser.add_argument('--demo', action='store_true')
    parser.add_argument('--media', action='store_true')
    parser.add_argument('--bench-samples', type=int, default=0)
    args = parser.parse_args()
    versions = {'python': args.python_bin.resolve(), 'rust': args.rust_bin.resolve()}
    if args.bench_samples < 0 or versions['python'] == versions['rust']:
        parser.error('provide distinct install directories and a nonnegative sample count')
    if args.cli_only and args.bench_samples:
        parser.error('the benchmark also requires MCP')
    suffixes = ['inspection']
    if not args.cli_only:
        suffixes.extend(['enrollment', 'verify-mcp'])
    if args.demo:
        suffixes.append('preview')
    for label, directory in versions.items():
        for suffix in suffixes:
            if not os.access(command(directory, suffix), os.X_OK):
                parser.error(f'{label} command {suffix} is unavailable')
    with TemporaryDirectory(prefix='time-stone-parity-') as folder:
        root = Path(folder).resolve()
        result = {'sqlite': cli_and_fixture_parity(versions, root, media=False)}
        if not args.cli_only:
            result['managed'] = managed_parity(versions, root)
            result['mcp_protocol'] = mcp_protocol_parity(versions, root)
        if args.demo:
            result['demo'] = demo_parity(versions)
        if args.media:
            result['media'] = cli_and_fixture_parity(versions, root, media=True)
        if args.bench_samples:
            result['benchmark'] = measure(versions, root, args.bench_samples)
        print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
