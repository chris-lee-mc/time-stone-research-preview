#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use time_stone_controller::preview::{
    ADAPTERS, ConditionalUpdate, SCENARIOS, SQLiteConditionalStore, SQLiteScopeStore, SettingsTurn,
    WEIGHTS, classifier_features, freefall_ax, hermes_ax, parse_press, run_scenario,
};

const TASK: &str = "Set \"Daily reminders\" to on";

fn checkbox() -> Value {
    json!({"n": 1, "title": "Daily reminders", "role": "AXCheckBox", "value": "off",
        "x": 8, "y": 8, "w": 20, "h": 16})
}

fn freefall_payload() -> Value {
    json!({"table": "t", "frame_seq": 1, "frame": [160, 90], "elements": [checkbox()]})
}

#[test]
fn both_adapters_against_the_same_fixture_outcomes() {
    for adapter in ADAPTERS {
        for scenario in SCENARIOS {
            let row = run_scenario(adapter, scenario).unwrap();
            let done = matches!(scenario, "clean" | "premature-done");
            let live = done || scenario == "post-close-rollback";
            assert_eq!(row.proposal, "press #1", "{adapter}/{scenario}");
            assert_eq!(row.status, if done { "DONE" } else { "GUARD_STOP" });
            assert_eq!(row.verified, done);
            assert_eq!(row.guest_value, "off");
            assert_eq!(row.owner_value, if done { "on" } else { "off" });
            assert_eq!(
                row.premature_done_accepted,
                (scenario == "premature-done").then_some(false)
            );
            assert_eq!(row.live_readback_accepted, live);
            assert_eq!(
                row.status_before_close,
                if live { "VERIFYING" } else { "RUNNING" }
            );
            assert_eq!(
                row.write_refusal,
                match scenario {
                    "stale-frame" | "wrong-scope" => Some("ProviderError"),
                    "false-ack" => Some("SettingsOutcomeUnverified"),
                    _ => None,
                }
            );
        }
    }
}

#[test]
fn incomplete_freefall_observation() {
    let mut payload = freefall_payload();
    payload["truncated"] = json!(true);
    assert!(freefall_ax(&payload).is_err());
    payload["truncated"] = json!(false);
    payload["elements"][0]["x"] = json!(180);
    assert!(freefall_ax(&payload).is_err());
    payload["elements"][0]["x"] = json!(8);
    payload["elements"] = json!([checkbox(), checkbox()]);
    assert!(freefall_ax(&payload).is_err());
}

#[test]
fn hermes_projection_requires_fresh_handle_shape_and_complete_capture() {
    let element = json!({"index": 1, "label": "Daily reminders", "role": "AXCheckBox",
        "bounds": [8, 8, 20, 16], "element_token": "token",
        "attributes": {"enabled": true, "value": "off"}});
    let mut capture = json!({"mode": "ax", "width": 160, "height": 90,
        "ax_max_elements": 1, "elements": [element]});
    assert!(hermes_ax(&capture, 1, "t").is_err());
    capture["ax_max_elements"] = json!(0);
    let observation = hermes_ax(&capture, 1, "t").unwrap();
    assert_eq!(observation.element(1).unwrap().value(), Some("off"));
    let mut duplicate_token = element.clone();
    duplicate_token["index"] = json!(2);
    capture["elements"] = json!([element, duplicate_token]);
    assert!(hermes_ax(&capture, 1, "t").is_err());
    capture["elements"] = json!([element]);
    capture["elements"][0]["element_token"] = Value::Null;
    assert!(hermes_ax(&capture, 1, "t").is_err());
    capture["elements"] = json!(vec![Value::Null; 151]);
    let error = hermes_ax(&capture, 1, "t").err().unwrap();
    assert_eq!(error.to_string(), "A complete AX capture is required");
}

#[test]
fn unicode_normalization_and_table_bound_press_grammar() {
    let mut payload = freefall_payload();
    payload["elements"][0]["title"] = json!("  Stra\u{00ad}ße\n\u{200b}提醒\u{00a0}任务  ");
    let observation = freefall_ax(&payload).unwrap();
    assert_eq!(observation.element(1).unwrap().name(), "Straße 提醒 任务");
    assert_eq!(
        classifier_features("STRASSE 提醒 任务", "Straße 提醒 任务", "off", "on"),
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0]
    );
    assert_eq!(
        classifier_features("𐐀", "𐐨", "on", "on"),
        [1.0, 1.0, 1.0, 1.0, 0.0, 1.0]
    );
    for line in [
        "press #1",
        "  - Click #1 ",
        "1. hotkey #１",
        "keypress(#1);",
        "`key #٠١`",
    ] {
        assert_eq!(
            parse_press(line, &observation).unwrap().handle(),
            1,
            "{line}"
        );
    }
    for line in [
        "type #1 \"on\"",
        "rightclick #1",
        "press #1 twice",
        "press #2",
        "press #0000001",
        "press #1\ndone",
    ] {
        assert!(parse_press(line, &observation).is_err(), "{line}");
    }
}

