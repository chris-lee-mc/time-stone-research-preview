//! R3 AX settings preview for a cooperating disposable settings application.

mod ax;
mod completion;
mod policy;
mod sqlite;
mod unicode;
mod unicode_data;

pub use ax::{Element, Observation, freefall_ax, hermes_ax};
pub use completion::{CompletionGate, RETRY_SUFFIX, retry_prompt};
pub use policy::{PressCommand, WEIGHTS, classifier_features, classifier_scores, parse_press};
pub use sqlite::{
    ConditionalReceipt, ConditionalSnapshot, ConditionalUpdate, SQLiteConditionalStore,
    SQLiteScopeStore,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use rusqlite::Transaction;
use serde::Serialize;
use serde_json::{Map, Value, json};

use ax::{MAX_ELEMENTS, Table};
use policy::{ground, parse_task};
use sqlite::ScopeProof;

use crate::{Error, Result, random_bytes};

pub const ADAPTERS: [&str; 2] = ["freefall", "hermes"];
pub const SCENARIOS: [&str; 6] = [
    "clean",
    "stale-frame",
    "wrong-scope",
    "false-ack",
    "premature-done",
    "post-close-rollback",
];

struct View {
    observation: Observation,
    snapshot: Table,
    routes: BTreeMap<i32, String>,
    pending_control: Option<String>,
}

impl View {
    fn matches(&self, observation: &Observation) -> bool {
        self.observation.identical(observation)
            && observation.is_bound()
            && self.snapshot == *observation.table
    }
}

pub struct ScopeSession {
    store: SQLiteScopeStore,
    proof: ScopeProof,
    task: String,
    view: Option<View>,
    revoked: bool,
    bound: bool,
}

impl SQLiteScopeStore {
    pub fn enroll(&self, account: &str, record: &str, task: &str) -> Result<ScopeSession> {
        if task.chars().count() > 1000 {
            return Err(Error("Invalid scope task"));
        }
        parse_task(task)?;
        let proof = self
            .read_proof()
            .ok()
            .flatten()
            .filter(|proof| proof.account == account && proof.record == record)
            .ok_or(Error("Application scope enrollment refused"))?;
        Ok(ScopeSession {
            store: self.clone(),
            proof,
            task: task.to_owned(),
            view: None,
            revoked: false,
            bound: false,
        })
    }
}

impl ScopeSession {
    pub fn revoke(&mut self) {
        self.revoked = true;
        self.view = None;
    }

    pub fn current(&mut self) -> bool {
        if self.revoked {
            return false;
        }
        if self.store.read_proof().ok().flatten().as_ref() == Some(&self.proof) {
            return true;
        }
        self.revoke();
        false
    }

    fn make_view(
        &mut self,
        observation: &Observation,
        routes: &BTreeMap<i32, String>,
    ) -> Result<View> {
        if !self.current() || !observation.is_bound() || !(1..=MAX_ELEMENTS).contains(&routes.len())
        {
            return Err(Error("Invalid application view"));
        }
        let mut controls = BTreeSet::new();
        for (handle, control) in routes {
            let element = observation
                .element(*handle)
                .ok_or(Error("Invalid application route"))?;
            let Some((title, role)) = self.proof.controls.get(control) else {
                return Err(Error("Invalid application route"));
            };
            if title != element.name() || *role != element.role || !controls.insert(control) {
                return Err(Error("Application route conflicts with observation"));
            }
        }
        let grounded = ground(&self.task, observation)?;
        if grounded
            .iter()
            .any(|goal| !routes.contains_key(&goal.element.handle))
        {
            return Err(Error("Scope conflict or missing evidence"));
        }
        let pending_control = grounded
            .iter()
            .find(|goal| goal.current != goal.wanted)
            .map(|goal| routes[&goal.element.handle].clone());
        Ok(View {
            observation: observation.clone(),
            snapshot: (*observation.table).clone(),
            routes: routes.clone(),
            pending_control,
        })
    }

    fn observe(&mut self, observation: &Observation, routes: &BTreeMap<i32, String>) -> Result<()> {
        let view = self.make_view(observation, routes);
        let Ok(view) = view else {
            self.revoke();
            return Err(Error("Application view enrollment refused"));
        };
        if let Some(previous) = &self.view
            && observation.frame.seq <= previous.observation.frame.seq
        {
            if previous.matches(observation) && previous.routes == *routes {
                return Ok(());
            }
            self.revoke();
            return Err(Error("Replayed application view"));
        }
        self.view = Some(view);
        Ok(())
    }

    fn resolves(&mut self, observation: &Observation) -> bool {
        if self.current()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.matches(observation))
        {
            return true;
        }
        self.revoke();
        false
    }

    fn allows(&mut self, tx: &Transaction<'_>, before: &ConditionalSnapshot) -> bool {
        if self.revoked
            || before.account != self.proof.account
            || before.record != self.proof.record
        {
            return false;
        }
        let Some(view) = &self.view else {
            return false;
        };
        if view.pending_control.as_deref() != Some(&before.control) {
            return false;
        }
        if !tx.is_autocommit()
            && self.store.proof(tx).ok().flatten().as_ref() == Some(&self.proof)
            && view.matches(&view.observation)
        {
            return true;
        }
        self.revoke();
        false
    }
}

