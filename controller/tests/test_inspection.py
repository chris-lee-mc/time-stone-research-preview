import hashlib
import json
import os
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from time_stone_preview import inspection


@unittest.skipUnless(os.name == 'posix' and hasattr(sqlite3.Connection, 'deserialize'),
                     'inspection authority requires POSIX and SQLite deserialize')
class InspectionTests(unittest.TestCase):
    def setUp(self):
        directory = self.enterContext(TemporaryDirectory())
        self.work = Path(directory).resolve()
        self.root = self.work / 'authority'
        self.source = self.work / 'source.sqlite3'
        self.rows = [(1, 'draft retained'), (2, 'inspection pending')]
        with closing(sqlite3.connect(self.source)) as conn, conn:
            conn.execute('CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT NOT NULL)')
            conn.executemany('INSERT INTO items VALUES (?, ?)', self.rows)
        inspection.initialize_authority(self.root)
        self.grant = self.issue()
        self.service = inspection.InspectionService(self.root, 'hermes')

    def issue(self):
        return inspection.issue_sqlite_grant(
            self.root, self.source, origin='freefall', receiver='hermes', expected_rows=self.rows
        )['grant_id']

    def durable(self, grant):
        with closing(sqlite3.connect(self.root / 'grants.sqlite3')) as conn:
            conn.execute('PRAGMA query_only=ON')
            return conn.execute(
                'SELECT state, attempt_id, receipt FROM grants WHERE grant_id = ?', (grant,)
            ).fetchone()

    def bytes_at(self, root):
        return {path.relative_to(root): path.read_bytes() for path in root.rglob('*') if path.is_file()}

    def test_verify_and_resume_plan_do_not_consume_or_write(self):
        before = self.bytes_at(self.work)
        self.assertEqual(self.service.verify(self.grant)['status'], 'verified')
        plan = self.service.plan_resume(self.grant)
        self.assertEqual(plan['status'], 'would_inspect')
        self.assertIs(plan['dry_run'], True)
        self.assertIs(plan['executed'], False)
        self.assertEqual(self.durable(self.grant), ('issued', None, None))
        self.assertEqual(self.bytes_at(self.work), before)

    def test_rejects_wrong_receiver_unknown_id_and_traversal(self):
        for service, grant in ((inspection.InspectionService(self.root, 'freefall'), self.grant),
                               (self.service, '0' * 32), (self.service, '../name')):
            with self.subTest(grant=grant):
                self.assertEqual(service.verify(grant)['status'], 'refused')
                plan = service.plan_resume(grant)
                self.assertEqual(plan['status'], 'refused')
                self.assertIs(plan['executed'], False)
        self.assertEqual(self.durable(self.grant), ('issued', None, None))

    def test_receipt_readback_and_replay_in_other_process_and_directory(self):
        original = self.bytes_at(self.root / 'grants')
        source = self.source.read_bytes()
        result = inspection.inspect_grant(self.root, 'hermes', self.grant)
        self.assertEqual(result['status'], 'inspected')
        state, attempt, receipt = self.durable(self.grant)
        self.assertEqual(state, 'inspected')
        self.assertEqual(json.loads(receipt), result['receipt'])
        self.assertEqual(hashlib.sha256(receipt.encode()).hexdigest(), result['receipt_sha256'])
        self.assertEqual(result['receipt']['attempt_id'], attempt)
        self.assertEqual(self.source.read_bytes(), source)
        self.assertEqual(self.bytes_at(self.root / 'grants'), original)
        other_dir = self.work / 'different-output'
        other_dir.mkdir()
        replay = subprocess.run([
            sys.executable, '-I', '-B', '-c',
            'import json, sys; sys.path.insert(0, sys.argv[1]); '
            'from time_stone_preview.inspection import inspect_grant; '
            'print(json.dumps(inspect_grant(sys.argv[2], "hermes", sys.argv[3])))',
            str(Path(inspection.__file__).resolve().parents[1]), str(self.root), self.grant,
        ], cwd=other_dir, capture_output=True, text=True, timeout=15)
        self.assertEqual(replay.returncode, 0, replay.stderr)
        self.assertEqual(json.loads(replay.stdout)['status'], 'refused')
        self.assertEqual(self.durable(self.grant), (state, attempt, receipt))
        self.assertEqual(list(other_dir.iterdir()), [])

    def test_one_concurrent_attempt_reaches_the_inspector(self):
        states = []
        semantic = inspection._semantic

        def observe(raw, expected):
            states.append(self.durable(self.grant)[0])
            return semantic(raw, expected)

        def inspect(_):
            return inspection.inspect_grant(self.root, 'hermes', self.grant)['status']

        with patch.object(inspection, '_semantic', observe), ThreadPoolExecutor(max_workers=2) as executor:
            self.assertEqual(sorted(executor.map(inspect, range(2))), ['inspected', 'refused'])
        self.assertEqual(states, ['claimed'])

    def test_failed_inspection_stays_claimed_without_receipt(self):
        with patch.object(inspection, '_semantic', side_effect=inspection.InspectionError('uncertain')):
            with self.assertRaises(inspection.InspectionError):
                inspection.inspect_grant(self.root, 'hermes', self.grant)
        state, attempt, receipt = self.durable(self.grant)
        self.assertEqual(state, 'claimed')
        self.assertTrue(attempt)
        self.assertIsNone(receipt)
        self.assertEqual(inspection.inspect_grant(self.root, 'hermes', self.grant)['status'], 'refused')

    def test_failed_receipt_commit_keeps_claim_without_receipt(self):
        with closing(sqlite3.connect(self.root / 'grants.sqlite3')) as conn, conn:
            conn.execute("CREATE TRIGGER fail_receipt BEFORE UPDATE OF receipt ON grants "
                         "BEGIN SELECT RAISE(ABORT, 'simulated receipt failure'); END")
        with self.assertRaises(sqlite3.IntegrityError):
            inspection.inspect_grant(self.root, 'hermes', self.grant)
        state, attempt, receipt = self.durable(self.grant)
        self.assertEqual(state, 'claimed')
        self.assertTrue(attempt)
        self.assertIsNone(receipt)
        self.assertEqual(inspection.inspect_grant(self.root, 'hermes', self.grant)['status'], 'refused')

    def test_artifact_and_manifest_tampering_withhold_plan(self):
        for kind in ('artifact', 'manifest', 'sidecar', 'symlink', 'permissions'):
            with self.subTest(kind=kind):
                grant = self.issue()
                directory = self.root / 'grants' / grant
                artifact = directory / 'artifact.sqlite3'
                if kind == 'artifact':
                    artifact.write_bytes(b'wrong')
                elif kind == 'manifest':
                    (directory / 'manifest.json').write_bytes(b'{}')
                elif kind == 'sidecar':
                    artifact.with_name(artifact.name + '-wal').touch()
                elif kind == 'symlink':
                    artifact.unlink()
                    artifact.symlink_to(self.source)
                else:
                    artifact.chmod(0o644)
                before = self.bytes_at(directory)
                self.assertEqual(self.service.plan_resume(grant)['status'], 'refused')
                self.assertEqual(self.durable(grant), ('issued', None, None))
                self.assertEqual(self.bytes_at(directory), before)

    def test_only_enrolled_rows_and_inspect_action_are_accepted(self):
        with self.assertRaises(inspection.InspectionError):
            inspection.issue_sqlite_grant(
                self.root, self.source, origin='freefall', receiver='hermes', expected_rows=[(1, 'wrong')]
            )
        with self.assertRaises(inspection.InspectionError):
            inspection.inspect_grant(self.root, 'hermes', self.grant, action='execute')
        self.assertEqual(self.durable(self.grant), ('issued', None, None))

    def test_manifest_expansion_rejects_before_enrolling(self):
        value = '\x01' * 3000
        with closing(sqlite3.connect(self.source)) as conn, conn:
            conn.execute('DELETE FROM items')
            conn.execute('INSERT INTO items VALUES (1, ?)', (value,))
        before = self.bytes_at(self.root)
        with patch.object(inspection, '_MAX_BYTES', self.source.stat().st_size):
            with self.assertRaisesRegex(inspection.InspectionError, 'manifest exceeds'):
                inspection.issue_sqlite_grant(
                    self.root, self.source, origin='freefall', receiver='hermes', expected_rows=[(1, value)]
                )
        self.assertEqual(self.bytes_at(self.root), before)