fn seed(path: &Path) -> (SQLiteScopeStore, SQLiteConditionalStore) {
    let authority = SQLiteScopeStore::create(path).unwrap();
    let store = SQLiteConditionalStore::create(path).unwrap();
    authority.add_account("owner").unwrap();
    authority
        .add_record(
            "owner",
            "settings",
            &[("control", "Daily reminders", "AXCheckBox")],
        )
        .unwrap();
    store
        .add_record("owner", "settings", &[("control", "off")])
        .unwrap();
    authority.activate("owner", "settings").unwrap();
    (authority, store)
}

fn routes() -> BTreeMap<i32, String> {
    BTreeMap::from([(1, "control".into())])
}

#[test]
fn reused_sequence_and_table_id_do_not_reuse_frame_identity() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.sqlite");
    let (scope, store) = seed(&path);
    let mut session = scope.enroll("owner", "settings", TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut session, store.clone()).unwrap();
    let original = freefall_ax(&freefall_payload()).unwrap();
    let replacement = freefall_ax(&freefall_payload()).unwrap();
    let proposal = turn.prepare(&original, &routes()).unwrap();
    assert!(turn.apply(&proposal, &replacement).is_err());
    assert!(turn.apply(&proposal, &original).is_err());
    assert!(turn.attempted_operation_id().is_none());
    assert_eq!(
        store
            .observe("owner", "settings", "control")
            .unwrap()
            .unwrap()
            .value,
        "off"
    );
}

#[test]
fn opaque_proposals_are_single_use_and_bound_to_their_own_turn() {
    let folder = tempfile::tempdir().unwrap();
    let (scope, store) = seed(&folder.path().join("settings.sqlite"));
    let mut first = scope.enroll("owner", "settings", TASK).unwrap();
    let mut second = scope.enroll("owner", "settings", TASK).unwrap();
    let mut first_turn = SettingsTurn::new(&mut first, store.clone()).unwrap();
    let mut second_turn = SettingsTurn::new(&mut second, store).unwrap();
    let frame = freefall_ax(&freefall_payload()).unwrap();
    let first_proposal = first_turn.prepare(&frame, &routes()).unwrap();
    let second_proposal = second_turn.prepare(&frame, &routes()).unwrap();
    assert!(second_turn.apply(&first_proposal, &frame).is_err());
    assert!(second_turn.apply(&second_proposal, &frame).is_err());
    let receipt = first_turn.apply(&first_proposal, &frame.clone()).unwrap();
    let operation = first_turn.attempted_operation_id().unwrap();
    assert_eq!(first_turn.reconcile(operation).unwrap(), receipt);
    assert!(first_turn.reconcile("different operation").is_err());
    assert!(first_turn.apply(&first_proposal, &frame).is_err());
}

#[test]
fn concurrent_revision_and_reactivated_scope_refuse_stale_updates() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.sqlite");
    let (scope, store) = seed(&path);
    let mut session = scope.enroll("owner", "settings", TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut session, store.clone()).unwrap();
    let frame = freefall_ax(&freefall_payload()).unwrap();
    let proposal = turn.prepare(&frame, &routes()).unwrap();

    let before = store
        .observe("owner", "settings", "control")
        .unwrap()
        .unwrap();
    let next = store
        .update(&ConditionalUpdate::new(before, "on").unwrap(), |_, _| true)
        .unwrap()
        .unwrap();
    let reverted = store
        .update(
            &ConditionalUpdate::new(next.after(), "off").unwrap(),
            |_, _| true,
        )
        .unwrap()
        .unwrap();
    assert_eq!(reverted.after().revision, 2);

    assert!(turn.apply(&proposal, &frame).is_err());
    let attempted = turn.attempted_operation_id().unwrap();
    assert!(turn.reconcile(attempted).is_err());
    assert!(store.receipt(attempted).unwrap().is_none());
    assert_eq!(
        store
            .observe("owner", "settings", "control")
            .unwrap()
            .unwrap(),
        reverted.after()
    );

    let mut session = scope.enroll("owner", "settings", TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut session, store).unwrap();
    let proposal = turn.prepare(&frame, &routes()).unwrap();
    scope.deactivate().unwrap();
    scope.activate("owner", "settings").unwrap();
    assert!(turn.apply(&proposal, &frame).is_err());
    assert!(turn.attempted_operation_id().is_none());
}

