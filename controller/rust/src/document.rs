//! Local execution backend for disposable native document fixtures.
use std::ffi::OsStr;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::enrollment::{mint_credential, read_credential};
use crate::safe_fs::{Directory, MAX_BYTES, create_root, private_path};
use crate::{Error, Result, digest, random_bytes};

const ARTIFACT: &str = "document.tsdoc.sqlite3";
const JOURNAL: &str = "document.tsdoc.sqlite3-journal";
const OBSERVATION_TTL_MS: i64 = 60_000;
const PERMIT_TTL_MS: i64 = 30_000;
const SCHEMA: &str = "
PRAGMA application_id=1414743089;
PRAGMA user_version=1;
CREATE TABLE document (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    id TEXT NOT NULL UNIQUE, revision INTEGER NOT NULL CHECK (revision>=1),
    state TEXT NOT NULL CHECK (state IN ('draft','approved')),
    title TEXT NOT NULL, body TEXT NOT NULL
) STRICT;
CREATE TABLE enrollment (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    receiver TEXT NOT NULL, credential_sha256 TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0,1))
) STRICT;
CREATE TABLE intents (
    intent_id TEXT PRIMARY KEY NOT NULL,
    document_id TEXT NOT NULL REFERENCES document(id), receiver TEXT NOT NULL,
    operation_id TEXT NOT NULL CHECK(operation_id IN ('approve_draft','restore_draft')),
    before_revision INTEGER NOT NULL, before_sha256 TEXT NOT NULL, expected_sha256 TEXT NOT NULL,
    permit_sha256 TEXT NOT NULL, issued_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending','committed_unverified','verified','cancelled','revoked','expired'))
) STRICT;
CREATE UNIQUE INDEX one_active_intent ON intents ((1))
    WHERE status IN ('pending','committed_unverified');
CREATE TABLE receipts (
    intent_id TEXT PRIMARY KEY NOT NULL REFERENCES intents(intent_id),
    document_id TEXT NOT NULL REFERENCES document(id), operation_id TEXT NOT NULL,
    before_revision INTEGER NOT NULL, after_revision INTEGER NOT NULL CHECK(after_revision=before_revision+1),
    before_sha256 TEXT NOT NULL, after_sha256 TEXT NOT NULL,
    committed_at_ms INTEGER NOT NULL,
    verified_at_ms INTEGER
) STRICT;";
const LAYOUT_APPROVAL_SCHEMA: &str = "
CREATE TABLE layout_approval (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    operation_id TEXT CHECK (operation_id IN ('set_compact','set_spacious'))
) STRICT;
INSERT INTO layout_approval VALUES (1,NULL);
CREATE TRIGGER layout_approval_no_insert BEFORE INSERT ON layout_approval BEGIN
    SELECT RAISE(ABORT, 'layout approval is a fixed row');
END;
CREATE TRIGGER layout_approval_no_delete BEFORE DELETE ON layout_approval BEGIN
    SELECT RAISE(ABORT, 'layout approval is a fixed row');
END;
CREATE TRIGGER layout_approval_changed AFTER UPDATE OF operation_id ON layout_approval
WHEN OLD.operation_id IS NOT NEW.operation_id BEGIN
    UPDATE document SET revision=revision+1 WHERE singleton=1;
END;";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fixture {
    ReleaseProof,
    Layout,
    ApprovedLayout,
}

impl Fixture {
    fn application_id(self) -> i64 {
        match self {
            Self::ReleaseProof => 1414743089,
            Self::Layout => 1414743090,
            Self::ApprovedLayout => 1414743091,
        }
    }

    fn app(self) -> &'static str {
        match self {
            Self::ReleaseProof => "time-stone-release-proof-v1",
            Self::Layout => "time-stone-layout-review-v1",
            Self::ApprovedLayout => "time-stone-approved-layout-v1",
        }
    }

    fn initial(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::ReleaseProof => (
                "draft",
                "Release proof",
                "Synthetic release proof for the disposable Time Stone workflow.",
            ),
            Self::Layout | Self::ApprovedLayout => (
                "balanced",
                "Layout review",
                "Immutable fixture content for the reversible layout review.",
            ),
        }
    }

    fn schema(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::ReleaseProof => SCHEMA.into(),
            Self::Layout | Self::ApprovedLayout => {
                let mut schema = SCHEMA
                    .replace("1414743089", &self.application_id().to_string())
                    .replace("'draft','approved'", "'balanced','compact','spacious'")
                    .replace(
                        "'approve_draft','restore_draft'",
                        "'set_compact','set_spacious','restore_compact','restore_spacious'",
                    );
                if self == Self::ApprovedLayout {
                    schema.push_str(LAYOUT_APPROVAL_SCHEMA);
                }
                schema.into()
            }
        }
    }

    fn accepts(self, operation: Operation) -> bool {
        let fixture = operation.fixture();
        self == fixture || (self == Self::ApprovedLayout && fixture == Self::Layout)
    }

    fn visible_operations(self, db: &Connection, state: &str) -> Result<Vec<Operation>> {
        Ok(match (self, state) {
            (Self::ReleaseProof, "draft") => vec![Operation::ApproveDraft],
            (Self::Layout, "balanced") => vec![Operation::SetCompact, Operation::SetSpacious],
            (Self::ApprovedLayout, "balanced") => match read_layout_approval(db)?.as_deref() {
                Some("set_compact") => vec![Operation::SetCompact],
                Some("set_spacious") => vec![Operation::SetSpacious],
                _ => vec![],
            },
            _ => vec![],
        })
    }

    fn check_approval(self, db: &Connection, operation: Operation) -> Result<()> {
        if self == Self::ApprovedLayout
            && !operation.host_only()
            && read_layout_approval(db)?.as_deref() != Some(operation.as_str())
        {
            return Err(Error("layout action lacks current approval"));
        }
        Ok(())
    }
}

