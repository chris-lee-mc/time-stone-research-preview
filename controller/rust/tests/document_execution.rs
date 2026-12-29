#![cfg(unix)]

use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};

use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    key: PathBuf,
}

impl Fixture {
    fn new(receiver: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fixture = Self {
            _temp: temp,
            workspace: dir.join("work"),
            key: dir.join("key"),
        };
        assert_eq!(
            fixture.ok(true, json!({"command":"init","receiver":receiver}))["revision"],
            1
        );
        fixture
    }

    fn raw(&self, host: bool, body: &str) -> Value {
        invoke(&self.workspace, host, &self.key, body)
    }

    fn call(&self, host: bool, body: Value) -> Value {
        self.raw(host, &body.to_string())
    }

    fn ok(&self, host: bool, body: Value) -> Value {
        let result = self.call(host, body);
        assert_eq!(result["ok"], true, "{result}");
        result["result"].clone()
    }

    fn plan(&self, operation: &str, revision: i64) -> Value {
        self.ok(
            operation == "restore_draft",
            json!({
                "command":"propose","operation_id":operation,"revision":revision
            }),
        )
    }

    fn authorize(&self, operation: &str, revision: i64) -> Value {
        self.ok(
            true,
            json!({"command":"authorize","plan":self.plan(operation, revision)}),
        )
    }

    fn commit_request(&self, intent: &Value, receiver: &str) -> Value {
        json!({"command":"commit","intent_id":intent["intent_id"],"permit":intent["permit"],"receiver":receiver})
    }

    fn artifact(&self) -> PathBuf {
        self.workspace.join("document.tsdoc.sqlite3")
    }