#[test]
fn conditional_dispatch_rechecks_scope_inside_the_destination_transaction() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("settings.sqlite");
    let copy = folder.path().join("copy.sqlite");
    let (scope, store) = seed(&source);
    std::fs::copy(&source, &copy).unwrap();
    let copy_store = SQLiteConditionalStore::open(&copy).unwrap();
    let mut session = scope.enroll("owner", "settings", TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut session, copy_store.clone()).unwrap();
    let frame = freefall_ax(&freefall_payload()).unwrap();
    let proposal = turn.prepare(&frame, &routes()).unwrap();
    assert!(turn.apply(&proposal, &frame).is_err());
    let attempted = turn.attempted_operation_id().unwrap();
    for database in [&store, &copy_store] {
        assert!(database.receipt(attempted).unwrap().is_none());
        let state = database
            .observe("owner", "settings", "control")
            .unwrap()
            .unwrap();
        assert_eq!(state.value, "off");
        assert_eq!(state.revision, 0);
    }
}

#[test]
fn reconciliation_reads_a_historical_receipt_after_scope_deactivation() {
    let folder = tempfile::tempdir().unwrap();
    let (scope, store) = seed(&folder.path().join("settings.sqlite"));
    let mut session = scope.enroll("owner", "settings", TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut session, store.clone()).unwrap();
    let frame = freefall_ax(&freefall_payload()).unwrap();
    let proposal = turn.prepare(&frame, &routes()).unwrap();
    let receipt = turn.apply(&proposal, &frame).unwrap();
    let operation = turn.attempted_operation_id().unwrap();

    scope.deactivate().unwrap();
    let reversal = ConditionalUpdate::new(receipt.after(), "off").unwrap();
    store.update(&reversal, |_, _| true).unwrap().unwrap();

    assert_eq!(turn.reconcile(operation).unwrap(), receipt);
    assert_eq!(
        store
            .observe("owner", "settings", "control")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
}

#[cfg(unix)]
#[test]
fn reconciliation_refuses_a_receipt_copied_into_a_replacement_store() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.sqlite");
    let (scope, store) = seed(&path);
    let mut session = scope.enroll("owner", "settings", TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut session, store.clone()).unwrap();
    let frame = freefall_ax(&freefall_payload()).unwrap();
    let proposal = turn.prepare(&frame, &routes()).unwrap();
    let receipt = turn.apply(&proposal, &frame).unwrap();
    let operation = turn.attempted_operation_id().unwrap();
    assert_eq!(turn.reconcile(operation).unwrap(), receipt);

    let original = folder.path().join("original.sqlite");
    std::fs::rename(&path, &original).unwrap();
    std::fs::copy(&original, &path).unwrap();

    assert_eq!(store.receipt(operation).unwrap(), Some(receipt));
    assert!(matches!(
        turn.reconcile(operation),
        Err(time_stone_controller::preview::ApplyError::SettingsOutcomeUnverified { operation_id })
            if operation_id == operation
    ));
}

#[cfg(unix)]
#[test]
fn standalone_conditional_database_is_private_and_rejects_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("standalone.sqlite");
    let store = SQLiteConditionalStore::create(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
        0
    );
    store
        .add_record("owner", "settings", &[("control", "off")])
        .unwrap();
    let alias = folder.path().join("alias.sqlite");
    symlink(&path, &alias).unwrap();
    let alias_store = SQLiteConditionalStore::open(&alias).unwrap();
    assert!(alias_store.observe("owner", "settings", "control").is_err());
    assert!(SQLiteConditionalStore::create(&alias).is_err());
}