fn read_layout_approval(db: &Connection) -> Result<Option<String>> {
    Ok(db.query_row(
        "SELECT operation_id FROM main.layout_approval WHERE singleton=1",
        [],
        |row| row.get(0),
    )?)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Receiver {
    Local,
    Freefall,
    Hermes,
}

impl Receiver {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Freefall => "freefall",
            Self::Hermes => "hermes",
        }
    }

    fn from_store(value: &str) -> Result<Self> {
        match value {
            "local" => Ok(Self::Local),
            "freefall" => Ok(Self::Freefall),
            "hermes" => Ok(Self::Hermes),
            _ => Err(Error("invalid enrolled receiver")),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    ApproveDraft,
    RestoreDraft,
    SetCompact,
    SetSpacious,
    RestoreCompact,
    RestoreSpacious,
}

impl Operation {
    fn states(self) -> (&'static str, &'static str) {
        match self {
            Self::ApproveDraft => ("draft", "approved"),
            Self::RestoreDraft => ("approved", "draft"),
            Self::SetCompact => ("balanced", "compact"),
            Self::SetSpacious => ("balanced", "spacious"),
            Self::RestoreCompact => ("compact", "balanced"),
            Self::RestoreSpacious => ("spacious", "balanced"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::ApproveDraft => "approve_draft",
            Self::RestoreDraft => "restore_draft",
            Self::SetCompact => "set_compact",
            Self::SetSpacious => "set_spacious",
            Self::RestoreCompact => "restore_compact",
            Self::RestoreSpacious => "restore_spacious",
        }
    }

    fn fixture(self) -> Fixture {
        match self {
            Self::ApproveDraft | Self::RestoreDraft => Fixture::ReleaseProof,
            _ => Fixture::Layout,
        }
    }

    fn host_only(self) -> bool {
        matches!(
            self,
            Self::RestoreDraft | Self::RestoreCompact | Self::RestoreSpacious
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    document_id: String,
    receiver: Receiver,
    operation_id: Operation,
    revision: i64,
    before_sha256: String,
    expected_sha256: String,
    observed_at_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Init {
        receiver: Receiver,
    },
    Observe {},
    RenderHtml {},
    Propose {
        operation_id: Operation,
        revision: i64,
    },
    Authorize {
        plan: Plan,
    },
    Commit {
        intent_id: String,
        permit: String,
        receiver: Receiver,
    },
    Reconcile {
        intent_id: Option<String>,
    },
    Verify {
        intent_id: String,
    },
    Cancel {
        intent_id: String,
    },
    Revoke {},
}

#[derive(Clone, Serialize)]
struct Document {
    id: String,
    revision: i64,
    state: String,
    title: String,
    body: String,
}

impl Document {
    fn read(db: &Connection) -> Result<Self> {
        Ok(db.query_row(
            "SELECT id, revision, state, title, body FROM main.document WHERE singleton=1",
            [],
            |row| {
                Ok(Self {
                    id: row.get(0)?,
                    revision: row.get(1)?,
                    state: row.get(2)?,
                    title: row.get(3)?,
                    body: row.get(4)?,
                })
            },
        )?)
    }

    fn fingerprint(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(self)?))
    }

    fn plan(&self, receiver: Receiver, operation: Operation, observed_at_ms: i64) -> Result<Plan> {
        let (before, after) = operation.states();
        if self.state != before {
            return Err(Error("operation unavailable at current state"));
        }
        let mut expected = self.clone();
        expected.revision = expected
            .revision
            .checked_add(1)
            .ok_or(Error("revision exhausted"))?;
        expected.state = after.to_owned();
        Ok(Plan {
            document_id: self.id.clone(),
            receiver,
            operation_id: operation,
            revision: self.revision,
            before_sha256: self.fingerprint()?,
            expected_sha256: expected.fingerprint()?,
            observed_at_ms,
        })
    }
}

struct Enrollment {
    receiver: Receiver,
    credential_sha256: String,
    revoked: bool,
}

impl Enrollment {
    fn read(db: &Connection) -> Result<Self> {
        let (receiver, credential_sha256, revoked): (String, String, bool) = db.query_row(
            "SELECT receiver, credential_sha256, revoked FROM main.enrollment WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(Self {
            receiver: Receiver::from_store(&receiver)?,
            credential_sha256,
            revoked,
        })
    }

    fn check_host(&self, credential: &str) -> Result<()> {
        if !bool::from(
            self.credential_sha256
                .as_bytes()
                .ct_eq(digest(credential.as_bytes()).as_bytes()),
        ) {
            return Err(Error("host credential denied"));
        }
        Ok(())
    }

    fn check_active(&self, credential: &str) -> Result<()> {
        self.check_host(credential)?;
        if self.revoked {
            return Err(Error("execution enrollment revoked"));
        }
        Ok(())
    }
}

struct Store {
    root: Directory,
    original: rustix::fs::Stat,
    fixture: Fixture,
}

impl Store {
    fn open(path: &Path, fixture: Fixture) -> Result<Self> {
        let root = Directory::open(path, true)?;
        let original = root.stat_private_file(OsStr::new(ARTIFACT))?;
        let store = Self {
            root,
            original,
            fixture,
        };
        store.check_path()?;
        Ok(store)
    }

    fn check_path(&self) -> Result<()> {
        self.root.check_path()?;
        let current = self.root.stat_private_file(OsStr::new(ARTIFACT))?;
        if (current.st_dev, current.st_ino) != (self.original.st_dev, self.original.st_ino)
            || !(0..=MAX_BYTES as i64).contains(&current.st_size)
        {
            return Err(Error("document file changed or exceeds fixture size"));
        }
        // Rollback journals may exist during another writer or recovery.
        if self.root.exists(OsStr::new(JOURNAL))? {
            match self.root.stat_private_file(OsStr::new(JOURNAL)) {
                Ok(journal) if (0..=MAX_BYTES as i64).contains(&journal.st_size) => {}
                Err(_) if !self.root.exists(OsStr::new(JOURNAL))? => {}
                _ => return Err(Error("unsafe document journal")),
            }
        }
        for name in ["document.tsdoc.sqlite3-wal", "document.tsdoc.sqlite3-shm"] {
            if self.root.exists(OsStr::new(name))? {
                return Err(Error("unexpected document sidecar"));
            }
        }
        Ok(())
    }

    fn connect(&self, write: bool) -> Result<Connection> {
        self.check_path()?;
        let db = connection(self.root.path(), write)?;
        let schema: (i64, i64) = db.query_row(
            "SELECT application_id, user_version FROM pragma_application_id(), pragma_user_version()",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let journal: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if schema != (self.fixture.application_id(), 1) || journal != "delete" {
            return Err(Error("unsupported document format"));
        }
        self.check_path()?;
        Ok(db)
    }

    fn write<T>(&self, action: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut db = self.connect(true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.check_path()?;
        let result = action(&tx)?;
        self.check_path()?;
        tx.commit()?;
        Ok(result)
    }

    fn read<T>(&self, action: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut db = self.connect(false)?;
        let tx = db.transaction()?;
        let result = action(&tx)?;
        self.check_path()?;
        Ok(result)
    }
}

fn connection(path: &Path, write: bool) -> Result<Connection> {
    let access = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(
        path.join(ARTIFACT),
        access | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.pragma_update(None, "trusted_schema", false)?;
    db.pragma_update(None, "foreign_keys", true)?;
    if write {
        db.pragma_update(None, "synchronous", "EXTRA")?;
        db.pragma_update(None, "fullfsync", true)?;
    } else {
        db.pragma_update(None, "query_only", true)?;
    }
    Ok(db)
}

fn now_ms() -> Result<i64> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error("invalid host clock"))?
        .as_millis();
    i64::try_from(millis).map_err(|_| Error("invalid host clock"))
}

fn opaque_id() -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<24>()?))
}