    fn read_saved(&self) -> (i64, String, i64, i64) {
        let db =
            Connection::open_with_flags(self.artifact(), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        db.query_row(
            "SELECT revision, state, (SELECT count(*) FROM receipts),
            (SELECT count(*) FROM receipts WHERE verified_at_ms IS NOT NULL) FROM document",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }
}

fn invoke(workspace: &Path, host: bool, key: &Path, body: &str) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_time-stone-document"));
    cmd.arg("--workspace").arg(workspace);
    if host {
        cmd.arg("--enable-execution")
            .arg("--host-key-file")
            .arg(key);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(body.as_bytes());
    let output = child.wait_with_output().unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        output.status.success(),
        result["ok"].as_bool().unwrap(),
        "{result}"
    );
    result
}

#[test]
fn write_reopen_reconcile_lost_reply_and_compensate() {
    let fixture = Fixture::new("freefall");
    let intent = fixture.authorize("approve_draft", 1);
    assert_eq!(fixture.read_saved(), (1, "draft".into(), 0, 0));
    let commit = fixture.commit_request(&intent, "freefall");
    assert_eq!(
        fixture.ok(true, commit.clone())["status"],
        "committed_unverified"
    );
    // Discard the result and ask a fresh process to recover from durable data.
    let reconcile = json!({"command":"reconcile","intent_id":intent["intent_id"]});
    let receipt = fixture.ok(true, reconcile.clone());
    assert_eq!(receipt["status"], "committed_unverified");
    assert_eq!(receipt["receipt"]["after_revision"], 2);
    assert_eq!(receipt["current_matches_receipt"], true);
    assert_eq!(fixture.call(true, commit)["ok"], false);
    assert_eq!(fixture.read_saved(), (2, "approved".into(), 1, 0));
    assert_eq!(
        fixture.call(
            true,
            json!({"command":"propose","operation_id":"restore_draft","revision":2})
        )["ok"],
        false
    );
    let verify = json!({"command":"verify","intent_id":intent["intent_id"]});
    assert_eq!(fixture.ok(true, verify.clone())["status"], "verified");
    assert_eq!(fixture.read_saved(), (2, "approved".into(), 1, 1));
    let rollback = fixture.authorize("restore_draft", 2);
    fixture.ok(true, fixture.commit_request(&rollback, "freefall"));
    assert_eq!(
        fixture.ok(
            true,
            json!({"command":"verify","intent_id":rollback["intent_id"]})
        )["status"],
        "verified"
    );
    assert_eq!(fixture.read_saved(), (3, "draft".into(), 2, 2));
    assert_eq!(
        fixture.ok(true, reconcile)["current_matches_receipt"],
        false
    );
    assert_eq!(fixture.call(true, verify)["ok"], false);
}

#[test]
fn denies_unprivileged_wrong_receiver_foreign_scope_and_untrusted_input() {
    let fixture = Fixture::new("hermes");
    let foreign = Fixture::new("hermes");
    let plan = fixture.plan("approve_draft", 1);
    assert_eq!(
        fixture.call(false, json!({"command":"authorize","plan":plan}))["ok"],
        false
    );
    assert_eq!(
        invoke(
            &fixture.workspace,
            true,
            &foreign.key,
            &json!({"command":"authorize","plan":plan}).to_string()
        )["ok"],
        false
    );
    let foreign_plan = foreign.plan("approve_draft", 1);
    assert_eq!(
        fixture.call(true, json!({"command":"authorize","plan":foreign_plan}))["ok"],
        false
    );
    let mut old_plan = plan;
    old_plan["observed_at_ms"] = json!(0);
    assert_eq!(
        fixture.call(true, json!({"command":"authorize","plan":old_plan}))["ok"],
        false
    );
    for request in [
        r#"{"command":"observe","shell":"touch unexpected"}"#,
        r#"{"command":"observe","command":"revoke"}"#,
        r#"{"command":"propose","operation_id":"arbitrary_sql","revision":1}"#,
        r#"{"command":"propose","operation_id":"approve_draft","revision":0}"#,
        r#"{"command":"propose","operation_id":"restore_draft","revision":1}"#,
        r#"{"command":"propose","operation_id":"approve_draft","revision":1,"path":"../../x"}"#,
    ] {
        assert_eq!(fixture.raw(false, request)["ok"], false, "{request}");
    }
    assert_eq!(fixture.raw(false, &" ".repeat(8193))["ok"], false);
    let intent = fixture.authorize("approve_draft", 1);
    let mut wrong_token = fixture.commit_request(&intent, "hermes");
    wrong_token["permit"] = json!("x".repeat(43));
    assert_eq!(
        fixture.call(false, fixture.commit_request(&intent, "hermes"))["ok"],
        false
    );
    assert_eq!(fixture.call(true, wrong_token)["ok"], false);
    assert_eq!(
        fixture.call(true, fixture.commit_request(&intent, "freefall"))["ok"],
        false
    );
    assert_eq!(fixture.read_saved(), (1, "draft".into(), 0, 0));
    fixture.ok(true, fixture.commit_request(&intent, "hermes"));
    assert_eq!(fixture.read_saved(), (2, "approved".into(), 1, 0));
}

#[test]
fn changed_saved_revision_and_changed_before_state_block_commit() {
    let fixture = Fixture::new("local");
    let intent = fixture.authorize("approve_draft", 1);
    let db = Connection::open(fixture.artifact()).unwrap();
    db.execute("UPDATE document SET revision=2", []).unwrap();
    assert_eq!(
        fixture.call(true, fixture.commit_request(&intent, "local"))["ok"],
        false
    );
    assert_eq!(fixture.read_saved(), (2, "draft".into(), 0, 0));
    let reconciled = fixture.ok(
        true,
        json!({"command":"reconcile","intent_id":intent["intent_id"]}),
    );
    assert_eq!(reconciled["status"], "pending");
    assert_eq!(reconciled["before_state_matches"], false);
    assert_eq!(
        fixture.ok(
            true,
            json!({"command":"cancel","intent_id":intent["intent_id"]})
        )["status"],
        "cancelled"
    );
    let intent = fixture.authorize("approve_draft", 2);
    db.execute("UPDATE document SET body='changed externally'", [])
        .unwrap();
    assert_eq!(
        fixture.call(true, fixture.commit_request(&intent, "local"))["ok"],
        false
    );
    assert_eq!(fixture.read_saved(), (2, "draft".into(), 0, 0));
}

#[test]
fn durable_revocation_and_cancellation_prevent_late_dispatch() {
    let fixture = Fixture::new("local");
    let cancelled = fixture.authorize("approve_draft", 1);
    fixture.ok(
        true,
        json!({"command":"cancel","intent_id":cancelled["intent_id"]}),
    );
    assert_eq!(
        fixture.call(true, fixture.commit_request(&cancelled, "local"))["ok"],
        false
    );
    let revoked = fixture.authorize("approve_draft", 1);
    assert_eq!(
        fixture.ok(true, json!({"command":"revoke"}))["status"],
        "revoked"
    );
    assert_eq!(
        fixture.call(true, fixture.commit_request(&revoked, "local"))["ok"],
        false
    );
    assert_eq!(
        fixture.ok(
            true,
            json!({"command":"reconcile","intent_id":revoked["intent_id"]})
        )["status"],
        "revoked"
    );
    assert_eq!(
        fixture.ok(false, json!({"command":"observe"}))["operation_ids"],
        json!([])
    );
    assert_eq!(fixture.read_saved(), (1, "draft".into(), 0, 0));
}

#[test]
fn concurrent_host_calls_allow_one_intent_and_one_commit() {
    let fixture = Fixture::new("local");
    let plan = fixture.plan("approve_draft", 1);
    let race = |request: Value| {
        let barrier = Arc::new(Barrier::new(4));
        std::thread::scope(|scope| {
            let results: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        fixture.call(true, request.clone())
                    })
                })
                .collect();
            let responses: Vec<_> = results
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect();
            let accepted: Vec<_> = responses
                .iter()
                .filter(|result| result["ok"] == true)
                .collect();
            assert_eq!(accepted.len(), 1, "{responses:?}");
            accepted[0]["result"].clone()
        })
    };
    let intent = race(json!({"command":"authorize","plan":plan}));
    race(fixture.commit_request(&intent, "local"));
    assert_eq!(fixture.read_saved(), (2, "approved".into(), 1, 0));
}

