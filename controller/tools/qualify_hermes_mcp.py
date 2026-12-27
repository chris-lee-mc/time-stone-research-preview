"""Qualify the stdio bridge through an installed Hermes MCP manager and registry.

Run with the Hermes environment's Python and its pinned checkout on PYTHONPATH.
Grant IDs and an already-seeded authority are supplied by the operator. No model is used.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def snapshot(root: Path) -> dict:
    result = {}
    for path in sorted(root.rglob('*')):
        rel = str(path.relative_to(root))
        if path.is_symlink():
            result[rel] = ['symlink', os.readlink(path)]
        elif path.is_file():
            result[rel] = ['file', hashlib.sha256(path.read_bytes()).hexdigest()]
        elif path.is_dir():
            result[rel] = ['directory']
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--hermes-checkout', type=Path, required=True)
    parser.add_argument('--package-python', type=Path, required=True)
    parser.add_argument('--package-src', type=Path, help='optional source tree for preflight; omit for an installed package')
    parser.add_argument('--authority-dir', type=Path, required=True)
    parser.add_argument('--valid-grant', required=True)
    parser.add_argument('--wrong-receiver-grant', required=True)
    parser.add_argument('--invalid-grant', required=True)
    parser.add_argument('--refused-grant', action='append', default=[])
    parser.add_argument('--watch-file', type=Path, action='append', default=[])
    args = parser.parse_args()
    checkout = args.hermes_checkout.resolve()
    expected_revision = '323329c3e8756f5d751812bf943f6525f7154c66'
    revision = subprocess.check_output(['git', '-C', str(checkout), 'rev-parse', 'HEAD'], text=True).strip()
    if revision != expected_revision:
        raise RuntimeError(f'unexpected Hermes revision: {revision}')
    if not args.authority_dir.is_dir() or (args.package_src and not args.package_src.is_dir()):
        parser.error('authority-dir and any package-src must be existing directories')
    before = snapshot(args.authority_dir)
    watched = {str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in args.watch_file}
    with tempfile.TemporaryDirectory(prefix='time-stone-hermes-') as home:
        os.environ['HERMES_HOME'] = home
        os.environ['HOME'] = home
        os.environ['NO_PROXY'] = '*'
        os.environ['no_proxy'] = '*'
        sys.path.insert(0, str(checkout))
        from tools.mcp.manager import register_mcp_servers, shutdown_all_managers
        from tools.registry import registry
        import tools.mcp.manager as manager
        if not Path(manager.__file__).resolve().is_relative_to(checkout):
            raise RuntimeError('Hermes manager was not imported from the pinned checkout')
        server_args = ['-B'] + ([] if args.package_src else ['-I']) + [
            '-m', 'time_stone_preview.mcp_server', '--authority-dir', str(args.authority_dir.resolve())]
        server_env = {'PYTHONPATH': str(args.package_src.resolve())} if args.package_src else {}
        server_env.update({key: os.environ[key] for key in ('TIME_STONE_FFMPEG', 'TIME_STONE_FFPROBE') if key in os.environ})
        config = {'command': str(args.package_python.absolute()),
                  'args': server_args,
                  'env': server_env,
                  'trust': 'full', 'lazy': False}
        try:
            names = register_mcp_servers({'stone': config})
            expected = {'mcp__stone__verify', 'mcp__stone__plan_resume'}
            if set(names) != expected:
                raise AssertionError(f'unexpected discovered tools: {names!r}')
            def call(name: str, grant: str) -> dict:
                raw = registry.dispatch(f'mcp__stone__{name}', {'grant_id': grant})
                result = json.loads(raw) if isinstance(raw, str) else raw
                if isinstance(result, dict) and isinstance(result.get('result'), str):
                    result = json.loads(result['result'])
                if not isinstance(result, dict):
                    raise AssertionError(f'unexpected dispatch result: {result!r}')
                return result
            verified = call('verify', args.valid_grant)
            planned = call('plan_resume', args.valid_grant)
            assert verified.get('status') == 'verified', verified
            assert planned.get('status') == 'would_inspect' and planned.get('dry_run') is True and planned.get('executed') is False, planned
            for grant in (args.wrong_receiver_grant, args.invalid_grant, *args.refused_grant):
                for method in ('verify', 'plan_resume'):
                    result = call(method, grant)
                    assert result.get('status') == 'refused', result
            malformed = registry.dispatch('mcp__stone__verify', {})
            assert 'error' in str(malformed).lower(), malformed
            unknown = registry.dispatch('mcp__stone__execute', {'grant_id': args.valid_grant})
            assert 'unknown tool' in str(unknown).lower(), unknown
        finally:
            shutdown_all_managers()
    assert snapshot(args.authority_dir) == before, 'authority changed during qualification'
    assert {str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in args.watch_file} == watched, 'watched source changed'
    print(json.dumps({'status': 'passed', 'hermes_revision': revision, 'mcp_sdk': importlib.metadata.version('mcp'),
                      'tools': sorted(names), 'verified': True, 'dry_run': True, 'wrong_receiver_refused': True,
                      'invalid_refused': True, 'malformed_refused': True, 'unknown_refused': True,
                      'authority_unchanged': True, 'watched_files_unchanged': len(watched),
                      'additional_grants_refused': len(args.refused_grant)}))


if __name__ == '__main__':
    main()