fn valid_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn checked_id(value: &str) -> Result<()> {
    if !valid_id(value) {
        return Err(Error("invalid intent identifier"));
    }
    Ok(())
}

fn initialize(
    workspace: &Path,
    key_path: &Path,
    receiver: Receiver,
    fixture: Fixture,
) -> Result<Value> {
    let (key_parent, _) = private_path(key_path)?;
    let workspace = std::path::absolute(workspace)?;
    if key_parent.path().starts_with(&workspace) {
        return Err(Error("host credential must be outside model workspace"));
    }
    let (parent, root) = create_root(&workspace)?;
    mint_credential(key_path)?;
    let credential = read_credential(key_path)?;
    root.write(OsStr::new(ARTIFACT), &[])?;
    let mut db = connection(root.path(), true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(&fixture.schema())?;
    let (state, title, body) = fixture.initial();
    tx.execute(
        "INSERT INTO main.document VALUES (1,?,1,?,?,?)",
        params![opaque_id()?, state, title, body],
    )?;
    tx.execute(
        "INSERT INTO main.enrollment VALUES (1,?,?,0)",
        params![receiver.as_str(), digest(credential.as_bytes())],
    )?;
    tx.commit()?;
    root.sync()?;
    parent.sync()?;
    let store = Store::open(&workspace, fixture)?;
    observe(&store)
}

fn has_active_intent(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.intents
        WHERE status IN ('pending','committed_unverified'))",
        [],
        |row| row.get(0),
    )?)
}