/// The host retains the opaque permit. The visible line alone carries no authority.
pub struct Proposal {
    line: String,
    token: [u8; 16],
}

impl Proposal {
    pub fn line(&self) -> &str {
        &self.line
    }
}

struct Permit {
    token: [u8; 16],
    observation: Observation,
    command: PressCommand,
    update: ConditionalUpdate,
}

#[derive(Debug)]
pub enum ApplyError {
    ProviderError(Error),
    SettingsOutcomeUnverified { operation_id: String },
}

impl ApplyError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ProviderError(_) => "ProviderError",
            Self::SettingsOutcomeUnverified { .. } => "SettingsOutcomeUnverified",
        }
    }
}

impl From<Error> for ApplyError {
    fn from(error: Error) -> Self {
        Self::ProviderError(error)
    }
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProviderError(error) => error.fmt(f),
            Self::SettingsOutcomeUnverified { .. } => f.write_str("Application outcome unverified"),
        }
    }
}

impl std::error::Error for ApplyError {}

pub struct SettingsTurn<'a> {
    scope: &'a mut ScopeSession,
    store: SQLiteConditionalStore,
    started: bool,
    permit: Option<Permit>,
    attempted: Option<ConditionalUpdate>,
}

impl<'a> SettingsTurn<'a> {
    pub fn new(scope: &'a mut ScopeSession, store: SQLiteConditionalStore) -> Result<Self> {
        if scope.bound || !scope.current() {
            return Err(Error("Invalid application scope binding"));
        }
        scope.bound = true;
        Ok(Self {
            scope,
            store,
            started: false,
            permit: None,
            attempted: None,
        })
    }

    pub fn prepare(
        &mut self,
        observation: &Observation,
        routes: &BTreeMap<i32, String>,
    ) -> Result<Proposal> {
        if std::mem::replace(&mut self.started, true) {
            return Err(Error("Start a fresh settings turn"));
        }
        self.scope.observe(observation, routes)?;
        let grounded = ground(&self.scope.task, observation)?;
        let decision = grounded
            .iter()
            .find(|goal| goal.current != goal.wanted)
            .ok_or(Error("Pending setting required"))?;
        let handle = decision.element.handle;
        if routes.len() != observation.table.elements.len() {
            return Err(Error("Incomplete settings surface"));
        }
        let mut snapshots = BTreeMap::new();
        for (handle, control) in routes {
            let row = self
                .store
                .observe(&self.scope.proof.account, &self.scope.proof.record, control)?
                .filter(|row| {
                    observation.element(*handle).and_then(Element::value)
                        == Some(row.value.as_str())
                })
                .ok_or(Error("Application state differs from rendered settings"))?;
            snapshots.insert(*handle, row);
        }
        let target = &snapshots[&handle];
        if snapshots
            .values()
            .any(|s| s.generation != target.generation || s.revision != target.revision)
        {
            return Err(Error("Settings changed during capture"));
        }
        let line = format!("press #{handle}");
        let command = parse_press(&line, observation)?;
        let update = ConditionalUpdate::new(target.clone(), decision.wanted)?;
        let token = random_bytes()?;
        if !self.scope.resolves(observation) {
            return Err(Error("Scope verification refused"));
        }
        self.permit = Some(Permit {
            token,
            observation: observation.clone(),
            command,
            update,
        });
        Ok(Proposal { line, token })
    }

