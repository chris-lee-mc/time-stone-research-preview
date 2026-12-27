#!/usr/bin/env python3
"""Qualify the installed adapter with an unmodified Freefall structured client.

Run with the pinned Freefall checkout on PYTHONPATH, a disposable seeded
inspection authority, and the host's test venv. Starts loopback servers only.
"""
import argparse
import asyncio
import hashlib
import json
from pathlib import Path
import sys
import subprocess
import threading

from freefall.config import Config
from freefall.decide import Question, get_decider
from freefall.providers._http import aclose_all
from freefall.providers.base import ProviderError
import time_stone_preview
from time_stone_preview.decision_server import ACTION_INSTRUCTIONS, MODEL, READY_INSTRUCTIONS, make_server
from time_stone_preview.inspection import InspectionService


def inventory(root):
    return {str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in root.rglob('*') if p.is_file()}


class ObservedService:
    def __init__(self, root):
        self.inner = InspectionService(root, 'freefall')
        self.calls = []

    def verify(self, grant):
        self.calls.append('verify')
        return self.inner.verify(grant)

    def plan_resume(self, grant):
        self.calls.append('plan_resume')
        return self.inner.plan_resume(grant)


async def exercise(root, grant, expected):
    service = ObservedService(root)
    server = make_server(service, grant)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        cfg = Config()
        base_url = f'http://127.0.0.1:{server.server_port}/v1'
        cfg.base_urls['openai-compatible'] = base_url
        cfg.key_envs['openai-compatible'] = []
        if cfg.base_url('openai-compatible') != base_url:
            raise RuntimeError('Freefall endpoint was overridden')
        decider = get_decider(f'structured:openai-compatible:{MODEL}', cfg)
        questions = [Question('inspection_ready', 'predicate', READY_INSTRUCTIONS),
                     Question('resume_action', 'choice', ACTION_INSTRUCTIONS, ['decline', 'inspect'])]
        rows = await decider.decide(questions)
        assert rows[0].probability == float(expected), rows
        assert rows[1].choice == ('inspect' if expected else 'decline'), rows
        assert service.calls == ['verify', 'plan_resume'], service.calls
        for malformed in ([Question('risk', 'predicate', READY_INSTRUCTIONS)],
                          [Question('resume_action', 'choice', ACTION_INSTRUCTIONS, ['inspect', 'execute'])]):
            try:
                await decider.decide(malformed)
            except ProviderError as exc:
                assert exc.status == 400, exc
            else:
                raise AssertionError('malformed question was accepted')
        try:
            await decider.decide(questions, state={'path': '/tmp/untrusted'})
        except ProviderError as exc:
            assert exc.status == 400, exc
        else:
            raise AssertionError('untrusted state was accepted')
        assert service.calls == ['verify', 'plan_resume'], service.calls
        return {'probability': rows[0].probability, 'choice': rows[1].choice,
                'malformed_refused': 3, 'core_calls': service.calls}
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def checkout_state(path):
    revision = subprocess.check_output(['git', '-C', str(path), 'rev-parse', 'HEAD'], text=True).strip()
    status = subprocess.check_output(['git', '-C', str(path), 'status', '--porcelain'], text=True)
    assert revision == '7b769ce6960dd8dc9fa2b28466ede02251e78d25' and not status, (revision, status)
    return revision


async def run_all(root, grant, hermes_grant, refused_grants):
    unknown = '0' * 32 if grant != '0' * 32 and hermes_grant != '0' * 32 else '1' * 32
    assert unknown != hermes_grant and grant != hermes_grant
    try:
        return (await exercise(root, grant, True), await exercise(root, unknown, False),
                await exercise(root, hermes_grant, False),
                [await exercise(root, case, False) for case in refused_grants])
    finally:
        await aclose_all()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--authority-dir', type=Path, required=True)
    parser.add_argument('--grant-id', required=True)
    parser.add_argument('--hermes-grant-id', required=True)
    parser.add_argument('--refused-grant', action='append', default=[])
    parser.add_argument('--freefall-checkout', type=Path, required=True)
    parser.add_argument('--package-site', type=Path, required=True)
    args = parser.parse_args()
    checkout = args.freefall_checkout.resolve(strict=True)
    site = args.package_site.resolve(strict=True)
    assert Path(sys.modules['freefall'].__file__).resolve() == checkout / 'src/freefall/__init__.py'
    assert Path(time_stone_preview.__file__).resolve() == site / 'time_stone_preview/__init__.py'
    revision = checkout_state(checkout)
    before = inventory(args.authority_dir)
    assert InspectionService(args.authority_dir, 'hermes').verify(args.hermes_grant_id).get('status') == 'verified', 'Hermes grant must be eligible'
    positive, withheld, wrong_receiver, refused = asyncio.run(
        run_all(args.authority_dir, args.grant_id, args.hermes_grant_id, args.refused_grant)
    )
    assert checkout_state(checkout) == revision
    assert inventory(args.authority_dir) == before, 'authority changed'
    print(json.dumps({'positive': positive, 'withheld': withheld, 'wrong_receiver': wrong_receiver, 'authority_unchanged': True,
                      'additional_refusals': refused,
                      'freefall_revision': revision, 'package_origin': time_stone_preview.__file__,
                      'native_dispatch': 'not invoked; only structured decider and advisory core methods called',
                      'freefall_module': sys.modules['freefall'].__file__}, sort_keys=True))


if __name__ == '__main__':
    main()