#[test]
fn rejects_public_linked_and_wrong_format_artifacts() {
    let fixture = Fixture::new("local");
    let request = json!({"command":"observe"});
    let artifact = fixture.artifact();
    std::fs::set_permissions(&artifact, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(fixture.call(false, request.clone())["ok"], false);
    std::fs::set_permissions(&artifact, std::fs::Permissions::from_mode(0o600)).unwrap();
    let alias = artifact.with_extension("alias");
    std::fs::hard_link(&artifact, &alias).unwrap();
    assert_eq!(fixture.call(false, request.clone())["ok"], false);
    std::fs::remove_file(&alias).unwrap();
    std::fs::rename(&artifact, &alias).unwrap();
    symlink(&alias, &artifact).unwrap();
    assert_eq!(fixture.call(false, request.clone())["ok"], false);
    std::fs::remove_file(&artifact).unwrap();
    std::fs::rename(&alias, &artifact).unwrap();
    let db = Connection::open(&artifact).unwrap();
    db.pragma_update(None, "user_version", 999).unwrap();
    assert_eq!(fixture.call(false, request)["ok"], false);
}

#[test]
fn expired_permit_and_lost_authorize_reply_end_without_effect() {
    let fixture = Fixture::new("local");
    let intent = fixture.authorize("approve_draft", 1);
    let active = fixture.ok(true, json!({"command":"reconcile"}));
    assert_eq!(active["intent_id"], intent["intent_id"]);
    assert_eq!(active["status"], "pending");
    assert!(active.get("permit").is_none());
    let db = Connection::open(fixture.artifact()).unwrap();
    db.execute("UPDATE intents SET issued_at_ms=1, expires_at_ms=2", [])
        .unwrap();
    assert_eq!(
        fixture.call(true, fixture.commit_request(&intent, "local"))["ok"],
        false
    );
    assert_eq!(
        fixture.ok(true, json!({"command":"reconcile"}))["permit_current"],
        false
    );
    let settled = fixture.ok(
        true,
        json!({"command":"cancel","intent_id":intent["intent_id"]}),
    );
    assert_eq!(settled["status"], "expired");
    assert_eq!(
        fixture.ok(true, json!({"command":"reconcile"}))["status"],
        "idle"
    );
    assert_eq!(fixture.read_saved(), (1, "draft".into(), 0, 0));
}

#[test]
fn revocation_and_commit_serialize_without_an_unreceipted_effect() {
    let fixture = Fixture::new("local");
    let intent = fixture.authorize("approve_draft", 1);
    let commit_request = fixture.commit_request(&intent, "local");
    let barrier = Barrier::new(2);
    let committed = std::thread::scope(|scope| {
        let committer = scope.spawn(|| {
            barrier.wait();
            fixture.call(true, commit_request)
        });
        barrier.wait();
        fixture.ok(true, json!({"command":"revoke"}));
        committer.join().unwrap()["ok"].as_bool().unwrap()
    });
    let reconciled = fixture.ok(
        true,
        json!({"command":"reconcile","intent_id":intent["intent_id"]}),
    );
    if committed {
        assert_eq!(reconciled["status"], "committed_unverified");
        assert_eq!(fixture.read_saved(), (2, "approved".into(), 1, 0));
    } else {
        assert_eq!(reconciled["status"], "revoked");
        assert_eq!(fixture.read_saved(), (1, "draft".into(), 0, 0));
    }
}
