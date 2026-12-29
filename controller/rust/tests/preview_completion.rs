#![forbid(unsafe_code)]

use std::cell::Cell;
use std::io;

use serde_json::{Map, Value, json};
use time_stone_controller::preview::{CompletionGate, retry_prompt};

fn record() -> Map<String, Value> {
    json!({"status": "RUNNING", "closed": false, "verified": false, "evidence": "saved"})
        .as_object()
        .unwrap()
        .clone()
}

#[test]
fn live_and_post_close_readbacks_gate_done() {
    let calls = Cell::new(0);
    let mut gate = CompletionGate::new(record(), |mut candidate| {
        calls.set(calls.get() + 1);
        assert_eq!(candidate["status"], "DONE");
        assert_eq!(candidate.remove("evidence"), Some(json!("saved")));
        candidate.insert("verified".into(), json!("modified"));
        Ok(json!(true))
    })
    .unwrap();
    assert!(gate.attempt().unwrap());
    assert_eq!(gate.record()["status"], "VERIFYING");
    assert_eq!(gate.record()["verified"], false);
    assert_eq!(gate.record()["evidence"], "saved");
    gate.mark_closed();
    assert!(gate.post_close().unwrap());
    assert_eq!(gate.record()["status"], "DONE");
    assert_eq!(gate.record()["verified"], true);
    assert_eq!(gate.record()["post_close_guard"], json!({"accepted": true}));
    assert_eq!(calls.get(), 2);
}

#[test]
fn one_generic_retry_then_stop() {
    let mut gate = CompletionGate::new(record(), |_| Ok(json!(false))).unwrap();
    assert!(!gate.attempt().unwrap());
    assert_eq!(gate.record()["status"], "RUNNING");
    assert!(gate.retry_used());
    assert!(!gate.attempt().unwrap());
    assert_eq!(gate.record()["status"], "GUARD_STOP");
    assert_eq!(gate.record()["verified"], false);
    assert!(gate.attempt().is_err());
    assert_eq!(gate.record()["status"], "GUARD_STOP");
    assert_eq!(
        retry_prompt("original"),
        "original\nCompletion was not independently confirmed. Recheck the same observation and choose one action, ASK, or DONE."
    );
}

#[test]
fn non_boolean_and_exception_fail_closed() {
    for response in [json!(1), json!("true"), Value::Null] {
        let mut gate = CompletionGate::new(record(), |_| Ok(response.clone())).unwrap();
        assert!(!gate.attempt().unwrap());
        assert_eq!(gate.record()["status"], "RUNNING");
    }
    let mut gate = CompletionGate::new(record(), |_| {
        Err(io::Error::other("missing persisted state").into())
    })
    .unwrap();
    assert!(!gate.attempt().unwrap());
    assert_eq!(gate.record()["verified"], false);
}

#[test]
fn post_close_revocation_and_exception() {
    for exception in [false, true] {
        let mut calls = 0;
        let mut gate = CompletionGate::new(record(), |_| {
            calls += 1;
            if calls == 1 {
                Ok(json!(true))
            } else if exception {
                Err(io::Error::other("missing after close").into())
            } else {
                Ok(json!(false))
            }
        })
        .unwrap();
        assert!(gate.attempt().unwrap());
        gate.mark_closed();
        assert!(!gate.post_close().unwrap());
        assert_eq!(gate.record()["status"], "GUARD_STOP");
        assert_eq!(gate.record()["verified"], false);
        assert_eq!(calls, 2);
    }
}

#[test]
fn misuse_cannot_promote_done() {
    let mut gate = CompletionGate::new(record(), |_| Ok(json!(true))).unwrap();
    assert!(gate.post_close().is_err());
    assert!(gate.attempt().is_err());
    assert_eq!(gate.record()["status"], "GUARD_STOP");

    let mut gate = CompletionGate::new(record(), |_| Ok(json!(true))).unwrap();
    assert!(gate.attempt().unwrap());
    assert!(gate.post_close().is_err());
    assert_eq!(gate.record()["status"], "GUARD_STOP");
    assert_eq!(gate.record()["verified"], false);

    for status in ["DONE", "VERIFYING", "ASK"] {
        let mut candidate = record();
        candidate.insert("status".into(), json!(status));
        assert!(CompletionGate::new(candidate, |_| Ok(json!(true))).is_err());
    }
}
