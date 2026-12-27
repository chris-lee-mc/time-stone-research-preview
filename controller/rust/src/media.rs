//! The bounded silent-video contract for host-enrolled byte snapshots.

use crate::{Error, Result};
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub const CAPTIONS: &[u8] = b"1\n00:00:00,000 --> 00:00:01,000\nHello world\n";
pub const CONTRACT: &[u8] = br#"{"contract": "wide_sidecar"}"#;
const FRAME_BYTES: usize = 160 * 90 * 3;
const MAX_VIDEO_BYTES: usize = 256 * 1024;
const MAX_PROBE_BYTES: usize = 65536;
const RGB: [u8; 3] = [36, 91, 130];

fn run(
    name: &str,
    args: &[&str],
    input: &[u8],
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let path = std::env::var_os(format!("TIME_STONE_{}", name.to_ascii_uppercase()))
        .unwrap_or_else(|| format!("/usr/local/bin/{name}").into());
    let path = Path::new(&path);
    if !path.is_absolute() || !path.is_file() {
        return Err(Error("configured media tool unavailable"));
    }
    let mut command = Command::new(path);
    command.args(args).env_clear();
    crate::process::capture(&mut command, input, limit, deadline)
        .map_err(|_| Error("media tool failed"))
}

pub fn verify(video: &[u8], captions: &[u8], contract: &[u8]) -> Result<()> {
    verify_until(
        video,
        captions,
        contract,
        Instant::now() + crate::authority::ADVISORY_TIMEOUT,
    )
}

pub(crate) fn verify_until(
    video: &[u8],
    captions: &[u8],
    contract: &[u8],
    deadline: Instant,
) -> Result<()> {
    if video.is_empty()
        || video.len() > MAX_VIDEO_BYTES
        || captions != CAPTIONS
        || contract != CONTRACT
    {
        return Err(Error("media contract mismatch"));
    }
    let probe = run(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,r_frame_rate,nb_frames,duration:format=duration",
            "-of",
            "json",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mov",
            "-i",
            "pipe:0",
        ],
        video,
        MAX_PROBE_BYTES,
        deadline,
    )?;
    let probe: Value = serde_json::from_slice(&probe)?;
    let streams = probe["streams"]
        .as_array()
        .filter(|rows| rows.len() == 1)
        .ok_or(Error("unsupported video"))?;
    let stream = &streams[0];
    let duration = &probe["format"]["duration"];
    let duration = duration
        .as_f64()
        .or_else(|| duration.as_str()?.parse::<f64>().ok());
    if stream["codec_type"] != "video"
        || stream["codec_name"] != "mpeg4"
        || stream["width"] != 160
        || stream["height"] != 90
        || stream["r_frame_rate"] != "5/1"
        || stream["nb_frames"] != "5"
        || !duration.is_some_and(|value| (0.8..=1.2).contains(&value))
    {
        return Err(Error("unsupported video"));
    }
    let pixels = run(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-xerror",
            "-nostdin",
            "-max_pixels",
            "92160",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mov",
            "-i",
            "pipe:0",
            "-map",
            "0:v:0",
            "-frames:v",
            "6",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ],
        video,
        6 * FRAME_BYTES,
        deadline,
    )?;
    if pixels.len() != 5 * FRAME_BYTES {
        return Err(Error("incorrect decoded frame count"));
    }
    if pixels
        .iter()
        .enumerate()
        .any(|(index, byte)| byte.abs_diff(RGB[index % 3]) > 6)
    {
        return Err(Error("decoded frames do not match the fixture"));
    }
    Ok(())
}

pub fn make_fixture([video, captions, contract]: [&Path; 3]) -> Result<()> {
    fn destination(path: &Path) -> Result<std::path::PathBuf> {
        let path = std::path::absolute(path)?;
        let parent = path
            .parent()
            .ok_or(Error("invalid fixture path"))?
            .canonicalize()?;
        let name = path.file_name().ok_or(Error("invalid fixture path"))?;
        let destination = parent.join(name);
        match destination.symlink_metadata() {
            Ok(_) => Err(Error("fixture destinations must be distinct and absent")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(destination),
            Err(error) => Err(error.into()),
        }
    }

    let video = destination(video)?;
    let captions = destination(captions)?;
    let contract = destination(contract)?;
    if video == captions || video == contract || captions == contract {
        return Err(Error("fixture destinations must be distinct and absent"));
    }
    let output = format!(
        "file:{}",
        video.to_str().ok_or(Error("invalid fixture path"))?
    );
    run(
        "ffmpeg",
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "color=c=0x245b82:s=160x90:r=5:d=1",
            "-an",
            "-c:v",
            "mpeg4",
            "-q:v",
            "3",
            "-movflags",
            "+faststart",
            "-protocol_whitelist",
            "file",
            &output,
        ],
        b"",
        0,
        Instant::now() + Duration::from_secs(20),
    )?;
    std::fs::File::create_new(captions)?.write_all(CAPTIONS)?;
    std::fs::File::create_new(contract)?.write_all(CONTRACT)?;
    Ok(())
}
