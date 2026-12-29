"""Run release-mode default-off and read-only probes without a model."""
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def check(bin_dir):
    with TemporaryDirectory() as folder:
        workspace = Path(folder) / 'uninitialized'
        doc = bin_dir / 'time-stone-document'
        for flags in ([], ['--layout-fixture'], ['--approved-layout-fixture'], ['--enable-execution']):
            process = subprocess.run([doc, '--workspace', workspace, *flags], input=b'{"command":"observe"}',
                                     capture_output=True, timeout=10)
            assert process.returncode and not workspace.exists()
        route = {'command': 'route', 'observed': {'receiver': 'hermes', 'phase': 'terminal', 'revision': 'a' * 64,
                 'remaining': 0, 'offered': ['done'], 'checkpoints': [], 'block': None, 'approved': None,
                 'read_available': False, 'missing_restores': [], 'candidate_current': False,
                 'export_ready': False, 'verified_receipt': True}}
        router = bin_dir / 'time-stone-host-router'
        for flags in ([], ['--enable-host-first'], ['--dry-run'], ['--enable-host-first', '--dry-run']):
            process = subprocess.run([router, *flags], input=json.dumps(route).encode(), capture_output=True, timeout=10)
            expected = len(flags) == 2
            assert (process.returncode == 0) == expected and json.loads(process.stdout)['ok'] == expected
            if expected:
                assert json.loads(process.stdout)['result']['route']['actions'] == ['done']
        for role in ('freefall', 'hermes'):
            subprocess.run([bin_dir / 'time-stone-preview', '--adapter', role, '--scenario', 'all'],
                           check=True, stdout=subprocess.DEVNULL, timeout=30)
        print('Release executables passed default-off, explicit dry-run, and both read-only demo profiles.')


if __name__ == '__main__':
    check(Path(sys.argv[1]).resolve())
