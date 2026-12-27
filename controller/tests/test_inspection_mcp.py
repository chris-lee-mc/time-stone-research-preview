import io
import json
import unittest
from unittest.mock import patch

from time_stone_preview.mcp_server import handle, serve


class Service:
    def __init__(self):
        self.calls = []

    def verify(self, grant):
        self.calls.append(('verify', grant))
        return {'status': 'verified'}

    def plan_resume(self, grant):
        self.calls.append(('plan_resume', grant))
        return {'status': 'would_inspect', 'dry_run': True, 'executed': False}


class MCPTests(unittest.TestCase):
    def setUp(self):
        self.service = Service()

    def request(self, method, params=None):
        return handle({'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params or {}}, self.service)

    def test_discovery_and_calls(self):
        init = self.request('initialize', {'protocolVersion': '2025-06-18'})
        self.assertEqual(init['result']['protocolVersion'], '2025-06-18')
        tools = self.request('tools/list')['result']['tools']
        self.assertEqual({tool['name'] for tool in tools}, {'verify', 'plan_resume'})
        for name in ('verify', 'plan_resume'):
            reply = self.request('tools/call', {'name': name, 'arguments': {'grant_id': 'abc'}})
            self.assertFalse(reply['result']['isError'])
            self.assertIn(json.loads(reply['result']['content'][0]['text'])['status'], ('verified', 'would_inspect'))
        self.assertEqual(self.service.calls, [('verify', 'abc'), ('plan_resume', 'abc')])

    def test_malformed_never_calls_service(self):
        for name, args in [('execute', {'grant_id': 'x'}), ('verify', {}), ('verify', {'grant_id': 3}),
                           ('verify', {'grant_id': 'x', 'receiver': 'other'}), ('verify', [])]:
            self.assertIn('error', self.request('tools/call', {'name': name, 'arguments': args}))
        self.assertEqual(self.request('unknown')['error']['code'], -32601)
        self.assertIsNone(handle({'jsonrpc': '2.0', 'method': 'tools/call',
                                  'params': {'name': 'verify', 'arguments': {'grant_id': 'x'}}}, self.service))
        self.assertEqual(self.service.calls, [])

    def test_bad_json_does_not_stop_server(self):
        stream = io.StringIO('not json\n' + json.dumps({'jsonrpc': '2.0', 'id': 5, 'method': 'ping'}) + '\n')
        out = io.StringIO()
        with patch('sys.stdin', stream), patch('sys.stdout', out):
            serve(self.service)
        replies = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertEqual(replies[0]['error']['code'], -32700)
        self.assertEqual(replies[1]['result'], {})

    def test_service_error_does_not_leak(self):
        def fail(_):
            raise ValueError('sensitive path')
        self.service.verify = fail
        reply = self.request('tools/call', {'name': 'verify', 'arguments': {'grant_id': 'abc'}})
        self.assertTrue(reply['result']['isError'])
        self.assertNotIn('sensitive', str(reply))


if __name__ == '__main__':
    unittest.main()
