import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import unittest
from unittest.mock import patch

from time_stone_preview import inspection
from time_stone_preview.enrollment import enroll, mint_credential, read_credential, revoke, rotate, status
from time_stone_preview.inspection_cli import seed_demo


@unittest.skipUnless(
    os.name == 'posix' and hasattr(sqlite3.Connection, 'deserialize'),
    'requires local POSIX authority and SQLite deserialize',
)
class EnrollmentTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name).resolve()
        self.root = self.home / 'managed'
        inspection.initialize_authority(self.root, managed=True)
        self.grant = seed_demo(self.root, 'hermes')['grant_id']
        self.other = seed_demo(self.root, 'freefall')['grant_id']
        self.credential_path = self.home / 'credential'
        mint_credential(self.credential_path)
        self.credential = read_credential(self.credential_path)
        self.service = inspection.InspectionService(self.root, 'hermes', credential=self.credential)

    def test_authorization_is_bound_to_receiver_and_saved_grant(self):
        self.assertEqual(status(self.root, self.grant)['status'], 'unenrolled')
        self.assertEqual(self.service.verify(self.grant)['status'], 'refused')
        enroll(self.root, self.grant, 'fixture-hermes', self.credential)
        self.assertEqual(status(self.root, self.grant)['host_id'], 'fixture-hermes')
        self.assertEqual(self.service.verify(self.grant)['status'], 'verified')
        self.assertEqual(self.service.plan_resume(self.grant)['status'], 'would_inspect')
        self.assertIs(self.service.plan_resume(self.grant)['executed'], False)
        bare = inspection.InspectionService(self.root, 'hermes')
        foreign = inspection.InspectionService(self.root, 'freefall', credential=self.credential)
        unknown = bare.with_credential('ts1_' + secrets.token_urlsafe(32))
        for client, grant in [(bare, self.grant), (foreign, self.grant),
                              (unknown, self.grant), (self.service, self.other)]:
            with self.subTest(receiver=client.receiver, grant=grant):
                self.assertEqual(client.verify(grant)['reason'], 'enrollment_required')
        self.assertEqual(inspection.inspect_grant(self.root, 'hermes', self.grant)['status'], 'refused')
        grant = self.root / 'grants' / self.grant / 'artifact.sqlite3'
        grant.write_bytes(b'disposable changed artifact')
        self.assertEqual(self.service.plan_resume(self.grant)['status'], 'refused')

    def test_rotation_rolls_back_on_invalid_replacement_and_revocation_is_terminal(self):
        enroll(self.root, self.grant, 'fixture-hermes', self.credential)
        replacement = 'ts1_' + secrets.token_urlsafe(32)
        enroll(self.root, self.other, 'fixture-freefall', replacement)
        with self.assertRaises(inspection.InspectionError):
            rotate(self.root, self.grant, replacement)
        self.assertEqual(self.service.verify(self.grant)['status'], 'verified')
        replacement = 'ts1_' + secrets.token_urlsafe(32)
        rotate(self.root, self.grant, replacement)
        self.assertEqual(self.service.verify(self.grant)['status'], 'refused')
        renewed = self.service.with_credential(replacement)
        self.assertEqual(renewed.verify(self.grant)['status'], 'verified')
        revoke(self.root, self.grant)
        revoke(self.root, self.grant)
        self.assertEqual(status(self.root, self.grant)['status'], 'revoked')
        self.assertEqual(renewed.verify(self.grant)['status'], 'refused')
        with self.assertRaises(inspection.InspectionError):
            enroll(self.root, self.grant, 'fixture-hermes', 'ts1_' + secrets.token_urlsafe(32))
        with self.assertRaises(inspection.InspectionError):
            rotate(self.root, self.grant, self.credential)

    def test_revoke_survives_operator_exit_and_mcp_restart(self):
        request = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                   'params': {'name': 'plan_resume', 'arguments': {'grant_id': self.grant}}}
        args = ['--authority-dir', self.root, '--credential-file', self.credential_path]

        def reconnect():
            response = subprocess.check_output(
                [sys.executable, '-m', 'time_stone_preview.mcp_server', *args],
                input=json.dumps(request) + '\n', text=True, timeout=10,
            )
            return json.loads(json.loads(response)['result']['content'][0]['text'])

        enroll(self.root, self.grant, 'fixture-hermes', self.credential)
        self.assertEqual(reconnect()['status'], 'would_inspect')
        subprocess.run([sys.executable, '-c',
                        'import os,sys; from pathlib import Path; '
                        'from time_stone_preview.enrollment import revoke; '
                        'revoke(Path(sys.argv[1]), sys.argv[2]); os._exit(0)',
                        self.root, self.grant], check=True, timeout=10)
        after = reconnect()
        self.assertEqual(after['status'], 'refused')
        self.assertIs(after['executed'], False)
        self.assertEqual(status(self.root, self.grant)['status'], 'revoked')

    def test_revoke_waits_for_an_authorized_read_snapshot(self):
        enroll(self.root, self.grant, 'fixture-hermes', self.credential)
        read_started = threading.Event()
        finish_read = threading.Event()
        revoke_at_commit = threading.Event()
        revoke_done = threading.Event()
        outcomes = {}
        real_connect = inspection._connect
        validate = inspection._inspect_semantic

        def hold_snapshot(manifest, raw):
            read_started.set()
            if not finish_read.wait(8):
                raise TimeoutError('read was not released')
            validate(manifest, raw)

        def trace_connect(root, *args, **kwargs):
            con = real_connect(root, *args, **kwargs)
            con.set_trace_callback(lambda query: revoke_at_commit.set() if query == 'COMMIT' else None)
            return con

        def read():
            outcomes['read'] = self.service.verify(self.grant)

        def admin():
            revoke(self.root, self.grant)
            revoke_done.set()

        with patch.object(inspection, '_inspect_semantic', hold_snapshot), patch(
            'time_stone_preview.enrollment._connect', trace_connect
        ):
            probe = threading.Thread(target=read)
            owner = threading.Thread(target=admin)
            probe.start()
            try:
                self.assertTrue(read_started.wait(4))
                owner.start()
                self.assertTrue(revoke_at_commit.wait(4))
                self.assertFalse(revoke_done.is_set())
            finally:
                finish_read.set()
                probe.join(8)
                if owner.ident is not None:
                    owner.join(8)
        self.assertEqual(outcomes['read']['status'], 'verified')
        self.assertTrue(revoke_done.is_set())
        self.assertEqual(self.service.verify(self.grant)['status'], 'refused')

    def test_private_credential_file_and_legacy_authority(self):
        self.assertEqual(self.credential_path.stat().st_mode & 0o777, 0o600)
        with self.assertRaises(FileExistsError):
            mint_credential(self.credential_path)
        self.credential_path.chmod(0o644)
        with self.assertRaises(inspection.InspectionError):
            read_credential(self.credential_path)
        legacy = self.home / 'legacy'
        old_grant = seed_demo(legacy, 'hermes')['grant_id']
        self.assertEqual(inspection.InspectionService(legacy, 'hermes').verify(old_grant)['status'], 'verified')
        client = inspection.InspectionService(legacy, 'hermes', credential=self.credential)
        self.assertEqual(client.verify(old_grant)['status'], 'refused')
        with self.assertRaises(inspection.InspectionError):
            enroll(legacy, old_grant, 'fixture-hermes', self.credential)