fn observe(store: &Store) -> Result<Value> {
    store.read(|db| {
        let doc = Document::read(db)?;
        let enrollment = Enrollment::read(db)?;
        let operations = if !enrollment.revoked && !has_active_intent(db)? {
            store.fixture.visible_operations(db, &doc.state)?
        } else {
            vec![]
        };
        Ok(json!({
            "app_id": store.fixture.app(), "document_id": doc.id, "receiver": enrollment.receiver,
            "revision": doc.revision, "state": doc.state, "title": doc.title, "body": doc.body,
            "operation_ids": operations
        }))
    })
}

// Standard text escaping for the one read-only HTML presentation.
fn html_text(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_html(store: &Store) -> Result<Value> {
    let observed = observe(store)?;
    let text = |key| observed[key].as_str().ok_or(Error("missing document text"));
    let title = html_text(text("title")?);
    let body = html_text(text("body")?);
    let state = html_text(text("state")?);
    let revision = observed["revision"]
        .as_i64()
        .ok_or(Error("missing document revision"))?;
    let html = format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>{title}</title>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<style>
body {{ background: #edf1f4; color: #162a3c; font: 22px system-ui; padding: 48px; }}
main {{ background: #fff; border: 1px solid #a9b6c1; border-radius: 12px; max-width: 650px; padding: 32px; }}
h1 {{ margin-top: 0; }} dt {{ font-weight: bold; }} dd {{ margin: 0 0 1rem; }}
</style></head>
<body><main><h1>{title}</h1><p>{body}</p><dl>
<dt>State</dt><dd>{state}</dd><dt>Revision</dt><dd>{revision}</dd>
</dl></main></body></html>"#
    );
    Ok(
        json!({"app_id": store.fixture.app(), "document_id": observed["document_id"],
        "revision": revision, "state": observed["state"], "html": html}),
    )
}

fn propose(
    store: &Store,
    operation: Operation,
    revision: i64,
    credential: Option<&str>,
) -> Result<Value> {
    store.read(|db| {
        let doc = Document::read(db)?;
        let enrollment = Enrollment::read(db)?;
        if !store.fixture.accepts(operation) {
            return Err(Error("operation outside fixture profile"));
        }
        if operation.host_only() {
            enrollment.check_active(credential.ok_or(Error("host credential required"))?)?;
        }
        if enrollment.revoked || has_active_intent(db)? || doc.revision != revision {
            return Err(Error("stale observation or execution unavailable"));
        }
        store.fixture.check_approval(db, operation)?;
        check_layout_rollback(db, &doc, operation)?;
        Ok(serde_json::to_value(doc.plan(
            enrollment.receiver,
            operation,
            now_ms()?,
        )?)?)
    })
}

fn check_layout_rollback(db: &Connection, doc: &Document, operation: Operation) -> Result<()> {
    let applied = match operation {
        Operation::RestoreCompact => Operation::SetCompact,
        Operation::RestoreSpacious => Operation::SetSpacious,
        _ => return Ok(()),
    };
    let current_matches_verified_apply: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.receipts
        WHERE document_id=? AND after_revision=? AND after_sha256=?
        AND operation_id=? AND verified_at_ms IS NOT NULL)",
        params![doc.id, doc.revision, doc.fingerprint()?, applied.as_str()],
        |row| row.get(0),
    )?;
    if !current_matches_verified_apply {
        return Err(Error(
            "layout rollback requires the unchanged verified delivery",
        ));
    }
    Ok(())
}

fn authorize(store: &Store, plan: Plan, credential: &str) -> Result<Value> {
    if !store.fixture.accepts(plan.operation_id) {
        return Err(Error("operation outside fixture profile"));
    }
    store.write(|db| {
        let enrollment = Enrollment::read(db)?;
        enrollment.check_active(credential)?;
        let now = now_ms()?;
        if !(now.saturating_sub(OBSERVATION_TTL_MS)..=now).contains(&plan.observed_at_ms) {
            return Err(Error("observation expired"));
        }
        let doc = Document::read(db)?;
        let expected = doc.plan(enrollment.receiver, plan.operation_id, plan.observed_at_ms)?;
        if plan != expected {
            return Err(Error("proposal outside enrolled document, revision, or effect"));
        }
        store.fixture.check_approval(db, plan.operation_id)?;
        check_layout_rollback(db, &doc, plan.operation_id)?;
        if has_active_intent(db)? {
            return Err(Error("prior intent requires reconciliation"));
        }
        let intent = opaque_id()?;
        let permit = URL_SAFE_NO_PAD.encode(random_bytes::<32>()?);
        let expires = now + PERMIT_TTL_MS;
        db.execute("INSERT INTO main.intents VALUES (?,?,?,?,?,?,?,?,?,?,'pending')",
            params![intent, plan.document_id, enrollment.receiver.as_str(), plan.operation_id.as_str(),
                plan.revision, plan.before_sha256, plan.expected_sha256, digest(permit.as_bytes()), now, expires])?;
        Ok(json!({ "intent_id": intent, "permit": permit, "expires_at_ms": expires, "status": "pending" }))
    })
}

struct Intent {
    document_id: String,
    receiver: String,
    operation_id: String,
    revision: i64,
    before_sha256: String,
    expected_sha256: String,
    permit_sha256: String,
    issued_at_ms: i64,
    expires_at_ms: i64,
    status: String,
}

impl Intent {
    fn read(db: &Connection, id: &str) -> Result<Option<Self>> {
        Ok(db
            .query_row(
                "SELECT document_id, receiver, operation_id, before_revision,
            before_sha256, expected_sha256, permit_sha256, issued_at_ms, expires_at_ms, status
            FROM main.intents WHERE intent_id=?",
                [id],
                |row| {
                    Ok(Self {
                        document_id: row.get(0)?,
                        receiver: row.get(1)?,
                        operation_id: row.get(2)?,
                        revision: row.get(3)?,
                        before_sha256: row.get(4)?,
                        expected_sha256: row.get(5)?,
                        permit_sha256: row.get(6)?,
                        issued_at_ms: row.get(7)?,
                        expires_at_ms: row.get(8)?,
                        status: row.get(9)?,
                    })
                },
            )
            .optional()?)
    }

    fn operation(&self) -> Result<Operation> {
        match self.operation_id.as_str() {
            "approve_draft" => Ok(Operation::ApproveDraft),
            "restore_draft" => Ok(Operation::RestoreDraft),
            "set_compact" => Ok(Operation::SetCompact),
            "set_spacious" => Ok(Operation::SetSpacious),
            "restore_compact" => Ok(Operation::RestoreCompact),
            "restore_spacious" => Ok(Operation::RestoreSpacious),
            _ => Err(Error("unknown persisted operation")),
        }
    }
}

#[derive(Serialize)]
struct Receipt {
    intent_id: String,
    document_id: String,
    operation_id: String,
    before_revision: i64,
    after_revision: i64,
    before_sha256: String,
    after_sha256: String,
    committed_at_ms: i64,
    verified_at_ms: Option<i64>,
}

impl Receipt {
    fn read(db: &Connection, id: &str) -> Result<Option<Self>> {
        Ok(db.query_row("SELECT intent_id, document_id, operation_id, before_revision, after_revision,
            before_sha256, after_sha256, committed_at_ms, verified_at_ms FROM main.receipts WHERE intent_id=?",
            [id], |row| Ok(Self {
                intent_id: row.get(0)?, document_id: row.get(1)?, operation_id: row.get(2)?,
                before_revision: row.get(3)?, after_revision: row.get(4)?, before_sha256: row.get(5)?,
                after_sha256: row.get(6)?, committed_at_ms: row.get(7)?, verified_at_ms: row.get(8)?,
            })).optional()?)
    }

    fn matches_document(&self, doc: &Document) -> Result<bool> {
        Ok(self.document_id == doc.id
            && self.after_revision == doc.revision
            && self.after_sha256 == doc.fingerprint()?)
    }

    fn matches_intent(&self, intent: &Intent) -> bool {
        self.document_id == intent.document_id
            && self.operation_id == intent.operation_id
            && self.before_revision == intent.revision
            && self.before_revision.checked_add(1) == Some(self.after_revision)
            && self.before_sha256 == intent.before_sha256
            && self.after_sha256 == intent.expected_sha256
            && (intent.issued_at_ms..intent.expires_at_ms).contains(&self.committed_at_ms)
            && (intent.status == "verified") == self.verified_at_ms.is_some()
    }
}

fn commit(
    store: &Store,
    id: &str,
    permit: &str,
    receiver: Receiver,
    credential: &str,
    before_commit: impl FnOnce(&Connection),
) -> Result<Value> {
    checked_id(id)?;
    if permit.len() != 43 {
        return Err(Error("invalid permit"));
    }
    store.write(|db| {
        let enrollment = Enrollment::read(db)?;
        enrollment.check_active(credential)?;
        let intent = Intent::read(db, id)?.ok_or(Error("unknown intent"))?;
        if receiver != enrollment.receiver || receiver.as_str() != intent.receiver {
            return Err(Error("wrong enrolled receiver"));
        }
        if !bool::from(
            intent
                .permit_sha256
                .as_bytes()
                .ct_eq(digest(permit.as_bytes()).as_bytes()),
        ) {
            return Err(Error("permit denied"));
        }
        if intent.status != "pending" {
            return Err(Error("intent already settled; reconcile before any retry"));
        }
        let now = now_ms()?;
        if !(intent.issued_at_ms..intent.expires_at_ms).contains(&now) {
            return Err(Error(
                "permit expired; cancel or reconcile the pending intent",
            ));
        }
        let doc = Document::read(db)?;
        let operation = intent.operation()?;
        if !store.fixture.accepts(operation) {
            return Err(Error("operation outside fixture profile"));
        }
        let (before, after) = operation.states();
        if doc.id != intent.document_id
            || doc.revision != intent.revision
            || doc.state != before
            || doc.fingerprint()? != intent.before_sha256
        {
            return Err(Error("document changed before commit"));
        }
        store.fixture.check_approval(db, operation)?;
        check_layout_rollback(db, &doc, operation)?;
        if db.execute(
            "UPDATE main.document SET revision=revision+1, state=?
            WHERE singleton=1 AND id=? AND revision=? AND state=?",
            params![after, intent.document_id, intent.revision, before],
        )? != 1
        {
            return Err(Error("document compare-and-set refused"));
        }
        let after = Document::read(db)?;
        if after.fingerprint()? != intent.expected_sha256 {
            return Err(Error("committed state would differ from expected effect"));
        }
        db.execute(
            "INSERT INTO main.receipts VALUES (?,?,?,?,?,?,?,?,NULL)",
            params![
                id,
                intent.document_id,
                intent.operation_id,
                intent.revision,
                after.revision,
                intent.before_sha256,
                intent.expected_sha256,
                now
            ],
        )?;
        db.execute(
            "UPDATE main.intents SET status='committed_unverified' WHERE intent_id=?",
            [id],
        )?;
        before_commit(db);
        if !(intent.issued_at_ms..intent.expires_at_ms).contains(&now_ms()?) {
            return Err(Error("permit expired before save"));
        }
        Ok(json!({"status": "committed_unverified", "intent_id": id, "revision": after.revision}))
    })
}

fn reconcile(store: &Store, id: Option<&str>, credential: &str) -> Result<Value> {
    if let Some(id) = id {
        checked_id(id)?;
    }
    // SQLite may need a writable recovery open after a process dies with a
    // rollback journal. Recover first, then reopen independently for evidence.
    if store.root.exists(OsStr::new(JOURNAL))? {
        store.write(|db| Enrollment::read(db)?.check_host(credential))?;
    }
    store.read(|db| {
        Enrollment::read(db)?.check_host(credential)?;
        let id = match id {
            Some(id) => id.to_owned(),
            None => {
                let active: Option<String> = db.query_row(
                    "SELECT intent_id FROM main.intents WHERE status IN ('pending','committed_unverified')",
                    [], |row| row.get(0),
                ).optional()?;
                let Some(active) = active else {
                    return Ok(json!({"status": "idle"}));
                };
                active
            }
        };
        let Some(intent) = Intent::read(db, &id)? else {
            return Ok(json!({"status": "unknown", "intent_id": id}));
        };
        let receipt = Receipt::read(db, &id)?;
        match &receipt {
            Some(receipt)
                if matches!(intent.status.as_str(), "committed_unverified" | "verified")
                    && receipt.matches_intent(&intent) =>
            {
                Ok(json!({
                    "status": intent.status, "intent_id": id, "receipt": receipt,
                    "current_matches_receipt": receipt.matches_document(&Document::read(db)?)?
                }))
            }
            None if !matches!(intent.status.as_str(), "committed_unverified" | "verified") => {
                let doc = Document::read(db)?;
                let unchanged = doc.id == intent.document_id
                    && doc.revision == intent.revision
                    && doc.fingerprint()? == intent.before_sha256;
                let now = now_ms()?;
                Ok(
                    json!({"status": intent.status, "intent_id": id, "receipt": null,
                        "before_state_matches": unchanged,
                        "permit_current": intent.status == "pending"
                            && (intent.issued_at_ms..intent.expires_at_ms).contains(&now)
                    }),
                )
            }
            _ => Err(Error("intent and receipt do not reconcile")),
        }
    })
}

fn verify(store: &Store, id: &str, credential: &str) -> Result<Value> {
    let receipt = reconcile(store, Some(id), credential)?;
    if receipt
        .get("current_matches_receipt")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Err(Error("independent reopen did not match committed effect"));
    }
    // Recheck the fresh read against the state protected by the write lock
    // before recording a verified checkpoint.
    store.write(|db| {
        Enrollment::read(db)?.check_host(credential)?;
        let intent = Intent::read(db, id)?.ok_or(Error("unknown intent"))?;
        let stored = Receipt::read(db, id)?.ok_or(Error("missing receipt"))?;
        if !matches!(intent.status.as_str(), "committed_unverified" | "verified")
            || !stored.matches_intent(&intent)
            || !stored.matches_document(&Document::read(db)?)?
            || receipt.get("receipt") != Some(&serde_json::to_value(&stored)?)
        {
            return Err(Error("checkpoint changed during verification"));
        }
        if stored.verified_at_ms.is_none() {
            let now = now_ms()?;
            if now < stored.committed_at_ms {
                return Err(Error("host clock moved back during verification"));
            }
            db.execute(
                "UPDATE main.receipts SET verified_at_ms=? WHERE intent_id=?",
                params![now, id],
            )?;
            db.execute(
                "UPDATE main.intents SET status='verified' WHERE intent_id=?",
                [id],
            )?;
        }
        Ok(())
    })?;
    let verified = reconcile(store, Some(id), credential)?;
    if verified
        .get("current_matches_receipt")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Err(Error("document changed after verification"));
    }
    Ok(verified)
}

