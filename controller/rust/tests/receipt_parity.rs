#![forbid(unsafe_code)]
#![cfg(unix)]

// Set TIME_STONE_REFERENCE_PYTHON to an interpreter with the rc5 controller
// installed or on PYTHONPATH to qualify persisted receipts against rc5.

use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;
use time_stone_controller::authority::{self, Inspection, LocalInspection, Operation};

const REFERENCE: &str = r#"
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import sys
from time_stone_preview.inspection import InspectionService, inspect_grant
from time_stone_preview.inspection_cli import seed_demo, seed_media_demo

direction, path, fixture, grant = sys.argv[1:]
root = Path(path)
if direction == 'read':
    report = None
else:
    seed = seed_media_demo if fixture == 'media' else seed_demo
    grant = seed(root, 'hermes')['grant_id']
    report = inspect_grant(root, 'hermes', grant)
with closing(sqlite3.connect(root / 'grants.sqlite3')) as registry:
    state, encoded = registry.execute(
        'SELECT state, receipt FROM grants WHERE grant_id=?', (grant,)
    ).fetchone()
    receipt = json.loads(encoded)
    canonical = json.dumps(receipt, sort_keys=True, separators=(',', ':'), ensure_ascii=True)
    assert encoded == canonical
    if report:
        assert receipt == report['receipt']
        assert hashlib.sha256(encoded.encode()).hexdigest() == report['receipt_sha256']
replay = InspectionService(root, 'hermes').verify(grant)
print(json.dumps({'grant_id': grant, 'state': state, 'canonical': canonical, 'receipt': receipt,
                  'sha256': hashlib.sha256(encoded.encode()).hexdigest(), 'replay': replay}))
"#;

fn python(python: &Path, direction: &str, root: &Path, fixture: &str, grant: &str) -> Value {
    let output = Command::new(python)
        .args(["-B", "-c", REFERENCE, direction])
        .arg(root)
        .args([fixture, grant])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn both_reference_and_native_hosts_read_canonical_receipts_from_the_same_registry() {
    let Some(python_bin) = std::env::var_os("TIME_STONE_REFERENCE_PYTHON") else {
        eprintln!("receipt parity requires TIME_STONE_REFERENCE_PYTHON");
        return;
    };
    let python_bin = Path::new(&python_bin);
    let temporary = tempfile::tempdir().unwrap();
    let work = temporary.path().canonicalize().unwrap();
    for fixture in ["sqlite", "media"] {
        let rust_root = work.join(format!("rust-{fixture}"));
        let grant = match fixture {
            "media" => authority::seed_media_demo(&rust_root, "hermes"),
            _ => authority::seed_demo(&rust_root, "hermes"),
        }
        .unwrap();
        let id = grant["grant_id"].as_str().unwrap();
        let native = authority::consume(&rust_root, "hermes", id, "inspect").unwrap();
        let reference = python(python_bin, "read", &rust_root, fixture, id);
        assert_eq!(reference["state"], "inspected");
        assert_eq!(reference["receipt"], native["receipt"]);
        assert_eq!(reference["sha256"], native["receipt_sha256"]);
        assert_eq!(
            reference["replay"],
            authority::consume(&rust_root, "hermes", id, "inspect").unwrap()
        );

        let python_root = work.join(format!("python-{fixture}"));
        let reference = python(python_bin, "consume", &python_root, fixture, "");
        let id = reference["grant_id"].as_str().unwrap();
        let database = Connection::open(python_root.join("grants.sqlite3")).unwrap();
        let (state, stored): (String, String) = database
            .query_row(
                "SELECT state, receipt FROM grants WHERE grant_id=?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, reference["state"]);
        assert_eq!(stored, reference["canonical"]);
        assert_eq!(stored, reference["receipt"].to_string());
        assert_eq!(
            format!("{:x}", Sha256::digest(stored.as_bytes())),
            reference["sha256"]
        );
        let native = LocalInspection::new(&python_root, "hermes", None).unwrap();
        assert_eq!(native.inspect(Operation::Verify, id), reference["replay"]);
        assert_eq!(
            authority::consume(&python_root, "hermes", id, "inspect").unwrap(),
            reference["replay"]
        );
    }
}
