"""Offline authority tests: synthetic bytes stand in for a TLS-verified peer.

These tests do not exercise TLS verification, networking, or OS isolation.
"""
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest

from time_stone_preview import inspection
from time_stone_preview.enrollment import (
    _enroll_digest, _revoke_identity, _rotate_digest, enroll,
)
from time_stone_preview.inspection_cli import seed_demo
from time_stone_preview.remote_inspection import _inspection


@unittest.skipUnless(
    os.name == 'posix' and hasattr(sqlite3.Connection, 'deserialize'),
    'requires local POSIX authority and SQLite deserialize',
)
class RemoteAuthorityTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.root = self.home / 'remote'
        inspection.initialize_authority(self.root, remote=True)
        self.grant = seed_demo(self.root, 'hermes')['grant_id']
        self.other = seed_demo(self.root, 'freefall')['grant_id']
        self.cert = b'synthetic verified peer certificate one'
        self.replacement = b'synthetic verified peer certificate two'
        self.other_cert = b'synthetic verified peer certificate three'
        _enroll_digest(self.root, self.grant, 'fixture-hermes', inspection._digest(self.cert), version=3)
        _enroll_digest(self.root, self.other, 'fixture-freefall', inspection._digest(self.other_cert), version=3)

    def call(self, cert, grant=None, receiver='hermes', operation='verify', root=None):
        return _inspection(root or self.root, {
            'operation': operation, 'grant_id': grant or self.grant, 'receiver': receiver,
        }, cert)

    def test_identity_is_bound_to_grant_and_receiver(self):
        self.assertEqual(self.call(self.cert)['status'], 'verified')
        result = self.call(self.cert, operation='plan_resume')
        self.assertEqual(result, {'status': 'would_inspect', 'dry_run': True, 'executed': False})
        for cert, grant, receiver in [
            (None, self.grant, 'hermes'),
            (self.other_cert, self.grant, 'hermes'),
            (self.cert, self.other, 'freefall'),
            (self.cert, self.grant, 'freefall'),
            (self.other_cert, self.other, 'hermes'),
        ]:
            with self.subTest(cert=cert, grant=grant, receiver=receiver):
                self.assertEqual(self.call(cert, grant, receiver)['status'], 'refused')

    def test_rotation_and_terminal_revocation(self):
        # Reusing another grant's identity must roll back the rotation.
        with self.assertRaises(inspection.InspectionError):
            _rotate_digest(self.root, self.grant, inspection._digest(self.other_cert), version=3)
        self.assertEqual(self.call(self.cert)['status'], 'verified')
        _rotate_digest(self.root, self.grant, inspection._digest(self.replacement), version=3)
        self.assertEqual(self.call(self.cert)['status'], 'refused')
        self.assertEqual(self.call(self.replacement)['status'], 'verified')
        _revoke_identity(self.root, self.grant, version=3)
        _revoke_identity(self.root, self.grant, version=3)
        self.assertEqual(self.call(self.replacement)['status'], 'refused')
        with self.assertRaises(inspection.InspectionError):
            _enroll_digest(self.root, self.grant, 'fixture-hermes', inspection._digest(self.cert), version=3)
        with self.assertRaises(inspection.InspectionError):
            _rotate_digest(self.root, self.grant, inspection._digest(self.cert), version=3)

    def test_remote_authority_refuses_legacy_paths(self):
        for credential in (None, 'ts1_' + 'a' * 43):
            service = inspection.InspectionService(self.root, 'hermes', credential=credential)
            self.assertEqual(service.verify(self.grant)['status'], 'refused')
            self.assertEqual(service.plan_resume(self.grant)['status'], 'refused')
        self.assertEqual(inspection.inspect_grant(self.root, 'hermes', self.grant)['status'], 'refused')
        with self.assertRaises(inspection.InspectionError):
            enroll(self.root, self.grant, 'fixture-hermes', 'ts1_' + 'a' * 43)
        self.assertEqual(self.call(self.cert)['status'], 'verified')

    def test_remote_inspection_refuses_legacy_and_managed_authorities(self):
        for name, managed in [('legacy', False), ('managed', True)]:
            root = self.home / name
            inspection.initialize_authority(root, managed=managed)
            grant = seed_demo(root, 'hermes')['grant_id']
            if managed:
                enroll(root, grant, 'fixture-hermes', 'ts1_' + 'a' * 43)
            with self.subTest(version=name):
                self.assertEqual(self.call(self.cert, grant, root=root)['status'], 'refused')
                with self.assertRaises(inspection.InspectionError):
                    _enroll_digest(root, grant, 'fixture-hermes', inspection._digest(self.cert), version=3)


if __name__ == '__main__':
    unittest.main()