fn cancel(store: &Store, id: &str, credential: &str) -> Result<Value> {
    checked_id(id)?;
    store.write(|db| {
        Enrollment::read(db)?.check_host(credential)?;
        let intent = Intent::read(db, id)?.ok_or(Error("unknown intent"))?;
        if intent.status != "pending" {
            return Err(Error("only a pending intent can be cancelled"));
        }
        let status = if now_ms()? >= intent.expires_at_ms {
            "expired"
        } else {
            "cancelled"
        };
        db.execute(
            "UPDATE main.intents SET status=? WHERE intent_id=?",
            params![status, id],
        )?;
        Ok(json!({"status": status, "intent_id": id}))
    })
}

fn revoke(store: &Store, credential: &str) -> Result<Value> {
    store.write(|db| {
        Enrollment::read(db)?.check_host(credential)?;
        db.execute("UPDATE main.enrollment SET revoked=1 WHERE singleton=1", [])?;
        db.execute(
            "UPDATE main.intents SET status='revoked' WHERE status='pending'",
            [],
        )?;
        Ok(json!({"status": "revoked"}))
    })
}

pub fn run(
    workspace: &Path,
    enabled: bool,
    key_path: Option<&Path>,
    command: Command,
) -> Result<Value> {
    run_fixture(workspace, enabled, key_path, command, Fixture::ReleaseProof)
}