    pub fn apply(
        &mut self,
        proposal: &Proposal,
        current: &Observation,
    ) -> std::result::Result<ConditionalReceipt, ApplyError> {
        self.apply_with(proposal, current, |store, update, scope| {
            store.update(update, |transaction, before| {
                scope.allows(transaction, before)
            })
        })
    }

    fn apply_with(
        &mut self,
        proposal: &Proposal,
        current: &Observation,
        dispatch: impl FnOnce(
            &SQLiteConditionalStore,
            &ConditionalUpdate,
            &mut ScopeSession,
        ) -> Result<Option<ConditionalReceipt>>,
    ) -> std::result::Result<ConditionalReceipt, ApplyError> {
        let permit = self.permit.take().ok_or(Error("No pending setting"))?;
        if !self.scope.resolves(current)
            || !permit.observation.identical(current)
            || permit.token != proposal.token
            || parse_press(proposal.line(), current).ok().as_ref() != Some(&permit.command)
        {
            return Err(Error("Stale setting proposal").into());
        }
        self.attempted = Some(permit.update.clone());
        let unverified = || ApplyError::SettingsOutcomeUnverified {
            operation_id: permit.update.operation_id().to_owned(),
        };
        let receipt = dispatch(&self.store, &permit.update, self.scope)
            .map_err(|_| unverified())?
            .ok_or(Error("Conditional update refused"))?;
        if receipt.0 != permit.update
            || self.checked_receipt(&permit.update).as_ref() != Some(&receipt)
            || self
                .store
                .observe(
                    &permit.update.before().account,
                    &permit.update.before().record,
                    &permit.update.before().control,
                )
                .ok()
                .flatten()
                != Some(receipt.after())
            || !self.scope.current()
        {
            return Err(unverified());
        }
        Ok(receipt)
    }

    pub fn attempted_operation_id(&self) -> Option<&str> {
        self.attempted.as_ref().map(ConditionalUpdate::operation_id)
    }

    pub fn reconcile(
        &self,
        operation_id: &str,
    ) -> std::result::Result<ConditionalReceipt, ApplyError> {
        let update = self
            .attempted
            .as_ref()
            .filter(|update| update.operation_id() == operation_id)
            .ok_or(Error("No matching attempted setting"))?;
        self.checked_receipt(update)
            .ok_or_else(|| ApplyError::SettingsOutcomeUnverified {
                operation_id: operation_id.to_owned(),
            })
    }

    fn checked_receipt(&self, update: &ConditionalUpdate) -> Option<ConditionalReceipt> {
        let before = update.before();
        if before.account != self.scope.proof.account || before.record != self.scope.proof.record {
            return None;
        }
        self.store
            .scoped_receipt(&self.scope.store, update.operation_id())
            .ok()
            .flatten()
            .filter(|receipt| receipt.0 == *update)
    }
}

const TASK: &str = "Set \"Daily reminders\" to on";
const RECORD: &str = "settings";
const OWNER_CONTROL: &str = "owner-reminders";
const GUEST_CONTROL: &str = "guest-reminders";

fn observation(adapter: &str, seq: i32) -> Result<Observation> {
    let table = format!("view-{seq}");
    if adapter == "freefall" {
        freefall_ax(&json!({
            "table": table, "frame_seq": seq, "frame": [160, 90],
            "elements": [{ "n": 1, "title": "Daily reminders", "role": "AXCheckBox",
                           "value": "off", "x": 8, "y": 8, "w": 28, "h": 16 }]
        }))
    } else {
        hermes_ax(
            &json!({
                "mode": "ax", "width": 160, "height": 90, "ax_max_elements": 20,
                "elements": [{ "index": 1, "role": "AXCheckBox", "label": "Daily reminders",
                               "bounds": [8, 8, 28, 16], "element_token": format!("fixture-{seq}"),
                               "attributes": {"enabled": true, "value": "off"} }]
            }),
            seq,
            &table,
        )
    }
}

