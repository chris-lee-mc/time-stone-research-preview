use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn call(input: Value, flags: &[&str]) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_time-stone-host-router"))
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], output.status.success());
    reply
}

fn scope() -> Value {
    json!({
        "receiver": "hermes", "workbook": "a".repeat(64), "revision": "b".repeat(64),
        "order": "ORD-42", "line": "L-7"
    })
}

fn row(order: &str, line: &str, status: &str, quantity: Value) -> Value {
    json!({"order": order, "line": line, "status": status, "quantity": quantity})
}

fn request(current: Value, rows: Vec<Value>) -> Value {
    json!({"command": "resolve_calc_approval", "expected": scope(), "current":current, "rows":rows})
}

fn resolve(rows: Vec<Value>) -> Value {
    call(
        request(scope(), rows),
        &["--enable-host-first", "--dry-run"],
    )["result"]["approval"]
        .clone()
}

#[test]
fn exact_active_row_resolves_even_with_decoys() {
    for (quantity, approved) in [(12, 0), (18, 1)] {
        assert_eq!(
            resolve(vec![
                row("ORD-43", "L-7", "active", json!(18)),
                row("ORD-42", "L-9", "active", json!(12)),
                row("ORD-42", "L-7", "superseded", json!(18)),
                row("ORD-42", "L-7", "active", json!(quantity))
            ]),
            json!({"status": "resolved", "quantity": quantity, "approved": approved})
        );
    }
}

#[test]
fn missing_repeated_or_unsupported_approvals_hold() {
    for (rows, reason) in [
        (vec![], "missing_approval"),
        (
            vec![row("ORD-42", "L-7", "superseded", json!(18))],
            "missing_approval",
        ),
        (
            vec![row("ORD-42", "L-7", "active", Value::Null)],
            "unsupported_quantity",
        ),
        (
            vec![row("ORD-42", "L-7", "active", json!(15))],
            "unsupported_quantity",
        ),
        (
            vec![row("ORD-42", "L-7", "active", json!(18)); 2],
            "multiple_active_approvals",
        ),
    ] {
        assert_eq!(resolve(rows), json!({"status":"hold","reason":reason}));
    }
}

#[test]
fn changing_any_scope_component_blocks_resolution() {
    for (key, value) in [
        ("receiver", json!("freefall")),
        ("workbook", json!("e".repeat(64))),
        ("revision", json!("d".repeat(64))),
        ("order", json!("ORD-43")),
        ("line", json!("L-9")),
    ] {
        let mut current = scope();
        current[key] = value;
        assert_eq!(
            call(
                request(current, vec![row("ORD-42", "L-7", "active", json!(12))]),
                &["--enable-host-first", "--dry-run"]
            )["result"]["approval"],
            json!({"status":"hold","reason":"stale_or_wrong_scope"})
        );
    }
}

#[test]
fn default_off_and_malformed_evidence_refuse() {
    for flags in [&[][..], &["--enable-host-first"][..], &["--dry-run"][..]] {
        assert_eq!(call(request(scope(), vec![]), flags)["ok"], false);
    }
    let flags = &["--enable-host-first", "--dry-run"];
    assert_eq!(
        call(
            request(scope(), vec![row("ORD-42", "L-7", "active", json!(12)); 9]),
            flags
        )["ok"],
        false
    );
    assert_eq!(
        call(
            request(scope(), vec![row("ORD-42", "L-7", "active", json!(12.5))]),
            flags
        )["ok"],
        false
    );
}
