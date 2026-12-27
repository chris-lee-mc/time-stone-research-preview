#![forbid(unsafe_code)]
#![cfg(unix)]

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use time_stone_controller::authority::{self, Inspection, LocalInspection, Mode, Operation};
use time_stone_controller::enrollment;

fn fixture() -> (tempfile::TempDir, PathBuf, String) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().canonicalize().unwrap().join("authority");
    let grant = authority::seed_demo(&root, "freefall").unwrap();
    let id = grant["grant_id"].as_str().unwrap().to_owned();
    (work, root, id)
}

#[test]
fn plan_does_not_consume_and_concurrent_hosts_record_one_receipt() {
    let (_work, root, id) = fixture();
    let read = LocalInspection::new(&root, "freefall", None).unwrap();
    let planned = read.inspect(Operation::PlanResume, &id);
    assert_eq!(planned["status"], "would_inspect");
    assert_eq!(planned["executed"], false);

    let simultaneous = Arc::new(Barrier::new(8));
    let attempts = (0..8)
        .map(|_| {
            let simultaneous = simultaneous.clone();
            let root = root.clone();
            let id = id.clone();
            std::thread::spawn(move || {
                simultaneous.wait();
                authority::consume(&root, "freefall", &id, "inspect").unwrap()
            })
        })
        .collect::<Vec<_>>();
    let inspected = attempts
        .into_iter()
        .map(|attempt| attempt.join().unwrap())
        .filter(|value| value["status"] == "inspected")
        .collect::<Vec<_>>();
    assert_eq!(inspected.len(), 1);
    let consumed = read.inspect(Operation::Verify, &id);
    assert_eq!(consumed["reason"], "grant_consumed");
    assert_eq!(consumed["state"], "inspected");
    assert_eq!(
        authority::consume(&root, "freefall", &id, "inspect").unwrap(),
        consumed
    );

    let registry = Connection::open(root.join("grants.sqlite3")).unwrap();
    let stored: String = registry
        .query_row(
            "SELECT receipt FROM grants WHERE grant_id=?",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&stored).unwrap(),
        inspected[0]["receipt"]
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(stored.as_bytes())),
        inspected[0]["receipt_sha256"]
    );
}