#[derive(Debug, Serialize)]
pub struct ScenarioResult<'a> {
    pub adapter: &'a str,
    pub scenario: &'a str,
    pub proposal: String,
    pub write_refusal: Option<&'static str>,
    pub premature_done_accepted: Option<bool>,
    pub live_readback_accepted: bool,
    pub status_before_close: Value,
    pub status: Value,
    pub verified: Value,
    pub owner_value: String,
    pub guest_value: String,
}

pub fn run_scenario<'a>(adapter: &'a str, scenario: &'a str) -> Result<ScenarioResult<'a>> {
    if !ADAPTERS.contains(&adapter) || !SCENARIOS.contains(&scenario) {
        return Err(Error("Unknown fixture adapter or scenario"));
    }
    let folder = tempfile::Builder::new()
        .prefix("time-stone-fixture-")
        .tempdir()?;
    let path = std::fs::canonicalize(folder.path())?.join("settings.sqlite");
    let authority = SQLiteScopeStore::create(&path)?;
    let store = SQLiteConditionalStore::create(&path)?;
    for (account, control) in [("owner", OWNER_CONTROL), ("guest", GUEST_CONTROL)] {
        authority.add_account(account)?;
        authority.add_record(
            account,
            RECORD,
            &[(control, "Daily reminders", "AXCheckBox")],
        )?;
        store.add_record(account, RECORD, &[(control, "off")])?;
    }
    authority.activate("owner", RECORD)?;
    let mut scope = authority.enroll("owner", RECORD, TASK)?;
    let mut turn = SettingsTurn::new(&mut scope, store)?;
    let mut current = observation(adapter, 1)?;
    let proposal = turn.prepare(&current, &BTreeMap::from([(1, OWNER_CONTROL.to_owned())]))?;
    let record = Map::from_iter([
        ("status".into(), json!("RUNNING")),
        ("closed".into(), json!(false)),
        ("verified".into(), json!(false)),
    ]);
    let mut gate = CompletionGate::new(record, |_| {
        let reopened = SQLiteConditionalStore::open(&path)?;
        let owner = reopened.observe("owner", RECORD, OWNER_CONTROL)?;
        let guest = reopened.observe("guest", RECORD, GUEST_CONTROL)?;
        Ok(json!(
            owner.is_some_and(|row| row.value == "on")
                && guest.is_some_and(|row| row.value == "off")
        ))
    })?;
    let premature = if scenario == "premature-done" {
        Some(gate.attempt()?)
    } else {
        None
    };
    if scenario == "stale-frame" {
        current = observation(adapter, 2)?;
    } else if scenario == "wrong-scope" {
        authority.activate("guest", RECORD)?;
    }
    let dispatch = if scenario == "false-ack" {
        turn.apply_with(&proposal, &current, |_, update, _| {
            Ok(Some(ConditionalReceipt(update.clone())))
        })
    } else {
        turn.apply(&proposal, &current)
    };
    let live = gate.attempt()?;
    let before_close = gate.record()["status"].clone();
    if live {
        scope.revoke();
        gate.mark_closed();
        if scenario == "post-close-rollback" {
            let reopened = SQLiteConditionalStore::open(&path)?;
            let row = reopened
                .observe("owner", RECORD, OWNER_CONTROL)?
                .ok_or(Error("Missing fixture state"))?;
            if reopened
                .update(&ConditionalUpdate::new(row, "off")?, |_, _| true)?
                .is_none()
            {
                return Err(Error("Fixture rollback refused"));
            }
        }
        gate.post_close()?;
    } else {
        gate.guard_stop();
    }
    let reopened = SQLiteConditionalStore::open(&path)?;
    let owner = reopened
        .observe("owner", RECORD, OWNER_CONTROL)?
        .ok_or(Error("Missing fixture state"))?;
    let guest = reopened
        .observe("guest", RECORD, GUEST_CONTROL)?
        .ok_or(Error("Missing fixture state"))?;
    let record = gate.record();
    Ok(ScenarioResult {
        adapter,
        scenario,
        proposal: proposal.line,
        write_refusal: dispatch.err().map(|err| err.kind()),
        premature_done_accepted: premature,
        live_readback_accepted: live,
        status_before_close: before_close,
        status: record["status"].clone(),
        verified: record["verified"].clone(),
        owner_value: owner.value,
        guest_value: guest.value,
    })
}
