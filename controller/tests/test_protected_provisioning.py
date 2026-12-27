import asyncio
import os
from pathlib import Path
import sqlite3
import sys
from tempfile import TemporaryDirectory
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

from time_stone_preview import enrollment, freefall_inspection, inspection
from time_stone_preview.inspection_cli import seed_demo


@unittest.skipUnless(
    os.name == 'posix' and hasattr(sqlite3.Connection, 'deserialize'),
    'requires local POSIX authority and SQLite deserialize',
)
class ProtectedProvisioningTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name).resolve()
        self.root = self.home / 'authority'
        inspection.initialize_authority(self.root, managed=True)
        self.grant = seed_demo(self.root, 'freefall')['grant_id']
        self.old = self.home / 'old.credential'
        enrollment.provision(self.root, self.grant, self.old, host_id='fixture-freefall')
        self.old_value = enrollment.read_credential(self.old)
        self.service = inspection.InspectionService(self.root, 'freefall', credential=self.old_value)

    def test_existing_file_and_symlink_are_never_overwritten(self):
        target = self.home / 'target'
        target.write_text('sentinel')
        target.chmod(0o600)
        link = self.home / 'link'
        link.symlink_to(target)
        for path in (self.old, target, link):
            before = path.read_bytes()
            with self.subTest(path=path.name), self.assertRaises((OSError, inspection.InspectionError)):
                enrollment.provision(self.root, self.grant, path)
            self.assertEqual(path.read_bytes(), before)
            self.assertEqual(self.service.verify(self.grant)['status'], 'verified')
        self.assertTrue(link.is_symlink())

    def test_failed_replacement_preserves_old_and_staged_file_can_be_reconciled(self):
        replacement = self.home / 'staged.credential'
        with patch.object(enrollment, 'rotate', side_effect=inspection.InspectionError('injected failure')):
            with self.assertRaises(inspection.InspectionError):
                enrollment.provision(self.root, self.grant, replacement)
        staged = enrollment.read_credential(replacement)
        self.assertEqual(replacement.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.service.verify(self.grant)['status'], 'verified')
        self.assertTrue(enrollment.status(self.root, self.grant, credential=self.old_value)['credential_active'])
        self.assertFalse(enrollment.status(self.root, self.grant, credential=staged)['credential_active'])

    def test_successful_replacement_retires_prior_credential(self):
        replacement = self.home / 'replacement.credential'
        enrollment.provision(self.root, self.grant, replacement)
        value = enrollment.read_credential(replacement)
        self.assertEqual(self.service.verify(self.grant)['status'], 'refused')
        self.assertEqual(self.service.with_credential(value).verify(self.grant)['status'], 'verified')
        self.assertFalse(enrollment.status(self.root, self.grant, credential=self.old_value)['credential_active'])
        self.assertTrue(enrollment.status(self.root, self.grant, credential=value)['credential_active'])

    def test_wrong_profile_or_endpoint_override_refused_before_credential_read(self):
        profile = self.home / 'profile.toml'
        profile.write_text('decider = "wrong"\ndry_run = true\n')
        profile.chmod(0o600)

        async def open_session():
            async with freefall_inspection.protected_inspection(self.root, self.grant, profile, self.old):
                self.fail('invalid profile accepted')

        with patch.object(freefall_inspection, 'read_credential') as read:
            with self.assertRaises(inspection.InspectionError):
                asyncio.run(open_session())
            read.assert_not_called()
            profile.write_text(f'decider = "{freefall_inspection._SPEC}"\ndry_run = true\n')
            with patch.dict(os.environ, {'FREEFALL_OPENAI_COMPATIBLE_BASE_URL': 'http://example.invalid'}):
                with self.assertRaises(inspection.InspectionError):
                    asyncio.run(open_session())
            read.assert_not_called()

    def test_resolved_profile_override_refused_before_credential_read(self):
        profile = self.home / 'profile.toml'
        profile.write_text(f'decider = "{freefall_inspection._SPEC}"\ndry_run = true\n')
        profile.chmod(0o600)
        fake_package = ModuleType('freefall')
        fake_package.__path__ = []
        fake_config = ModuleType('freefall.config')
        fake_config.load_config = lambda path: SimpleNamespace(decider='wrong', dry_run=True)

        async def open_session():
            async with freefall_inspection.protected_inspection(self.root, self.grant, profile, self.old):
                self.fail('overridden profile accepted')

        with patch.dict(sys.modules, {'freefall': fake_package, 'freefall.config': fake_config}), \
             patch.dict(os.environ, {'FREEFALL_OPENAI_COMPATIBLE_BASE_URL': ''}), \
             patch.object(freefall_inspection, 'read_credential') as read:
            with self.assertRaises(inspection.InspectionError):
                asyncio.run(open_session())
            read.assert_not_called()
