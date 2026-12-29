#![forbid(unsafe_code)]
#![cfg(unix)]

use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use time_stone_controller::authority::{self, Inspection, LocalInspection, Mode, Operation};
use time_stone_controller::{enrollment, media};

fn tools() -> Option<(PathBuf, PathBuf)> {
    let ffmpeg = std::env::var_os("TIME_STONE_FFMPEG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/local/bin/ffmpeg"));
    let ffprobe = std::env::var_os("TIME_STONE_FFPROBE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/local/bin/ffprobe"));
    for tool in [&ffmpeg, &ffprobe] {
        let available = Command::new(tool)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !available {
            eprintln!("media fixture test requires executable FFmpeg and FFprobe");
            return None;
        }
    }
    Some((ffmpeg, ffprobe))
}

#[test]
fn media_fixture_paths_and_subprocess_environment_remain_local() {
    if tools().is_none() {
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let video = home.join("-video:sample.mp4");
    let captions = home.join("captions.srt");
    let contract = home.join("contract.json");
    media::make_fixture([&video, &captions, &contract]).unwrap();
    media::verify(
        &std::fs::read(video).unwrap(),
        &std::fs::read(captions).unwrap(),
        &std::fs::read(contract).unwrap(),
    )
    .unwrap();

    let root = home.join("authority");
    let run = Command::new(env!("CARGO_BIN_EXE_time-stone-inspection"))
        .current_dir(&home)
        .env("FFREPORT", "file=unexpected.log:level=32")
        .arg("--authority-dir")
        .arg(&root)
        .args(["seed-media-demo", "--receiver", "hermes"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(!home.join("unexpected.log").exists());
    assert_eq!(
        authority::authority_mode(&root).unwrap(),
        authority::Mode::Local
    );
}

#[test]
fn changed_and_missing_media_snapshots_withhold_plan_without_changing_registry() {
    if tools().is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("authority");
    for (filename, remove) in [
        ("delivery.mp4", false),
        ("captions.srt", false),
        ("contract.json", false),
        ("manifest.json", false),
        ("captions.srt", true),
    ] {
        let grant = authority::seed_media_demo(&root, "hermes").unwrap();
        let id = grant["grant_id"].as_str().unwrap();
        let inspection = LocalInspection::new(&root, "hermes", None).unwrap();
        let file = root.join("grants").join(id).join(filename);
        if remove {
            std::fs::remove_file(&file).unwrap();
        } else {
            std::fs::write(&file, b"changed").unwrap();
        }
        let db = root.join("grants.sqlite3");
        let before = std::fs::read(&db).unwrap();
        assert_eq!(
            inspection.inspect(Operation::PlanResume, id),
            json!({"status": "refused", "reason": "invalid_or_unavailable", "grant_id": id,
                   "dry_run": true, "executed": false}),
            "{filename}, removed={remove}",
        );
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }
}

fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

fn mcp_verify(
    root: &Path,
    credential: &Path,
    grant: &str,
    home: &Path,
    [probe, encoder]: [&Path; 2],
) -> std::process::Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_time-stone-verify-mcp"))
        .args(["--authority-dir"])
        .arg(root)
        .args(["--credential-file"])
        .arg(credential)
        .current_dir(home)
        .env("TIME_STONE_FFPROBE", probe)
        .env("TIME_STONE_FFMPEG", encoder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "verify", "arguments": {"grant_id": grant}},
        })
    )
    .unwrap();
    child
}

fn mcp_outcome(child: std::process::Child) -> Value {
    let response = child.wait_with_output().unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    let response: Value = serde_json::from_slice(&response.stdout).unwrap();
    assert_eq!(response["result"]["isError"], false);
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn revocation_waits_for_managed_read_snapshot_to_complete() {
    let Some((encoder, probe)) = tools() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().canonicalize().unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = home.join("authority");
    authority::initialize(&root, Mode::Managed).unwrap();
    let grant = authority::seed_media_demo(&root, "hermes").unwrap();
    let id = grant["grant_id"].as_str().unwrap();
    let path = home.join("credential");
    enrollment::provision(&root, id, &path, Some("fixture-hermes")).unwrap();

    let wrapper = home.join("probe");
    symlink(probe, home.join("actual-ffprobe")).unwrap();
    std::fs::write(&wrapper, b"#!/bin/sh\n: > read-started\nwhile [ ! -f release-read ]; do /bin/sleep 0.01; done\nexec ./actual-ffprobe \"$@\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let reader = mcp_verify(&root, &path, id, &home, [&wrapper, &encoder]);
    let started = wait_until(|| home.join("read-started").exists());
    let (result, waited) = std::thread::scope(|scope| {
        let writer = scope.spawn(|| enrollment::revoke(&root, id, Mode::Managed));
        let waited =
            wait_until(|| root.join("grants.sqlite3-journal").exists()) && !writer.is_finished();
        std::fs::write(home.join("release-read"), b"").unwrap();
        let result = mcp_outcome(reader);
        writer.join().unwrap().unwrap();
        (result, waited)
    });
    assert!(
        started,
        "semantic verifier did not reach the controlled probe"
    );
    assert!(waited, "revocation did not wait at its journaled write");
    assert_eq!(result["status"], "verified");
    let after = mcp_outcome(mcp_verify(&root, &path, id, &home, [&wrapper, &encoder]));
    assert_eq!(after["reason"], "enrollment_required");
}

#[test]
fn probe_and_decode_share_one_advisory_deadline() {
    let Some((encoder, probe)) = tools() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().canonicalize().unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = home.join("authority");
    authority::initialize(&root, Mode::Managed).unwrap();
    let grant = authority::seed_media_demo(&root, "hermes").unwrap();
    let id = grant["grant_id"].as_str().unwrap();
    let credential = home.join("credential");
    enrollment::provision(&root, id, &credential, Some("fixture-hermes")).unwrap();

    let probe_wrapper = home.join("probe");
    let encoder_wrapper = home.join("encoder");
    symlink(probe, home.join("actual-ffprobe")).unwrap();
    symlink(encoder, home.join("actual-ffmpeg")).unwrap();
    std::fs::write(
        &probe_wrapper,
        b"#!/bin/sh\n/bin/sleep 2\nexec ./actual-ffprobe \"$@\"\n",
    )
    .unwrap();
    std::fs::write(
        &encoder_wrapper,
        b"#!/bin/sh\n: > decoder-started\n/bin/sleep 6\nexec ./actual-ffmpeg \"$@\"\n",
    )
    .unwrap();
    for tool in [&probe_wrapper, &encoder_wrapper] {
        std::fs::set_permissions(tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    let db = root.join("grants.sqlite3");
    let before = std::fs::read(&db).unwrap();
    let started = Instant::now();
    let report = mcp_outcome(mcp_verify(
        &root,
        &credential,
        id,
        &home,
        [&probe_wrapper, &encoder_wrapper],
    ));
    assert!(home.join("decoder-started").exists());
    assert!(
        started.elapsed() < Duration::from_millis(5500),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(report["reason"], "invalid_or_unavailable");
    assert_eq!(std::fs::read(db).unwrap(), before);
    enrollment::revoke(&root, id, Mode::Managed).unwrap();
}
