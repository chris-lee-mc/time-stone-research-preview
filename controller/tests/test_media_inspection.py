import hashlib
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from time_stone_preview import inspection, media_inspection as media


class MediaInspectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if os.name != 'posix' or not hasattr(sqlite3.Connection, 'deserialize'):
            raise unittest.SkipTest('inspection authority requires POSIX and SQLite deserialize')
        try:
            for tool in ('ffmpeg', 'ffprobe'):
                subprocess.run([media._tool(tool), '-version'], check=True, stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, timeout=10)
        except (ValueError, OSError, subprocess.SubprocessError):
            raise unittest.SkipTest('working host-configured media tools unavailable')

    def setUp(self):
        self.work = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.video, self.srt, self.contract = (self.work / n for n in ('video.mp4', 'caption.srt', 'contract.json'))
        media.make_wide_sidecar_fixture(self.video, self.srt, self.contract)
        self.root = self.work / 'authority'
        inspection.initialize_authority(self.root)
        self.grant = self.issue()
        self.service = inspection.InspectionService(self.root, 'hermes')

    def issue(self):
        return inspection.issue_wide_sidecar_grant(self.root, self.video, self.srt, self.contract,
                    origin='freefall', receiver='hermes')['grant_id']

    def state(self):
        with sqlite3.connect(self.root / 'grants.sqlite3') as conn:
            return conn.execute('SELECT state, receipt FROM grants WHERE grant_id=?', (self.grant,)).fetchone()

    def contents(self):
        return {p.relative_to(self.work): p.read_bytes() for p in self.work.rglob('*') if p.is_file()}

    def test_passive_and_wrong_receiver(self):
        before = self.contents()
        self.assertEqual(self.service.verify(self.grant)['status'], 'verified')
        self.assertEqual(self.service.plan_resume(self.grant)['status'], 'would_inspect')
        self.assertEqual(inspection.InspectionService(self.root, 'freefall').verify(self.grant)['reason'], 'receiver_mismatch')
        self.assertEqual(self.state(), ('issued', None))
        self.assertEqual(self.contents(), before)

    def test_actual_inspection_and_replay(self):
        before = self.contents()
        result = inspection.inspect_grant(self.root, 'hermes', self.grant)
        self.assertEqual(result['status'], 'inspected')
        self.assertEqual(result['receipt']['artifact_sha256'], hashlib.sha256(self.video.read_bytes()).hexdigest())
        self.assertEqual(inspection.inspect_grant(self.root, 'hermes', self.grant)['reason'], 'grant_consumed')
        self.assertEqual(self.service.plan_resume(self.grant)['reason'], 'grant_consumed')
        after = self.contents()
        self.assertEqual({k: v for k, v in before.items() if k.name != 'grants.sqlite3'},
                         {k: v for k, v in after.items() if k.name != 'grants.sqlite3'})

    def test_tampered_or_missing_snapshots_fail_without_writes(self):
        for name in ('delivery.mp4', 'captions.srt', 'contract.json', 'manifest.json'):
            with self.subTest(name=name):
                grant = self.issue()
                path = self.root / 'grants' / grant / name
                path.write_bytes(b'tampered')
                before = self.contents()
                self.assertEqual(self.service.plan_resume(grant)['status'], 'refused')
                self.assertEqual(self.contents(), before)
        (self.root / 'grants' / self.grant / 'captions.srt').unlink()
        self.assertEqual(self.service.verify(self.grant)['status'], 'refused')

    def test_bad_inputs_and_unavailable_tool_fail_closed(self):
        self.srt.write_text('wrong')
        with self.assertRaises(inspection.InspectionError):
            self.issue()
        with patch.dict(os.environ, {'TIME_STONE_FFMPEG': '/nonexistent/ffmpeg'}):
            self.assertEqual(self.service.verify(self.grant)['status'], 'refused')
        self.assertEqual(self.state(), ('issued', None))

    def test_malformed_video_fails_enrollment(self):
        self.video.write_bytes(b'not a video')
        with self.assertRaises(inspection.InspectionError):
            self.issue()

    def test_all_frames_and_caption_contract(self):
        raw = self.video.read_bytes()
        with self.assertRaises(ValueError):
            media.verify_media(raw, b'wrong', self.contract.read_bytes())
        with self.assertRaises(ValueError):
            media.verify_media(raw, self.srt.read_bytes(), b'{"contract":"tall_sidecar"}\n')
        with patch.object(media, '_run', side_effect=[b'{"streams":[{"codec_type":"video","codec_name":"mpeg4","width":160,"height":90,"r_frame_rate":"5/1","nb_frames":"5"}],"format":{"duration":"1"}}', bytes(media._FRAME_BYTES * 4)]):
            with self.assertRaises(ValueError):
                media.verify_media(raw, self.srt.read_bytes(), self.contract.read_bytes())

    def test_native_negatives_reach_the_semantic_verifier(self):
        def render(name, filter_spec, audio=False):
            output = self.work / f'{name}.mp4'
            extra = ['-f', 'lavfi', '-i', 'sine=frequency=220:duration=1', '-c:a', 'aac'] if audio else ['-an']
            media._run('ffmpeg', ['-v', 'error', '-f', 'lavfi', '-i', filter_spec, *extra,
                                  '-c:v', 'mpeg4', '-movflags', '+faststart', str(output)])
            return output

        for name, spec, audio, error in (
            ('other_color', 'color=red:s=160x90:r=5:d=1', False, 'decoded frames'),
            ('extra_stream', 'color=0x245b82:s=160x90:r=5:d=1', True, 'unsupported video'),
            ('wrong_dimensions', 'color=0x245b82:s=160x96:r=5:d=1', False, 'unsupported video'),
        ):
            with self.subTest(name=name):
                data = render(name, spec, audio).read_bytes()
                with self.assertRaisesRegex(ValueError, error):
                    media.verify_media(data, media.SRT, media.CONTRACT)
