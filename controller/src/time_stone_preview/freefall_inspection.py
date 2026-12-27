"""Open a dedicated Freefall inspection session with a provisioned credential."""

from __future__ import annotations

import argparse
import asyncio
from contextlib import asynccontextmanager
import json
import os
from pathlib import Path
from threading import Thread
import tomllib

from .decision_server import ACTION_INSTRUCTIONS, MODEL, READY_INSTRUCTIONS, make_server
from .enrollment import read_credential
from .inspection import InspectionError, InspectionService, _read, _root, managed_authority


_VENDOR = 'openai-compatible'
_SPEC = f'structured:{_VENDOR}:{MODEL}'


class _InspectionTransport:
    """Expose only the fixed local destination and credential to Freefall."""

    key_envs = {_VENDOR: []}
    reasoning_effort = ''

    def __init__(self, url: str, credential: str):
        self._url = url
        self._credential = credential

    def base_url(self, vendor: str) -> str:
        if vendor != _VENDOR:
            raise InspectionError('unexpected inspection transport')
        return self._url

    def api_key(self, vendor: str) -> str:
        if vendor != _VENDOR:
            raise InspectionError('unexpected inspection transport')
        return self._credential

    def ollama_think(self, model: str) -> bool:
        return True


def _validate_profile(path: Path) -> None:
    if os.environ.get('FREEFALL_OPENAI_COMPATIBLE_BASE_URL'):
        raise InspectionError('remove the Freefall endpoint override from the inspection process')
    path = Path(path).absolute()
    _root(path.parent)
    settings = tomllib.loads(_read(path).decode('utf-8'))
    if set(settings) != {'decider', 'dry_run'} or settings['decider'] != _SPEC or settings['dry_run'] is not True:
        raise InspectionError('use a dedicated Freefall inspection profile')
    from freefall.config import load_config

    config = load_config(path)
    if config.decider != _SPEC or config.dry_run is not True:
        raise InspectionError('Freefall inspection profile was overridden')


@asynccontextmanager
async def protected_inspection(root: Path, grant_id: str, profile: Path, credential_file: Path):
    """Yield a function that asks the two advisory questions on an owned loopback bridge."""
    _validate_profile(profile)
    if not managed_authority(root):
        raise InspectionError('a managed inspection authority is required')
    async with _inspection_session(InspectionService(root, 'freefall'), grant_id,
                                   read_credential(credential_file)) as decide:
        yield decide


@asynccontextmanager
async def _inspection_session(service, grant_id: str, credential: str):
    from freefall.decide import Question, get_decider
    from freefall.providers._http import client

    server = make_server(service, grant_id, managed=True)
    worker = Thread(target=server.serve_forever, daemon=True)
    worker.start()
    http = None
    try:
        url = f'http://127.0.0.1:{server.server_port}/v1'
        http = client(url)
        if http.trust_env or http.follow_redirects:
            raise InspectionError('unsafe Freefall inspection HTTP client')
        decider = get_decider(_SPEC, _InspectionTransport(url, credential))

        async def decide():
            results = await asyncio.wait_for(decider.decide([
                Question('inspection_ready', 'predicate', READY_INSTRUCTIONS),
                Question('resume_action', 'choice', ACTION_INSTRUCTIONS, ['inspect', 'decline']),
            ]), timeout=10)
            return {'ready': results[0].probability == 1.0,
                    'advice': results[1].choice, 'dry_run': True, 'executed': False}

        yield decide
    finally:
        try:
            if http is not None:
                await http.aclose()
        finally:
            server.shutdown()
            server.server_close()
            worker.join()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--authority-dir', required=True, type=Path)
    parser.add_argument('--grant-id', required=True)
    parser.add_argument('--profile', required=True, type=Path)
    parser.add_argument('--credential-file', required=True, type=Path)
    args = parser.parse_args()

    async def run():
        async with protected_inspection(args.authority_dir, args.grant_id,
                                        args.profile, args.credential_file) as decide:
            return await decide()

    try:
        result = asyncio.run(run())
    except (ValueError, OSError, ImportError) as exc:
        detail = str(exc) if isinstance(exc, InspectionError) else 'Freefall inspection unavailable'
        parser.error(detail)
    except RuntimeError:
        parser.error('Freefall inspection unavailable')
    print(json.dumps(result, sort_keys=True))
    if not result['ready'] or result['advice'] != 'inspect':
        raise SystemExit(1)


if __name__ == '__main__':
    main()
