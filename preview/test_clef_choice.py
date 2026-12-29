import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch

import clef_choice as profile


class ClefChoiceTests(unittest.TestCase):
    def setUp(self):
        self.route = {'mode': 'fast', 'actions': ['option0', 'option1']}
        self.menu = {'option0': 'Apply compact', 'option1': 'Apply spacious'}
        with patch.object(profile, 'sha256', return_value=profile.SUSHI_SHA256):
            self.client = profile.ClefChoice(Path('/test/sushi'), 49152, 'test-key', enabled=True, dry_run=True)

    def request(self, scores, letter, status=200):
        reply = Mock(status=status)
        reply.read.return_value = json.dumps({'probabilities': {'q': scores}, 'answers': {'q': {'choice': letter}},
                                              'usage': {'input_tokens': 127, 'output_tokens': 0}}).encode()
        with patch.object(profile, 'HTTPConnection') as connect:
            connect.return_value.getresponse.return_value = reply
            choice = self.client.choose(self.route, 'Target compact.', self.menu)
        connect.assert_called_once_with('127.0.0.1', 49152, timeout=30)
        connect.return_value.close.assert_called_once()
        return choice

    def test_destination_and_win(self):
        self.assertEqual(self.request({'A': .1, 'B': .8, 'C': .1}, 'B')['action'], 'option1')
        self.assertEqual(self.request({'A': .1, 'B': .1, 'C': .8}, 'C')['action'], 'hold')

    def test_invalid_tied_and_backend_refused(self):
        for scores, letter, status in [({'A': .5, 'B': .5, 'C': 0}, 'A', 200),
                                        ({'A': .9, 'B': 0, 'D': .1}, 'A', 200),
                                        ({'A': .9, 'B': 0, 'C': .1}, 'B', 200), ({}, 'A', 503)]:
            with self.subTest(scores=scores, status=status):
                self.assertEqual(self.request(scores, letter, status)['action'], 'hold')

    def test_disabled_gate_and_binary_pin(self):
        for kwargs in ({}, {'enabled': True}, {'dry_run': True}):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(ValueError, 'explicit opt-in'):
                profile.ClefChoice(Path('/missing'), 49152, 'test-key', **kwargs)
        with TemporaryDirectory() as folder:
            binary = Path(folder) / 'different-sushi'
            binary.write_bytes(b'different build')
            with self.assertRaisesRegex(ValueError, 'qualified build'):
                profile.ClefChoice(binary, 49152, 'test-key', enabled=True, dry_run=True)

    def test_no_backend_without_eligible_route(self):
        with patch.object(profile, 'HTTPConnection') as connect:
            self.assertEqual(self.client.choose({'mode': 'host'}, 'ready', self.menu)['action'], 'hold')
            self.assertEqual(self.client.choose(self.route, 'ready', self.menu | {'outside': 'extra'})['action'], 'hold')
        connect.assert_not_called()


if __name__ == '__main__':
    unittest.main()