pub fn run_fixture(
    workspace: &Path,
    enabled: bool,
    key_path: Option<&Path>,
    command: Command,
    fixture: Fixture,
) -> Result<Value> {
    match command {
        Command::Observe {} => return observe(&Store::open(workspace, fixture)?),
        Command::RenderHtml {} => return render_html(&Store::open(workspace, fixture)?),
        Command::Propose {
            operation_id,
            revision,
        } if !operation_id.host_only() => {
            return propose(
                &Store::open(workspace, fixture)?,
                operation_id,
                revision,
                None,
            );
        }
        _ => {}
    }
    if !enabled {
        return Err(Error("document execution is disabled"));
    }
    let key_path = key_path.ok_or(Error("host credential required"))?;
    if let Command::Init { receiver } = command {
        return initialize(workspace, key_path, receiver, fixture);
    }
    let credential = read_credential(key_path)?;
    let store = Store::open(workspace, fixture)?;
    match command {
        Command::Propose {
            operation_id,
            revision,
        } => propose(&store, operation_id, revision, Some(&credential)),
        Command::Authorize { plan } => authorize(&store, plan, &credential),
        Command::Commit {
            intent_id,
            permit,
            receiver,
        } => commit(&store, &intent_id, &permit, receiver, &credential, |_| {}),
        Command::Reconcile { intent_id } => reconcile(&store, intent_id.as_deref(), &credential),
        Command::Verify { intent_id } => verify(&store, &intent_id, &credential),
        Command::Cancel { intent_id } => cancel(&store, &intent_id, &credential),
        Command::Revoke {} => revoke(&store, &credential),
        Command::Init { .. } | Command::Observe {} | Command::RenderHtml {} => {
            unreachable!("handled before host dispatch")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command as Process, Stdio};

    #[test]
    #[ignore = "launched as an abrupt-exit subprocess by the crash recovery test"]
    fn abrupt_child() {
        let input = std::env::var("TIME_STONE_TEST_CRASH_FIXTURE").unwrap();
        let (store_path, key_path, intent_id, permit, phase, approved_layout): (
            String,
            String,
            String,
            String,
            String,
            bool,
        ) = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
        let fixture = if approved_layout {
            Fixture::ApprovedLayout
        } else {
            Fixture::ReleaseProof
        };
        let store = Store::open(Path::new(&store_path), fixture).unwrap();
        let key = read_credential(Path::new(&key_path)).unwrap();
        commit(&store, &intent_id, &permit, Receiver::Local, &key, |db| {
            if phase == "before" {
                db.cache_flush().unwrap();
                std::process::exit(71);
            }
        })
        .unwrap();
        std::process::exit(72);
    }

    #[test]
    fn abrupt_exit_on_both_sides_of_the_transaction_reconciles_after_restart() {
        crash_matrix(Fixture::ReleaseProof, Operation::ApproveDraft, 1);
    }

    #[test]
    fn approved_layout_crash_matrix_reconciles_and_rolls_back() {
        crash_matrix(Fixture::ApprovedLayout, Operation::SetCompact, 2);
    }

    fn crash_matrix(fixture: Fixture, operation: Operation, before_revision: i64) {
        for (phase, expected_status, exit_code, approved) in [
            ("before", "pending", 71, false),
            ("after", "committed_unverified", 72, true),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let parent = temp.path().canonicalize().unwrap();
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
            let workspace = parent.join("work");
            let key_path = parent.join("credential");
            initialize(&workspace, &key_path, Receiver::Local, fixture).unwrap();
            let key = read_credential(&key_path).unwrap();
            let store = Store::open(&workspace, fixture).unwrap();
            let approved_layout = fixture == Fixture::ApprovedLayout;
            if approved_layout {
                set_approval(&store, Some(operation.as_str()));
            }
            let plan = layout_plan(&store, operation, before_revision, None);
            let intent = authorize(&store, plan, &key).unwrap();
            let id = intent["intent_id"].as_str().unwrap();
            let input = parent.join("crash-test-input");
            let args = serde_json::to_vec(&json!([
                workspace,
                key_path,
                id,
                intent["permit"],
                phase,
                approved_layout
            ]))
            .unwrap();
            Directory::open(&parent, true)
                .unwrap()
                .write(input.file_name().unwrap(), &args)
                .unwrap();
            let status = Process::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "document::tests::abrupt_child"])
                .env("TIME_STONE_TEST_CRASH_FIXTURE", &input)
                .stdout(Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(exit_code));
            if phase == "before" {
                assert!(workspace.join(JOURNAL).is_file());
            }
            let reopened = Store::open(&workspace, fixture).unwrap();
            let reconciled = reconcile(&reopened, Some(id), &key).unwrap();
            assert_eq!(reconciled["status"], expected_status);
            assert_eq!(reconciled["receipt"].is_object(), approved);
            if approved {
                assert_eq!(reconciled["current_matches_receipt"], true);
                assert_eq!(verify(&reopened, id, &key).unwrap()["status"], "verified");
            } else {
                assert_eq!(reconciled["before_state_matches"], true);
                assert_eq!(cancel(&reopened, id, &key).unwrap()["status"], "cancelled");
            }
            let observation = observe(&reopened).unwrap();
            assert_eq!(
                observation["revision"],
                before_revision + i64::from(approved)
            );
            if approved && approved_layout {
                let undo = layout_plan(
                    &reopened,
                    Operation::RestoreCompact,
                    before_revision + 1,
                    Some(&key),
                );
                let undo = authorize(&reopened, undo, &key).unwrap();
                let undo_id = undo["intent_id"].as_str().unwrap();
                commit(
                    &reopened,
                    undo_id,
                    undo["permit"].as_str().unwrap(),
                    Receiver::Local,
                    &key,
                    |_| {},
                )
                .unwrap();
                assert_eq!(
                    verify(&reopened, undo_id, &key).unwrap()["status"],
                    "verified"
                );
                assert_eq!(observe(&reopened).unwrap()["state"], "balanced");
            }
        }
    }

    fn set_approval(store: &Store, action: Option<&str>) {
        // Use another connection to simulate the fixture's native editor.
        let db = connection(store.root.path(), true).unwrap();
        assert_eq!(
            db.execute("UPDATE layout_approval SET operation_id=?", [action])
                .unwrap(),
            1
        );
    }

    fn layout_plan(store: &Store, operation: Operation, revision: i64, key: Option<&str>) -> Plan {
        serde_json::from_value(propose(store, operation, revision, key).unwrap()).unwrap()
    }

    #[test]
    fn late_layout_approval_checks_scope_and_detects_a_change_then_revert() {
        let workspace = tempfile::tempdir().unwrap();
        let parent = workspace.path().canonicalize().unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let workspace = parent.join("work");
        let key_path = parent.join("key");
        initialize(
            &workspace,
            &key_path,
            Receiver::Freefall,
            Fixture::ApprovedLayout,
        )
        .unwrap();
        let store = Store::open(&workspace, Fixture::ApprovedLayout).unwrap();
        let key = read_credential(&key_path).unwrap();
        assert!(observe(&Store::open(&workspace, Fixture::Layout).unwrap()).is_err());
        assert_eq!(observe(&store).unwrap()["operation_ids"], json!([]));
        assert!(propose(&store, Operation::SetCompact, 1, None).is_err());
        set_approval(&store, Some("set_compact"));
        assert_eq!(
            observe(&store).unwrap()["operation_ids"],
            json!(["set_compact"])
        );
        assert!(propose(&store, Operation::SetSpacious, 2, None).is_err());

        let old_plan = layout_plan(&store, Operation::SetCompact, 2, None);
        set_approval(&store, None);
        set_approval(&store, Some("set_compact"));
        assert!(authorize(&store, old_plan, &key).is_err());
        let plan = layout_plan(&store, Operation::SetCompact, 4, None);
        let intent = authorize(&store, plan, &key).unwrap();
        let id = intent["intent_id"].as_str().unwrap();
        let permit = intent["permit"].as_str().unwrap();
        set_approval(&store, Some("set_spacious"));
        set_approval(&store, Some("set_compact"));
        assert!(commit(&store, id, permit, Receiver::Freefall, &key, |_| {}).is_err());
        assert_eq!(
            reconcile(&store, Some(id), &key).unwrap()["receipt"],
            Value::Null
        );
        assert_eq!(cancel(&store, id, &key).unwrap()["status"], "cancelled");
        let observation = observe(&store).unwrap();
        assert_eq!(observation["state"], "balanced");
        assert_eq!(observation["revision"], 6);
    }
}
