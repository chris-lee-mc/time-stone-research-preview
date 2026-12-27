"""Narrow host-enrolled silent video contract; executable configuration is host-owned.

Only trusted hosts may enroll input for native parsing. Public verification can
parse only bytes whose complete digests match an enrolled private snapshot.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess

SRT = b'1\n00:00:00,000 --> 00:00:01,000\nHello world\n'
CONTRACT = b'{"contract": "wide_sidecar"}'
_TIMEOUT = 20
_FRAME_BYTES = 160 * 90 * 3
_MAX_VIDEO_BYTES = 256 * 1024
_MAX_PADDED_PIXELS = 320 * 288
_FIXTURE_RGB = (36, 91, 130)


def _tool(name: str) -> str:
    path = os.environ.get('TIME_STONE_' + name.upper(), '/usr/local/bin/' + name)
    if not os.path.isabs(path) or not os.path.isfile(path) or not os.access(path, os.X_OK):
        raise ValueError('configured media tool unavailable')
    return path


def _run(name: str, args: list[str], data: bytes = b'') -> bytes:
    try:
        result = subprocess.run([_tool(name), *args], input=data, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, timeout=_TIMEOUT, check=True)
    except (OSError, subprocess.SubprocessError) as exc:
        raise ValueError('media tool failed') from exc
    return result.stdout


def verify_media(video: bytes, srt: bytes, contract: bytes) -> None:
    if not video or len(video) > _MAX_VIDEO_BYTES or srt != SRT or contract != CONTRACT:
        raise ValueError('media contract mismatch')
    # Inputs come from private byte snapshots, never a client-selected path.
    probe = json.loads(_run('ffprobe', ['-v', 'error', '-show_entries',
        'stream=codec_type,codec_name,width,height,r_frame_rate,nb_frames,duration:format=duration',
        '-of', 'json', '-protocol_whitelist', 'pipe', '-f', 'mov', '-i', 'pipe:0'], video))
    streams = probe['streams']
    if (len(streams) != 1 or streams[0].get('codec_type') != 'video'
            or streams[0].get('codec_name') != 'mpeg4'
            or (streams[0].get('width'), streams[0].get('height')) != (160, 90)
            or streams[0].get('r_frame_rate') != '5/1'
            or streams[0].get('nb_frames') != '5'
            or not .8 <= float(probe['format']['duration']) <= 1.2):
        raise ValueError('unsupported video')
    # FFmpeg's x86_64 MPEG-4 decoder requests a 320x280 padded buffer for
    # this picture. Keep a fixed allocation cap after the exact 160x90 stream
    # check. The raw output still has to match the exact five-frame contract.
    pixels = _run('ffmpeg', ['-v', 'error', '-xerror', '-nostdin', '-max_pixels', str(_MAX_PADDED_PIXELS), '-protocol_whitelist', 'pipe', '-f', 'mov', '-i', 'pipe:0', '-map', '0:v:0',
        '-frames:v', '6', '-f', 'rawvideo', '-pix_fmt', 'rgb24', 'pipe:1'], video)
    if len(pixels) != 5 * _FRAME_BYTES:
        raise ValueError('incorrect decoded frame count')
    # This fixture is a solid blue source. Check every decoded pixel with a
    # small RGB conversion tolerance so an unexpected overlay cannot qualify.
    for index, expected in enumerate(_FIXTURE_RGB):
        channel = pixels[index::3]
        if min(channel) < expected - 6 or max(channel) > expected + 6:
            raise ValueError('decoded frames do not match the fixture')


def make_wide_sidecar_fixture(video: Path, srt: Path, contract: Path) -> None:
    """Trusted host test helper. Call only with disposable output paths."""
    video, srt, contract = map(Path, (video, srt, contract))
    if len({video.absolute(), srt.absolute(), contract.absolute()}) != 3 or any(p.exists() for p in (video, srt, contract)):
        raise ValueError('fixture destinations must be distinct and absent')
    _run('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-n', '-f', 'lavfi', '-i',
        'color=c=0x245b82:s=160x90:r=5:d=1', '-an', '-c:v', 'mpeg4', '-q:v', '3',
        '-movflags', '+faststart', str(video)])
    srt.write_bytes(SRT)
    contract.write_bytes(CONTRACT)
