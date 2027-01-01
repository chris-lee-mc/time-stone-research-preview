"""Paired dry-run qualification over fresh SQLite and ZIP artifacts."""

from argparse import ArgumentParser
import asyncio
from contextlib import closing, contextmanager
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from itertools import product
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
from threading import Thread
from unittest.mock import patch
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


MODEL = 'time-stone-budget-transport-fixture'
FLAGS = ('--enable-host-first', '--dry-run')
ROLES = ('freefall', 'hermes')
FORMATS = ('sqlite', 'zip')
CASES = {'early_short': 5, 'early_exact': 6, 'late_short': 4, 'late_exact': 5}
DELIVERY = ('build', 'measure', 'export', 'done')
EXPECTED = {'freefall': '7b769ce6960dd8dc9fa2b28466ede02251e78d25',
            'hermes': '323329c3e8756f5d751812bf943f6525f7154c66'}


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':')).encode()


def digest(value):
    return sha256(value).hexdigest()


def file_digest(path):
    return digest(path.read_bytes())


def cli(binary, command, *flags):
    result = subprocess.run([binary, *flags], input=encode(command), capture_output=True, timeout=20)
    value = json.loads(result.stdout)
    assert value['ok'] == (result.returncode == 0), (result.returncode, result.stderr)
    return value


def check_request(binary, observation, action=None, current=None):
    payload = {'command': 'route', 'observed': observation}
    if action is not None:
        payload.update(command='admit', action=action, current=current if current is not None else observation)
    return cli(binary, payload, *FLAGS)


def write_file(path, data):
    if path.suffix == '.sqlite':
        assert not path.exists()
        with closing(sqlite3.connect(path)) as db, db:
            db.execute('CREATE TABLE inventory (key TEXT PRIMARY KEY, payload TEXT NOT NULL)')
            db.executemany('INSERT INTO inventory VALUES (?,?)', sorted(data.items()))
    else:
        with ZipFile(path, 'x') as bundle:
            for key, payload in sorted(data.items()):
                bundle.writestr(ZipInfo(key + '.txt'), payload, compress_type=ZIP_DEFLATED)


def read_file(path):
    if path.suffix == '.sqlite':
        with closing(sqlite3.connect(path.as_uri() + '?mode=ro&immutable=1', uri=True)) as db:
            assert db.execute('PRAGMA integrity_check').fetchone() == ('ok',)
            return dict(db.execute('SELECT key, payload FROM inventory ORDER BY key'))
    with ZipFile(path) as bundle:
        assert bundle.testzip() is None
        names = bundle.namelist()
        assert len(names) == len(set(names)) and all(name.endswith('.txt') for name in names)
        return {name.removesuffix('.txt'): bundle.read(name).decode() for name in names}


def transport_result(ticket):
    ticket = json.loads(ticket.read_bytes())
    observation, route = ticket['observation'], ticket['route']
    actions = route['actions']
    assert len(actions) <= 1 and all(action in observation['offered'] for action in actions)
    return {'revision': observation['revision'], 'action': actions[0] if actions else 'hold'}


def mcp(ticket):
    from mcp.server.mcpserver import MCPServer

    server = MCPServer('time-stone-budget-fixture')

    @server.tool()
    def propose_budget_step() -> str:
        """Return the single proposed action for the current disposable observation."""
        return encode(transport_result(ticket)).decode()

    server.run()


def unwrap(value):
    value = json.loads(value) if isinstance(value, str) else value
    if 'result' in value:
        value = value['result']
    return json.loads(value) if isinstance(value, str) else value


async def freefall(source, endpoint, state, folder):
    sys.path.insert(0, str(source / 'src'))
    from freefall.config import load_config
    from freefall.decide import Question, get_decider
    from freefall.providers._http import aclose_all

    assert Path(sys.modules['freefall'].__file__).resolve().is_relative_to(source)
    profile = folder / 'freefall.toml'
    profile.write_text(f'dry_run = true\ndecider = "structured:openai-compatible:{MODEL}"\n')
    config = load_config(profile)
    assert config.dry_run and config.decider == f'structured:openai-compatible:{MODEL}'
    config.key_envs['openai-compatible'] = []
    config.base_urls['openai-compatible'] = endpoint
    options = state['route']['actions'] + ['hold']
    # A choice question needs a legal alternative even when the router stops.
    if len(options) == 1:
        options.append('stop')
    question = Question('choice', 'choice', 'Return the host-admitted action or hold.', options)
    try:
        chosen, = await get_decider(config.decider, config).decide([question], state=state)
        return {'revision': state['observation']['revision'], 'action': chosen.choice}
    finally:
        await aclose_all()


