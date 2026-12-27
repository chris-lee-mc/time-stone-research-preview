#![forbid(unsafe_code)]
#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use time_stone_controller::authority::{self, Mode};

#[test]
fn remote_only_authority_refuses_local_mcp_and_decider_before_startup() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap().join("authority");
    authority::initialize(&root, Mode::Remote).unwrap();
    let grant = authority::seed_demo(&root, "freefall").unwrap();
    let id = grant["grant_id"].as_str().unwrap();
    for name in [
        env!("CARGO_BIN_EXE_time-stone-verify-mcp"),
        env!("CARGO_BIN_EXE_time-stone-verify-decider"),
    ] {
        let mut command = Command::new(name);
        command.arg("--authority-dir").arg(&root);
        if name.ends_with("decider") {
            command.args(["--grant-id", id, "--dry-run"]);
        }
        let mut process = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while process.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if process.try_wait().unwrap().is_none() {
            process.kill().unwrap();
        }
        let output = process.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("remote-only authority requires the mTLS broker")
        );
    }
}