#[test]
fn semantic_failure_after_valid_pins_leaves_claim_spent() {
    let (_work, root, id) = fixture();
    let bundle = root.join("grants").join(&id);
    let manifest_path = bundle.join("manifest.json");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest["expected_rows"][0][1] = json!("different row");
    let encoded = manifest.to_string() + "\n";
    std::fs::write(&manifest_path, &encoded).unwrap();
    let registry = Connection::open(root.join("grants.sqlite3")).unwrap();
    registry
        .execute(
            "UPDATE grants SET manifest_sha256=? WHERE grant_id=?",
            params![format!("{:x}", Sha256::digest(encoded.as_bytes())), id],
        )
        .unwrap();
    drop(registry);

    let read = LocalInspection::new(&root, "freefall", None).unwrap();
    assert_eq!(
        read.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    assert!(authority::consume(&root, "freefall", &id, "execute").is_err());
    assert!(authority::consume(&root, "freefall", &id, "inspect").is_err());
    let consumed = read.inspect(Operation::Verify, &id);
    assert_eq!(consumed["reason"], "grant_consumed");
    assert_eq!(consumed["state"], "claimed");
    let registry = Connection::open(root.join("grants.sqlite3")).unwrap();
    let (attempt, receipt): (String, Option<String>) = registry
        .query_row(
            "SELECT attempt_id, receipt FROM grants WHERE grant_id=?",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(authority::valid_id(&attempt));
    assert!(receipt.is_none());
}

#[test]
fn failed_replacement_preserves_active_credential_and_revoked_history() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().canonicalize().unwrap().join("authority");
    authority::initialize(&root, Mode::Managed).unwrap();
    let first = authority::seed_demo(&root, "hermes").unwrap();
    let second = authority::seed_demo(&root, "freefall").unwrap();
    let first = first["grant_id"].as_str().unwrap();
    let second = second["grant_id"].as_str().unwrap();
    let a = format!("ts1_{}", "a".repeat(43));
    let b = format!("ts1_{}", "b".repeat(43));
    enrollment::enroll(&root, first, "host-a", &a).unwrap();
    enrollment::enroll(&root, second, "host-b", &b).unwrap();
    assert!(enrollment::rotate(&root, first, &b).is_err());
    let verifier = LocalInspection::new(&root, "hermes", Some(a.clone())).unwrap();
    assert_eq!(
        verifier.inspect(Operation::Verify, first)["status"],
        "verified"
    );
    enrollment::revoke(&root, first, Mode::Managed).unwrap();
    enrollment::revoke(&root, first, Mode::Managed).unwrap();
    assert_eq!(
        verifier.inspect(Operation::Verify, first)["reason"],
        "enrollment_required"
    );
    assert!(enrollment::enroll(&root, first, "host-a", &a).is_err());
}

#[test]
fn read_only_verifier_refuses_sidecars_and_wal_headers_without_creating_files() {
    let (_work, root, id) = fixture();
    let path = root.join("grants.sqlite3");
    let sidecar = root.join("grants.sqlite3-wal");
    let read = LocalInspection::new(&root, "freefall", None).unwrap();
    std::fs::write(&sidecar, b"untrusted sidecar").unwrap();
    assert_eq!(
        read.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    std::fs::remove_file(&sidecar).unwrap();

    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch("PRAGMA journal_mode=WAL;")
        .unwrap();
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(&before[18..20], &[2, 2]);
    assert!(!sidecar.exists());
    assert_eq!(
        read.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    assert!(!sidecar.exists());
    assert!(!root.join("grants.sqlite3-shm").exists());
    assert_eq!(before, std::fs::read(&path).unwrap());
}

#[test]
fn incompatible_host_operations_leave_authority_and_journal_unchanged() {
    let work = tempfile::tempdir().unwrap();
    let base = work.path().canonicalize().unwrap();
    for (mode, reason) in [
        (Mode::Managed, "enrollment_required"),
        (Mode::Remote, "remote_identity_required"),
    ] {
        let root = base.join(format!("{mode:?}"));
        authority::initialize(&root, mode).unwrap();
        let grant = authority::seed_demo(&root, "freefall").unwrap();
        let id = grant["grant_id"].as_str().unwrap();
        let db = root.join("grants.sqlite3");
        let before = std::fs::read(&db).unwrap();
        assert_eq!(
            authority::consume(&root, "freefall", id, "inspect").unwrap()["reason"],
            reason
        );

        let journal = root.join("grants.sqlite3-journal");
        let marker = b"operator-owned recovery fixture";
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&journal)
            .unwrap()
            .write_all(marker)
            .unwrap();
        let wrong = if mode == Mode::Managed {
            Mode::Remote
        } else {
            Mode::Managed
        };
        assert!(enrollment::revoke(&root, id, Mode::Local).is_err());
        assert!(enrollment::revoke(&root, id, wrong).is_err());
        assert!(enrollment::recover(&root, wrong).is_err());
        assert_eq!(std::fs::read(db).unwrap(), before);
        assert_eq!(std::fs::read(journal).unwrap(), marker);
    }
}

#[test]
fn authority_requires_private_single_link_files_and_private_directories() {
    use std::os::unix::fs::PermissionsExt;
    let (work, root, id) = fixture();
    let read = LocalInspection::new(&root, "freefall", None).unwrap();
    let artifact = root.join("grants").join(&id).join("artifact.sqlite3");
    let linked = work.path().join("linked");
    std::fs::hard_link(&artifact, &linked).unwrap();
    assert_eq!(
        read.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    std::fs::remove_file(linked).unwrap();
    std::fs::set_permissions(&artifact, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(
        read.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    std::fs::set_permissions(&artifact, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(
        read.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(read.inspect(Operation::Verify, &id)["status"], "verified");
}

#[test]
fn seed_validates_receiver_before_creating_a_fixture() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().canonicalize().unwrap().join("authority");
    assert!(authority::seed_demo(&root, "invalid").is_err());
    assert!(authority::seed_media_demo(&root, "invalid").is_err());
    assert!(!root.exists());
}

#[test]
fn issuance_bounds_the_cumulative_canonical_manifest_before_reading_the_source() {
    let (_work, root, id) = fixture();
    let values = (0..200)
        .map(|id| json!([id, "🌙".repeat(8192)]))
        .collect::<Vec<_>>();
    let missing_source = root.join("missing.sqlite3");
    let error =
        authority::issue_sqlite(&root, &missing_source, "hermes", "freefall", json!(values))
            .unwrap_err();
    assert_eq!(
        error.to_string(),
        "manifest exceeds the verification size limit"
    );
    assert_eq!(std::fs::read_dir(root.join("grants")).unwrap().count(), 1);
    assert_eq!(
        LocalInspection::new(&root, "freefall", None)
            .unwrap()
            .inspect(Operation::Verify, &id)["status"],
        "verified"
    );
}

#[test]
fn failed_receipt_commit_keeps_the_claim_durable_and_unreplayable() {
    let (_work, root, id) = fixture();
    let registry_path = root.join("grants.sqlite3");
    let registry = Connection::open(&registry_path).unwrap();
    registry
        .execute_batch(
            "CREATE TABLE fixture_receipt_parent (id INTEGER PRIMARY KEY);
         CREATE TABLE fixture_receipt_validation (
             id INTEGER REFERENCES fixture_receipt_parent(id) DEFERRABLE INITIALLY DEFERRED
         );
         CREATE TRIGGER reject_receipt AFTER UPDATE OF receipt ON grants
         BEGIN INSERT INTO fixture_receipt_validation VALUES (1); END",
        )
        .unwrap();
    drop(registry);

    let inspection = LocalInspection::new(&root, "freefall", None).unwrap();
    assert_eq!(
        inspection.inspect(Operation::Verify, &id)["status"],
        "verified"
    );
    assert!(authority::consume(&root, "freefall", &id, "inspect").is_err());
    let registry = Connection::open(registry_path).unwrap();
    let (state, attempt, receipt): (String, String, Option<String>) = registry
        .query_row(
            "SELECT state, attempt_id, receipt FROM grants WHERE grant_id=?",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(state, "claimed");
    assert!(authority::valid_id(&attempt));
    assert!(receipt.is_none());
    assert_eq!(
        authority::consume(&root, "freefall", &id, "inspect").unwrap()["reason"],
        "grant_consumed"
    );
}

#[test]
fn altered_missing_symlinked_and_sidecar_sqlite_snapshots_withhold_plan() {
    use std::os::unix::fs::symlink;

    let (_work, root, good) = fixture();
    let inspection = LocalInspection::new(&root, "freefall", None).unwrap();
    let db = root.join("grants.sqlite3");
    let original = root.join("grants").join(&good).join("artifact.sqlite3");
    for defect in ["artifact", "manifest", "missing", "sidecar", "symlink"] {
        let grant = authority::seed_demo(&root, "freefall").unwrap();
        let id = grant["grant_id"].as_str().unwrap();
        let bundle = root.join("grants").join(id);
        let artifact = bundle.join("artifact.sqlite3");
        match defect {
            "artifact" => std::fs::write(&artifact, b"changed").unwrap(),
            "manifest" => std::fs::write(bundle.join("manifest.json"), b"{}").unwrap(),
            "missing" => std::fs::remove_file(&artifact).unwrap(),
            "sidecar" => std::fs::write(bundle.join("artifact.sqlite3-wal"), b"").unwrap(),
            "symlink" => {
                std::fs::remove_file(&artifact).unwrap();
                symlink(&original, &artifact).unwrap();
            }
            _ => unreachable!(),
        }
        let before = std::fs::read(&db).unwrap();
        assert_eq!(
            inspection.inspect(Operation::PlanResume, id),
            json!({"status": "refused", "reason": "invalid_or_unavailable", "grant_id": id,
                   "dry_run": true, "executed": false}),
            "{defect}",
        );
        assert_eq!(std::fs::read(&db).unwrap(), before, "{defect}");
    }
    assert_eq!(
        inspection.inspect(Operation::Verify, &good)["status"],
        "verified"
    );
}

#[test]
fn provisioning_preserves_existing_paths_and_reconciles_a_staged_rotation() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().canonicalize().unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = home.join("authority");
    authority::initialize(&root, Mode::Managed).unwrap();
    let grant = authority::seed_demo(&root, "freefall").unwrap();
    let id = grant["grant_id"].as_str().unwrap();
    let previous = home.join("previous");
    enrollment::provision(&root, id, &previous, Some("disposable-freefall")).unwrap();
    let previous_value = enrollment::read_credential(&previous).unwrap();
    let previous_bytes = std::fs::read(&previous).unwrap();

    let symlink_path = home.join("symlink");
    symlink(&previous, &symlink_path).unwrap();
    assert!(enrollment::provision(&root, id, &previous, None).is_err());
    assert!(enrollment::provision(&root, id, &symlink_path, None).is_err());
    assert_eq!(std::fs::read(&previous).unwrap(), previous_bytes);
    assert_eq!(std::fs::read_link(&symlink_path).unwrap(), previous);

    let registry = Connection::open(root.join("grants.sqlite3")).unwrap();
    registry
        .execute_batch(
            "CREATE TRIGGER reject_new_credential BEFORE INSERT ON enrollments
         BEGIN SELECT RAISE(ABORT, 'fixture enrollment write failure'); END",
        )
        .unwrap();
    drop(registry);
    let staged = home.join("staged");
    assert!(enrollment::provision(&root, id, &staged, None).is_err());
    let staged_value = enrollment::read_credential(&staged).unwrap();
    assert_eq!(
        std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        enrollment::status(&root, id, Some(&staged_value)).unwrap()["credential_active"],
        false
    );
    assert_eq!(
        enrollment::status(&root, id, Some(&previous_value)).unwrap()["credential_active"],
        true
    );
    let inspection = LocalInspection::new(&root, "freefall", Some(previous_value)).unwrap();
    assert_eq!(
        inspection.inspect(Operation::Verify, id)["status"],
        "verified"
    );
}

#[test]
fn rollback_mode_is_required_even_for_a_clean_wal_artifact_with_valid_pins() {
    let (work, root, id) = fixture();
    let bundle = root.join("grants").join(&id);
    let artifact = bundle.join("artifact.sqlite3");
    let wal_source = work.path().join("clean-wal.sqlite3");
    std::fs::copy(&artifact, &wal_source).unwrap();
    let sqlite = Connection::open(&wal_source).unwrap();
    sqlite.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    drop(sqlite);
    assert!(!wal_source.with_file_name("clean-wal.sqlite3-wal").exists());
    let wal_bytes = std::fs::read(&wal_source).unwrap();
    assert_eq!(&wal_bytes[18..20], &[2, 2]);

    let invalid = authority::issue_sqlite(
        &root,
        &wal_source,
        "hermes",
        "freefall",
        json!([[1, "draft retained"], [2, "inspection pending"]]),
    )
    .unwrap_err();
    assert_eq!(
        invalid.to_string(),
        "standalone rollback-mode SQLite database required"
    );
    assert_eq!(std::fs::read_dir(root.join("grants")).unwrap().count(), 1);

    std::fs::write(&artifact, &wal_bytes).unwrap();
    let manifest_file = bundle.join("manifest.json");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_file).unwrap()).unwrap();
    manifest["artifact_bytes"] = json!(wal_bytes.len());
    manifest["artifact_sha256"] = json!(format!("{:x}", Sha256::digest(&wal_bytes)));
    let encoded = manifest.to_string() + "\n";
    std::fs::write(manifest_file, &encoded).unwrap();
    let db = root.join("grants.sqlite3");
    let registry = Connection::open(&db).unwrap();
    registry
        .execute(
            "UPDATE grants SET manifest_sha256=? WHERE grant_id=?",
            params![format!("{:x}", Sha256::digest(encoded.as_bytes())), id],
        )
        .unwrap();
    drop(registry);

    let before = std::fs::read(&db).unwrap();
    let inspection = LocalInspection::new(&root, "freefall", None).unwrap();
    assert_eq!(
        inspection.inspect(Operation::Verify, &id)["reason"],
        "invalid_or_unavailable"
    );
    assert_eq!(
        authority::consume(&root, "freefall", &id, "inspect").unwrap()["reason"],
        "invalid_or_unavailable"
    );
    assert_eq!(std::fs::read(db).unwrap(), before);
}