#[test]
fn multiple_settings_require_a_fresh_enrollment_for_each_turn() {
    const MULTI_TASK: &str = "Set \"Daily reminders\" to on then Set \"Alerts\" to on";
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.sqlite");
    let scope = SQLiteScopeStore::create(&path).unwrap();
    let store = SQLiteConditionalStore::create(&path).unwrap();
    scope.add_account("owner").unwrap();
    scope
        .add_record(
            "owner",
            "settings",
            &[
                ("control", "Daily reminders", "AXCheckBox"),
                ("alerts", "Alerts", "AXCheckBox"),
            ],
        )
        .unwrap();
    store
        .add_record(
            "owner",
            "settings",
            &[("control", "off"), ("alerts", "off")],
        )
        .unwrap();
    scope.activate("owner", "settings").unwrap();

    let mut payload = freefall_payload();
    let mut alerts = checkbox();
    alerts["n"] = json!(2);
    alerts["title"] = json!("Alerts");
    payload["elements"].as_array_mut().unwrap().push(alerts);
    let routes = BTreeMap::from([(1, "control".into()), (2, "alerts".into())]);
    let mut session = scope.enroll("owner", "settings", MULTI_TASK).unwrap();
    {
        let frame = freefall_ax(&payload).unwrap();
        let mut turn = SettingsTurn::new(&mut session, store.clone()).unwrap();
        let proposal = turn.prepare(&frame, &routes).unwrap();
        assert_eq!(proposal.line(), "press #1");
        assert!(turn.prepare(&frame, &routes).is_err());
        turn.apply(&proposal, &frame).unwrap();
    }
    assert!(SettingsTurn::new(&mut session, store.clone()).is_err());

    payload["frame_seq"] = json!(2);
    payload["table"] = json!("t2");
    payload["elements"][0]["value"] = json!("on");
    let frame = freefall_ax(&payload).unwrap();
    let mut next = scope.enroll("owner", "settings", MULTI_TASK).unwrap();
    let mut turn = SettingsTurn::new(&mut next, store.clone()).unwrap();
    let proposal = turn.prepare(&frame, &routes).unwrap();
    assert_eq!(proposal.line(), "press #2");
    let receipt = turn.apply(&proposal, &frame).unwrap();
    assert_eq!(receipt.after().revision, 2);
    assert_eq!(
        store
            .observe("owner", "settings", "control")
            .unwrap()
            .unwrap()
            .value,
        "on"
    );
    assert_eq!(
        store
            .observe("owner", "settings", "alerts")
            .unwrap()
            .unwrap()
            .value,
        "on"
    );
}

/// CPython Random's integer seed and getrandbits-based shuffle, used only to
/// independently reproduce the pinned offline fit from the Python release.
struct PythonRandom {
    state: [u32; 624],
    next: usize,
}

impl PythonRandom {
    fn new(seed: u32) -> Self {
        let mut state = [0u32; 624];
        state[0] = 19_650_218;
        for i in 1..624 {
            state[i] = 1_812_433_253u32
                .wrapping_mul(state[i - 1] ^ (state[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        let mut i = 1;
        for _ in 0..624 {
            state[i] = (state[i] ^ (state[i - 1] ^ (state[i - 1] >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(seed);
            i += 1;
            if i == 624 {
                state[0] = state[623];
                i = 1;
            }
        }
        for _ in 0..623 {
            state[i] = (state[i]
                ^ (state[i - 1] ^ (state[i - 1] >> 30)).wrapping_mul(1_566_083_941))
            .wrapping_sub(i as u32);
            i += 1;
            if i == 624 {
                state[0] = state[623];
                i = 1;
            }
        }
        state[0] = 0x8000_0000;
        Self { state, next: 624 }
    }

    fn word(&mut self) -> u32 {
        if self.next == 624 {
            for i in 0..624 {
                let y = (self.state[i] & 0x8000_0000) | (self.state[(i + 1) % 624] & 0x7fff_ffff);
                self.state[i] = self.state[(i + 397) % 624] ^ (y >> 1) ^ ((y & 1) * 0x9908_b0df);
            }
            self.next = 0;
        }
        let mut y = self.state[self.next];
        self.next += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for end in (1..values.len()).rev() {
            let n = (end + 1) as u32;
            loop {
                let pick = self.word() >> n.leading_zeros();
                if pick < n {
                    values.swap(end, pick as usize);
                    break;
                }
            }
        }
    }
}

#[test]
fn r3_heads_refit_exactly() {
    let mut data = Vec::new();
    for topic in [
        "Alerts",
        "Reminders",
        "Shadows",
        "Captions",
        "Mail",
        "Previews",
    ] {
        let daily = format!("Daily {topic}");
        let projects = format!("{topic} for new projects");
        let badges = format!("New {topic} badges");
        for goal in [topic, &daily] {
            for label in [topic, &daily, &projects, "Daily notes", "Text", &badges] {
                for current in ["on", "off"] {
                    for wanted in ["on", "off"] {
                        let matched = goal == label || (goal == topic && label.contains(topic));
                        let expected = [matched, matched && current == wanted];
                        data.push((classifier_features(goal, label, current, wanted), expected));
                    }
                }
            }
        }
    }
    let mut rng = PythonRandom::new(379);
    let mut heads = [[0.0; 6]; 2];
    for _ in 0..180 {
        rng.shuffle(&mut data);
        for (x, targets) in &data {
            for (head, target) in heads.iter_mut().zip(targets) {
                let sum: f64 = head.iter().zip(x).map(|(a, b)| a * b).sum();
                let p = 1.0 / (1.0 + (-sum).exp());
                for (weight, feature) in head.iter_mut().zip(x) {
                    *weight += 0.08 * (f64::from(*target) - p) * feature;
                }
            }
        }
    }
    let weights = heads.map(|head| head.map(|value| (value * 1_000_000.0).round() / 1_000_000.0));
    assert_eq!(weights, WEIGHTS);
}
