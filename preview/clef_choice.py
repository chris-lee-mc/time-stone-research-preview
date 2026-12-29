"""Optional one-pass judge for an already admitted Time Stone action menu."""
import argparse
from hashlib import file_digest
from http.client import HTTPConnection, HTTPException
import json
from math import isclose, isfinite
import os
from pathlib import Path
import stat
import sys
from time import monotonic

SUSHI_SHA256 = '0cd8e3291c223a623cf7381ae9d96f4077924464e22c99ecce5b588c9ea1fa09'
MAX_RESPONSE = 16_384
TIMEOUT_SECONDS = 30


def sha256(path):
    with path.open('rb') as handle:
        return file_digest(handle, 'sha256').hexdigest()


class ClefChoice:
    def __init__(self, binary, port, key, *, enabled=False, dry_run=False):
        if not (enabled and dry_run):
            raise ValueError('Clef needs explicit opt-in and dry-run')
        if not 0 < port < 65536 or not key or not key.isascii() or any(ch.isspace() for ch in key):
            raise ValueError('Invalid local service configuration')
        if sha256(binary) != SUSHI_SHA256:
            raise ValueError('Sushi binary differs from the qualified build')
        self.port, self.key = port, key

    def choose(self, route, state, menu):
        """Return one host-issued ID or an explicit hold. Host re-admission is required."""
        actions = route.get('actions')
        if route.get('mode') != 'fast' or not isinstance(actions, list):
            return {'action': 'hold', 'reason': 'ineligible_route'}
        if (not isinstance(state, str) or not state or not isinstance(menu, dict) or not 2 <= len(actions) <= 3
                or any(not isinstance(action, str) or not action for action in actions)
                or len(set(actions)) != len(actions) or set(actions) != set(menu)
                or 'hold' in menu or any(not isinstance(label, str) or not label for label in menu.values())):
            return {'action': 'hold', 'reason': 'invalid_menu'}
        ids = dict(zip('ABC', actions))
        labels = {letter: menu[action] for letter, action in ids.items()}
        labels['ABCD'[len(actions)]] = 'Hold when evidence is insufficient'
        query = {'state': state, 'questions': {'q': {'type': 'choice',
                 'instructions': 'Select the single justified action from the current application state.',
                 'criteria': labels}}}
        body = json.dumps(query).encode()
        if len(body) > 16_384:
            return {'action': 'hold', 'reason': 'input_limit'}
        connection = HTTPConnection('127.0.0.1', self.port, timeout=TIMEOUT_SECONDS)
        started = monotonic()
        try:
            connection.request('POST', '/v1/systemone', body, {'Content-Type': 'application/json',
                               'Authorization': 'Bearer ' + self.key})
            reply = connection.getresponse()
            if reply.status != 200:
                return {'action': 'hold', 'reason': 'backend_refused'}
            payload = reply.read(MAX_RESPONSE + 1)
            if len(payload) > MAX_RESPONSE:
                return {'action': 'hold', 'reason': 'response_limit'}
            data = json.loads(payload)
            scores = data['probabilities']['q']
            usage = data['usage']
            if (not isinstance(scores, dict) or set(scores) != set(labels)
                    or any(type(p) not in (float, int) or not isfinite(p) or not 0 <= p <= 1 for p in scores.values())
                    or not isclose(sum(scores.values()), 1.0, abs_tol=1e-5)
                    or type(usage['input_tokens']) is not int or not 0 < usage['input_tokens'] <= 1024
                    or type(usage['output_tokens']) is not int or usage['output_tokens'] != 0):
                return {'action': 'hold', 'reason': 'invalid_response'}
            best = max(scores, key=scores.get)
            if sum(score == scores[best] for score in scores.values()) != 1:
                return {'action': 'hold', 'reason': 'tied_scores'}
            if monotonic() - started > TIMEOUT_SECONDS or data['answers']['q']['choice'] != best:
                return {'action': 'hold', 'reason': 'invalid_response'}
            return {'action': ids.get(best, 'hold'), 'reason': 'clef_choice', 'probabilities': scores,
                    'input_tokens': usage['input_tokens'], 'request_s': monotonic() - started}
        except (OSError, HTTPException, ValueError, KeyError, TypeError, OverflowError):
            return {'action': 'hold', 'reason': 'backend_unavailable_or_invalid'}
        finally:
            connection.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--enable-clef', action='store_true')
    parser.add_argument('--dry-run', action='store_true')
    parser.add_argument('--sushi-binary', required=True, type=Path)
    parser.add_argument('--sidecar-port', required=True, type=int)
    parser.add_argument('--key-file', required=True, type=Path)
    args = parser.parse_args()
    if not args.enable_clef or not args.dry_run:
        parser.error('Clef needs explicit --enable-clef and --dry-run')
    descriptor = os.open(args.key_file, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, 'rb') as key:
        info = os.fstat(key.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077 or info.st_size > 256:
            parser.error('Use an owner-only regular key file')
        secret = key.read(257).decode('ascii').strip()
    client = ClefChoice(args.sushi_binary, args.sidecar_port, secret, enabled=True, dry_run=True)
    message = sys.stdin.buffer.read(16_385)
    if len(message) > 16_384:
        parser.error('Input exceeds 16 KiB')
    request = json.loads(message)
    print(json.dumps(client.choose(request['route'], request['state'], request['menu']), allow_nan=False))


if __name__ == '__main__':
    main()
