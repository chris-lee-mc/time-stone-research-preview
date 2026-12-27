"""Call Freefall's structured-decider API on one Rust-owned loopback session."""

import asyncio
import json
import os
from pathlib import Path
import re
import sys
from tempfile import TemporaryDirectory
import tomllib
from urllib.parse import urlsplit


VENDOR = 'openai-compatible'
SPEC = f'structured:{VENDOR}:time-stone-inspection'
MAX_INPUT = 16384


class Transport:
    key_envs = {VENDOR: []}
    reasoning_effort = ''

    def __init__(self, url, session_token):
        self._url = url
        self._session_token = session_token

    def base_url(self, vendor):
        if vendor != VENDOR:
            raise ValueError('unexpected Freefall vendor')
        return self._url

    def api_key(self, vendor):
        if vendor != VENDOR:
            raise ValueError('unexpected Freefall vendor')
        return self._session_token

    def ollama_think(self, _model):
        return True


def read_session():
    raw = sys.stdin.buffer.readline(MAX_INPUT + 1)
    if not raw.endswith(b'\n') or len(raw) > MAX_INPUT:
        raise ValueError('invalid session framing')
    session = json.loads(raw)
    if not isinstance(session, dict) or set(session) != {'base_url', 'session_token', 'profile'}:
        raise ValueError('invalid session')
    if any(not isinstance(value, str) for value in session.values()):
        raise ValueError('invalid session values')
    url = session['base_url']
    endpoint = urlsplit(url)
    if not endpoint.port or url != f'http://127.0.0.1:{endpoint.port}/v1':
        raise ValueError('inspection endpoint must be fixed to IPv4 loopback')
    if not re.fullmatch(r'ts1_[A-Za-z0-9_-]{43}', session['session_token']):
        raise ValueError('invalid bridge token')
    return session


def load_spec(profile):
    if os.environ.get('FREEFALL_OPENAI_COMPATIBLE_BASE_URL'):
        raise ValueError('unexpected Freefall endpoint override')
    values = tomllib.loads(profile)
    if set(values) != {'decider', 'dry_run'} or values['decider'] != SPEC or values['dry_run'] is not True:
        raise ValueError('dedicated dry-run profile required')
    from freefall.config import load_config

    with TemporaryDirectory(prefix='time-stone-freefall-') as folder:
        path = Path(folder) / 'inspection.toml'
        path.write_text(profile, encoding='utf-8')
        path.chmod(0o600)
        config = load_config(path)
    if config.decider != SPEC or config.dry_run is not True:
        raise ValueError('Freefall inspection profile was overridden')
    return config.decider


async def decide(session):
    spec = load_spec(session['profile'])
    from freefall.decide import Question, get_decider
    from freefall.providers._http import client

    url = session['base_url']
    http = client(url)
    try:
        if http.trust_env or http.follow_redirects:
            raise ValueError('unsafe Freefall inspection client')
        decider = get_decider(spec, Transport(url, session['session_token']))
        ready, action = await asyncio.wait_for(decider.decide([
            Question('inspection_ready', 'predicate', 'Is the inspection ready?'),
            Question('resume_action', 'choice', 'Which advisory resume action is appropriate?', ['inspect', 'decline']),
        ]), timeout=10)
        ready_now = ready.probability == 1.0
        advice = action.choice if action.choice in ('inspect', 'decline') else 'decline'
    finally:
        await http.aclose()
    return {'ready': ready_now, 'advice': advice, 'dry_run': True, 'executed': False}


if __name__ == '__main__':
    try:
        outcome = asyncio.run(decide(read_session()))
    except Exception:
        raise SystemExit('Freefall inspection unavailable') from None
    print(json.dumps(outcome, allow_nan=False))