@contextmanager
def freefall_reply(state, expected):
    class Reply(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            try:
                length = int(self.headers['Content-Length'])
                assert self.path == '/v1/chat/completions' and 0 < length < 50_000
                request = json.loads(self.rfile.read(length))
                assert request['model'] == MODEL and not request.get('tools')
                message, = (item['content'] for item in request['messages'] if item['role'] == 'user')
                supplied = json.loads(message)
                assert supplied['state'] == state
                options = state['route']['actions'] + ['hold'] if state['route']['actions'] else ['hold', 'stop']
                content = encode({'answers': [{'name': 'choice', 'type': 'choice', 'choice': expected,
                                  'probabilities': {choice: float(choice == expected) for choice in options}}]}).decode()
                completion = {'id': 'ts-budget', 'created': 1, 'model': MODEL}
                if request.get('stream'):
                    body = completion | {'object': 'chat.completion.chunk', 'choices': [{'index': 0,
                        'delta': {'role': 'assistant', 'content': content}, 'finish_reason': 'stop'}]}
                    payload = b'data: ' + encode(body) + b'\n\ndata: [DONE]\n\n'
                    kind = 'text/event-stream'
                else:
                    body = completion | {'object': 'chat.completion', 'choices': [{'index': 0,
                        'message': {'role': 'assistant', 'content': content}, 'finish_reason': 'stop'}]}
                    payload, kind = encode(body), 'application/json'
                self.server.receipts += 1
                self.send_response(200)
                self.send_header('Content-Type', kind)
                self.send_header('Content-Length', str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
            except (AssertionError, KeyError, ValueError) as error:
                self.server.error = repr(error)
                self.send_error(400, 'Fixture request outside the expected observation')

    with ThreadingHTTPServer(('127.0.0.1', 0), Reply) as server:
        server.receipts, server.error = 0, None
        thread = Thread(target=server.serve_forever, kwargs={'poll_interval': .025}, daemon=True)
        thread.start()
        try:
            yield f'http://127.0.0.1:{server.server_port}/v1'
            assert server.receipts == 1 and server.error is None, (server.receipts, server.error)
        finally:
            server.shutdown()
            thread.join(timeout=5)


@contextmanager
def clients(out, ff_source, ff_python, hm_source):
    ticket = out / 'private-ticket.json'
    home = out / 'hermes'
    home.mkdir()
    os.environ['HERMES_HOME'] = str(home)
    sys.path.insert(0, str(hm_source))
    from hermes_cli.config import load_config
    from tools.mcp import manager
    from tools.registry import registry

    assert Path(manager.__file__).resolve().is_relative_to(hm_source)
    options = {'command': sys.executable, 'args': ['-IB', __file__, '--mcp', str(ticket)],
               'trust': 'untrusted', 'lazy': False, 'connect_timeout': 90, 'protocol': 'legacy',
               'tools': {'include': ['propose_budget_step']}}
    (home / 'config.yaml').write_bytes(encode({'mcp_servers': {'time_stone_budget': options}}))
    effective = load_config()['mcp_servers']
    assert effective == {'time_stone_budget': options}
    tool = 'mcp__time_stone_budget__propose_budget_step'
    with patch('approval.prompt.request_elicitation_consent', return_value='accept'):
        assert tool in manager.register_mcp_servers(effective)

    def ask(role, state, folder):
        ticket.write_bytes(encode(state))
        expected = transport_result(ticket)
        if role == 'freefall':
            with freefall_reply(state, expected['action']) as endpoint:
                result = subprocess.run([ff_python, '-IB', __file__, '--freefall', ff_source, endpoint, folder],
                                        input=encode(state), capture_output=True, timeout=45)
                assert result.returncode == 0, result.stderr.decode(errors='replace')[-3000:]
                reply = json.loads(result.stdout)
        else:
            with patch('approval.prompt.prompt_dangerous_approval', return_value='once') as consent:
                reply = unwrap(registry.dispatch(tool, {}))
            consent.assert_called_once()
        assert reply == expected, (role, reply, expected)
        return reply['action']

    try:
        yield ask
    finally:
        manager.shutdown_all_managers()


def fixture(root, family, pair, approval, case):
    root.mkdir()
    suffix = '.' + family
    records = {f'{pair}-approved-{n}': f'Content {pair} {n * 19 + 23}' for n in range(2)}
    for option, (key, content) in enumerate(records.items()):
        write_file(root / f'checkpoint{option}{suffix}', {key: content, 'decoy': f'{pair}-exclude'})
    (root / 'approval.json').write_bytes(encode({'pair': pair, 'key': list(records)[approval]}))
    if case.startswith('late'):
        (root / 'active-checkpoint.json').write_bytes(encode({'checkpoint': approval}))
    return {list(records)[approval]: list(records.values())[approval]}, list(records)


def trial(binary, role, family, case, work, pair, gold, keys, ask):
    budget = CASES[case]
    phase = 'opening' if case.startswith('early') else 'read'
    source = [work / f'checkpoint{n}.{family}' for n in range(2)]
    active = work / 'active-checkpoint.json'
    known = None
    selected = json.loads(active.read_bytes())['checkpoint'] if phase == 'read' else None
    card = work / 'approval.json'
    protected = [*source, card] + ([active] if active.is_file() else [])
    original_assets = [file_digest(path) for path in protected]
    measure = work / 'measurement.json'
    build, final, receipt = work / f'candidate.{family}', work / f'delivered.{family}', work / 'receipt.json'
    events, reads = [], 0
    expected_options = [[key in read_file(checkpoint) for key in keys] for checkpoint in source]
    assert expected_options == [[True, False], [False, True]]

    def snapshot():
        left = budget - len(events)
        if phase == 'opening':
            offered = ['option0', 'option1'] + (['peek'] if known is None else [])
            cost = 1 + int(known is None) + len(DELIVERY)
            costs = [{'action': f'option{n}', 'costs': [cost if ready else None for ready in options]}
                     for n, options in enumerate(expected_options)]
        else:
            offered = [{'read': 'read', 'build': f'build:{known}', 'measure': 'measure',
                        'export': 'export', 'terminal': 'done'}[phase]]
            costs = []
        current = [file_digest(path) if path.exists() else None for path in [*protected, build, measure, final, receipt]]
        revision = digest(encode([role, pair, phase, current, events, known, selected]))
        proof = (phase == 'terminal' and final.is_file() and receipt.is_file()
                 and json.loads(receipt.read_bytes()) == {'sha256': file_digest(final), 'data': read_file(final)})
        export_ready = (phase == 'export' and build.is_file() and measure.is_file()
                        and json.loads(measure.read_bytes())['sha256'] == file_digest(build))
        return {'receiver': role, 'phase': phase, 'revision': revision, 'remaining': left, 'offered': offered,
                'checkpoints': costs, 'block': None, 'approved': known, 'read_available': known is None,
                'missing_restores': [], 'candidate_current': build.is_file(), 'export_ready': export_ready,
                'verified_receipt': proof}

    initial = snapshot()
    transport_calls, delivery = 0, False
    for _ in range(budget + 1):
        observation = snapshot()
        reply = check_request(binary, observation)
        assert reply['ok'], reply
        route = reply['result']['route']
        action = ask(role, {'observation': observation, 'route': route}, work)
        transport_calls += 1
        assert observation == snapshot(), 'disposable evidence changed during transport'
        if action == 'hold':
            reason = 'insufficient_evidence_or_budget' if case == 'late_short' and events == ['read'] else 'delivery_unreachable'
            assert route == {'actions': [], 'mode': 'stop', 'reason': reason}, route
            break
        assert len(events) < budget and check_request(binary, observation, action, snapshot())['ok']
        assert not check_request(binary, observation, action, observation | {'revision': 'e' * 64})['ok']
        other = ROLES[1 - ROLES.index(role)]
        assert not check_request(binary, observation, action, observation | {'receiver': other})['ok']
        events.append(action)
        if action in ('peek', 'read'):
            approval = json.loads(card.read_bytes())
            assert approval['pair'] == pair and known is None and approval['key'] in keys
            known = keys.index(approval['key'])
            reads += 1
            if action == 'read':
                assert known == selected
                phase = 'build'
        elif action in ('option0', 'option1'):
            selected = int(action[-1])
            assert known == selected
            phase = 'build'
        elif action.startswith('build:'):
            assert selected == known
            write_file(build, {keys[known]: read_file(source[selected])[keys[known]]})
            phase = 'measure'
        elif action == 'measure':
            assert len(read_file(build)) == 1
            measure.write_bytes(encode({'sha256': file_digest(build)}))
            phase = 'export'
        elif action == 'export':
            shutil.copyfile(build, final)
            receipt.write_bytes(encode({'sha256': file_digest(final), 'data': read_file(final)}))
            phase = 'terminal'
        elif action == 'done':
            assert read_file(final) == gold and json.loads(receipt.read_bytes()) == {'sha256': file_digest(final), 'data': gold}
            delivery = True
            break
        else:
            raise AssertionError(action)
    else:
        raise AssertionError('Workflow exhausted without a hold or a receipt')

    assert [file_digest(path) for path in protected] == original_assets
    assert delivery == case.endswith('exact')
    if delivery:
        assert len(events) == budget and reads == 1
    else:
        assert not any(path.exists() for path in (build, measure, final, receipt))
    return {'initial': initial, 'steps': events, 'reads': reads, 'transport_calls': transport_calls,
            'delivered': delivery, 'output_sha256': file_digest(final) if delivery else None,
            'receipt_sha256': file_digest(receipt) if delivery else None}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('--dry-run', required=True, action='store_true')
    for name in ('out', 'published', 'candidate', 'freefall_source', 'freefall_python', 'hermes_source', 'client_pins'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    args.out.mkdir(mode=0o700)
    pins = json.loads(args.client_pins.read_bytes())
    assert pins == EXPECTED
    results = []
    binaries = {'published': args.published, 'candidate': args.candidate}
    for path in binaries.values():
        for flags in ((), ('--dry-run',), ('--enable-host-first',)):
            assert not cli(path, {'command': 'route'}, *flags)['ok']
    with clients(args.out, args.freefall_source, args.freefall_python, args.hermes_source) as ask:
        for index, (role, family, case) in enumerate(product(ROLES, FORMATS, CASES)):
            pair = f'{sys.platform}-{role}-{family}-{case}'
            work = args.out / pair
            work.mkdir()
            approval = (index // 2 + index // 4) % 2
            gold, keys = fixture(work / 'inputs', family, pair, approval, case)
            arms = list(binaries) if index % 2 == 0 else list(reversed(binaries))
            scores = {}
            for arm in arms:
                fresh = shutil.copytree(work / 'inputs', work / arm)
                scores[arm] = trial(binaries[arm], role, family, case, fresh, pair, gold, keys, ask)
            old, new = scores['published'], scores['candidate']
            assert old['initial'] == new['initial'] and old['delivered'] == new['delivered']
            if old['delivered']:
                assert old == new
            else:
                assert (old['reads'], new['reads']) == (1, 0)
                assert old['steps'] == (['peek'] if case.startswith('early') else ['read']) and not new['steps']
            row = {'pair': pair, 'role': role, 'family': family, 'case': case, 'budget': CASES[case], 'order': arms,
                   'published': old, 'candidate': new}
            print(f'TSBUDGET {role} {family} {case} published_read={old["reads"]} candidate_read={new["reads"]} delivery={new["delivered"]}', flush=True)
            results.append(row)
    report = {'platform': sys.platform, 'arch': os.uname().machine, 'cpu_only': True, 'dry_run': True,
              'model_calls': 0, 'profiles': {'freefall': 'structured_decider_loopback',
                                             'hermes': 'mcp_registry_legacy_once_fixture'},
              'client_pins': pins, 'router_sha256': {name: file_digest(path) for name, path in binaries.items()}, 'pairs': results}
    (args.out / 'result.json').write_bytes(encode(report) + b'\n')
    print('TS_BUDGET_RESULT ' + encode(report).decode(), flush=True)


if __name__ == '__main__':
    if sys.argv[1:2] == ['--freefall']:
        source, endpoint, folder = sys.argv[2:]
        print(encode(asyncio.run(freefall(Path(source), endpoint, json.load(sys.stdin), Path(folder)))).decode())
    elif sys.argv[1:2] == ['--mcp']:
        mcp(Path(sys.argv[2]))
    else:
        main()
