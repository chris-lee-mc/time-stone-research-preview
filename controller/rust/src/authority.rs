//! Host storage and the shared read-only inspection authority.

use crate::safe_fs::{self, Directory, MAX_BYTES};
use crate::{Error, Result, ascii_json, digest, random_bytes};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const ADVISORY_TIMEOUT: Duration = Duration::from_secs(4);

const DB: &str = "grants.sqlite3";
const ITEMS: &str = "CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT NOT NULL)";
const CREATE_GRANTS: &str = "CREATE TABLE grants (grant_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, origin TEXT NOT NULL, receiver TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('issued','claimed','inspected')), attempt_id TEXT, receipt TEXT)";
const CREATE_ENROLLMENTS: &str = "CREATE TABLE enrollments (
    credential_hash TEXT PRIMARY KEY,
    grant_id TEXT NOT NULL REFERENCES grants(grant_id),
    host_id TEXT NOT NULL,
    manifest_sha256 TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1))
);
CREATE UNIQUE INDEX active_enrollment ON enrollments(grant_id) WHERE revoked=0";
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];
const MEDIA_FILES: [&str; 4] = [
    "manifest.json",
    "delivery.mp4",
    "captions.srt",
    "contract.json",
];
const MEDIA_NAMES: [&str; 3] = ["delivery.mp4", "captions.srt", "contract.json"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Local = 1,
    Managed = 2,
    Remote = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Verify,
    PlanResume,
}

impl Operation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verify => "verify",
            Self::PlanResume => "plan_resume",
        }
    }

    pub fn expected(self) -> &'static str {
        match self {
            Self::Verify => "verified",
            Self::PlanResume => "would_inspect",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "verify" => Some(Self::Verify),
            "plan_resume" => Some(Self::PlanResume),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct LocalInspection {
    root: PathBuf,
    receiver: String,
    credential: Option<String>,
}

pub trait Inspection: Send + Sync {
    fn inspect(&self, operation: Operation, grant_id: &str) -> Value;

    fn inspect_until(&self, operation: Operation, grant_id: &str, _deadline: Instant) -> Value {
        self.inspect(operation, grant_id)
    }
}

impl LocalInspection {
    pub fn new(
        root: impl Into<PathBuf>,
        receiver: &str,
        credential: Option<String>,
    ) -> Result<Self> {
        if !valid_receiver(receiver) {
            return Err(Error("unknown receiver"));
        }
        Ok(Self {
            root: root.into(),
            receiver: receiver.to_owned(),
            credential,
        })
    }

    pub fn with_credential(&self, credential: String) -> Self {
        Self {
            credential: Some(credential),
            ..self.clone()
        }
    }

    fn preflight(&self, grant: &str, deadline: Instant) -> Value {
        if !valid_id(grant) {
            return refusal("invalid_grant_id", None);
        }
        let checked = || {
            let root = Directory::open(&self.root, true)?;
            self.preflight_at(&root, grant, Some(deadline), None)
        };
        checked().unwrap_or_else(|_| refusal("invalid_or_unavailable", Some(grant)))
    }

    fn preflight_at(
        &self,
        root: &Directory,
        grant: &str,
        deadline: Option<Instant>,
        pin: Option<&Metadata>,
    ) -> Result<Value> {
        let mut connection = connect_with_timeout(root, false, false, pin, deadline)?;
        let transaction = connection.transaction()?;
        let row = match version(&transaction)? {
            Mode::Remote => return Ok(refusal("remote_identity_required", None)),
            Mode::Managed => {
                let enrollment = crate::enrollment::credential_hash(self.credential.as_deref());
                let Some(enrollment) = enrollment else {
                    return Ok(refusal("enrollment_required", None));
                };
                let Some(row) = authenticated(&transaction, &enrollment, grant, &self.receiver)?
                else {
                    return Ok(refusal("enrollment_required", None));
                };
                return check_snapshot(root, &row, deadline);
            }
            Mode::Local if self.credential.is_some() => {
                return Ok(refusal("enrollment_required", None));
            }
            Mode::Local => grant_row(&transaction, grant)?,
        };
        drop(transaction);
        let Some(row) = row else {
            return Ok(refusal("unknown_grant", Some(grant)));
        };
        if row.receiver != self.receiver {
            return Ok(refusal("receiver_mismatch", Some(grant)));
        }
        check_snapshot(root, &row, deadline)
    }
}

impl Inspection for LocalInspection {
    fn inspect(&self, operation: Operation, grant_id: &str) -> Value {
        self.inspect_until(operation, grant_id, Instant::now() + ADVISORY_TIMEOUT)
    }

    fn inspect_until(&self, operation: Operation, grant_id: &str, deadline: Instant) -> Value {
        let deadline = deadline.min(Instant::now() + ADVISORY_TIMEOUT);
        let mut result = self.preflight(grant_id, deadline);
        if operation == Operation::PlanResume {
            result["dry_run"] = json!(true);
            result["executed"] = json!(false);
            if result["status"] == "verified" {
                result["status"] = json!("would_inspect");
            }
        }
        result
    }
}

pub(crate) fn remote_report(status: &str) -> Value {
    json!({"status": status, "dry_run": true, "executed": false})
}

pub(crate) fn inspect_remote(path: &Path, request: Value, peer: &[u8], deadline: Instant) -> Value {
    let deadline = deadline.min(Instant::now() + ADVISORY_TIMEOUT);
    let checked = || -> Result<Value> {
        if peer.is_empty() || !keys(&request, &["operation", "grant_id", "receiver"]) {
            return Err(Error("invalid request"));
        }
        let operation = request["operation"]
            .as_str()
            .and_then(Operation::parse)
            .ok_or(Error("invalid operation"))?;
        let grant = request["grant_id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or(Error("invalid grant"))?;
        let receiver = request["receiver"]
            .as_str()
            .filter(|host| valid_receiver(host))
            .ok_or(Error("invalid receiver"))?;
        let root = Directory::open(path, true)?;
        let mut connection = connect_with_timeout(&root, false, false, None, Some(deadline))?;
        let transaction = connection.transaction()?;
        if version(&transaction)? != Mode::Remote {
            return Err(Error("invalid authority mode"));
        }
        let row = authenticated(&transaction, &digest(peer), grant, receiver)?
            .ok_or(Error("invalid enrollment"))?;
        if check_snapshot(&root, &row, Some(deadline))?["status"] != "verified" {
            return Err(Error("invalid grant"));
        }
        Ok(remote_report(operation.expected()))
    };
    checked().unwrap_or_else(|_| remote_report("refused"))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn valid_receiver(receiver: &str) -> bool {
    matches!(receiver, "hermes" | "freefall")
}

pub(crate) fn keys(value: &Value, names: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == names.len() && names.iter().all(|name| object.contains_key(*name))
    })
}

fn refusal(reason: &str, grant: Option<&str>) -> Value {
    let mut result = json!({"status": "refused", "reason": reason});
    if let Some(grant) = grant {
        result["grant_id"] = json!(grant);
    }
    result
}

fn new_id() -> Result<String> {
    use std::fmt::Write;
    let mut id = String::with_capacity(32);
    for byte in random_bytes::<16>()? {
        write!(id, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(id)
}

fn write_pragmas(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;",
    )?;
    Ok(())
}

fn ensure_same_file(expected: &Metadata, current: &Metadata) -> Result<()> {
    if (expected.dev(), expected.ino()) != (current.dev(), current.ino()) {
        return Err(Error("authority database changed"));
    }
    Ok(())
}

pub(crate) fn registry(root: &Directory) -> Result<(Metadata, u32)> {
    root.private_sqlite(OsStr::new(DB))
}

pub(crate) fn connect(root: &Directory, write: bool, recover: bool) -> Result<Connection> {
    connect_pinned(root, write, recover, None)
}

pub(crate) fn connect_pinned(
    root: &Directory,
    write: bool,
    recover: bool,
    pin: Option<&Metadata>,
) -> Result<Connection> {
    connect_with_timeout(root, write, recover, pin, None)
}

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(Error("inspection deadline expired"))
}

fn connect_with_timeout(
    root: &Directory,
    write: bool,
    recover: bool,
    pin: Option<&Metadata>,
    deadline: Option<Instant>,
) -> Result<Connection> {
    let (before, _) = registry(root)?;
    if let Some(pin) = pin {
        ensure_same_file(pin, &before)?;
    }
    check_authority_sidecars(root, write && recover)?;
    root.check_path()?;
    let mode = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let connection =
        Connection::open_with_flags(root.path().join(DB), mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    let wait = if let Some(deadline) = deadline {
        remaining(deadline)?.min(Duration::from_secs(1))
    } else {
        Duration::from_secs(10)
    };
    connection.busy_timeout(wait)?;
    check_authority_sidecars(root, write && recover)?;
    let (after, _) = registry(root)?;
    root.check_path()?;
    ensure_same_file(&before, &after)?;
    if write {
        write_pragmas(&connection)?;
    } else {
        connection.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    }
    version(&connection)?;
    Ok(connection)
}

fn check_authority_sidecars(root: &Directory, may_recover: bool) -> Result<()> {
    for suffix in SIDECARS {
        let sidecar = format!("{DB}{suffix}");
        if root.exists(OsStr::new(&sidecar))? {
            if !(may_recover && suffix == "-journal") {
                return Err(Error("authority sidecar present"));
            }
            root.private_file(OsStr::new(&sidecar))?;
        }
    }
    Ok(())
}

pub(crate) fn version(connection: &Connection) -> Result<Mode> {
    match connection.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? {
        1 => Ok(Mode::Local),
        2 => Ok(Mode::Managed),
        3 => Ok(Mode::Remote),
        _ => Err(Error("unsupported authority")),
    }
}

pub fn authority_mode(path: &Path) -> Result<Mode> {
    version(&connect(&Directory::open(path, true)?, false, false)?)
}

pub fn initialize(path: &Path, mode: Mode) -> Result<()> {
    let (parent, root) = safe_fs::create_root(path)?;
    root.make_child("grants")?;
    let name = OsStr::new(DB);
    root.write(name, b"")?;
    let created = root.private_file(name)?;
    root.check_path()?;
    let mut connection = Connection::open_with_flags(
        root.path().join(DB),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    root.check_path()?;
    ensure_same_file(&created, &root.private_file(name)?)?;
    write_pragmas(&connection)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(CREATE_GRANTS, [])?;
    if mode != Mode::Local {
        transaction.execute_batch(CREATE_ENROLLMENTS)?;
    }
    transaction.pragma_update(None, "user_version", mode as i64)?;
    transaction.commit()?;
    drop(connection);
    root.check_path()?;
    ensure_same_file(&created, &registry(&root)?.0)?;
    root.sync()?;
    parent.sync()
}

#[derive(Debug)]
pub(crate) struct Grant {
    pub(crate) id: String,
    pub(crate) digest: String,
    pub(crate) origin: String,
    pub(crate) receiver: String,
    pub(crate) state: String,
}

impl Grant {
    fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("grant_id")?,
            digest: row.get("manifest_sha256")?,
            origin: row.get("origin")?,
            receiver: row.get("receiver")?,
            state: row.get("state")?,
        })
    }
}

pub(crate) fn grant_row(connection: &Connection, id: &str) -> Result<Option<Grant>> {
    Ok(connection
        .query_row("SELECT * FROM grants WHERE grant_id=?", [id], Grant::decode)
        .optional()?)
}

pub(crate) fn authenticated(
    connection: &Connection,
    enrollment: &str,
    id: &str,
    receiver: &str,
) -> Result<Option<Grant>> {
    Ok(connection
        .query_row(
            "SELECT grants.* FROM enrollments JOIN grants USING (grant_id)
         WHERE enrollments.credential_hash=? AND enrollments.revoked=0
           AND grants.grant_id=? AND grants.receiver=?
           AND grants.manifest_sha256=enrollments.manifest_sha256",
            params![enrollment, id, receiver],
            Grant::decode,
        )
        .optional()?)
}

type Item = (i64, String);

fn expected_rows(rows: &Value) -> Result<Vec<Item>> {
    let rows = rows
        .as_array()
        .filter(|rows| rows.len() <= 10000)
        .ok_or(Error("invalid expected rows"))?;
    let mut normalized = Vec::with_capacity(rows.len());
    let mut encoded_bytes = 1;
    for row in rows {
        let row = row
            .as_array()
            .filter(|row| row.len() == 2)
            .ok_or(Error("invalid expected row"))?;
        let id = row[0].as_i64().ok_or(Error("invalid expected row"))?;
        let value = row[1]
            .as_str()
            .filter(|value| value.len() <= 65536)
            .ok_or(Error("invalid expected row"))?;
        // Count the compact ASCII encoding before allocating a copy or rendering
        // the manifest. The final manifest check also covers its fixed fields.
        let text_bytes: u64 = value
            .chars()
            .map(|ch| match ch {
                '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
                ' '..='~' => 1,
                scalar if scalar.len_utf16() == 2 => 12,
                _ => 6,
            })
            .sum();
        encoded_bytes += text_bytes + id.to_string().len() as u64 + 6;
        if encoded_bytes > MAX_BYTES {
            return Err(Error("manifest exceeds the verification size limit"));
        }
        normalized.push((id, value.to_owned()));
    }
    normalized.sort_unstable_by_key(|row| row.0);
    if normalized.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(Error("duplicate expected id"));
    }
    Ok(normalized)
}

fn check_sqlite(raw: &[u8], expected: &[Item]) -> Result<()> {
    // SQLite receives the bounded snapshot in memory and never opens its source.
    safe_fs::check_rollback_header(raw)?;
    let mut connection = Connection::open_in_memory()?;
    connection.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    connection.deserialize_read_exact(rusqlite::MAIN_DB, raw, raw.len(), true)?;
    let mut integrity = connection.prepare("PRAGMA integrity_check")?;
    let mut result = integrity.query([])?;
    if result
        .next()?
        .map(|row| row.get::<_, String>(0))
        .transpose()?
        .as_deref()
        != Some("ok")
        || result.next()?.is_some()
    {
        return Err(Error("integrity check failed"));
    }
    let mut schema = connection
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name")?;
    let mut result = schema.query([])?;
    let Some(row) = result.next()? else {
        return Err(Error("unexpected schema"));
    };
    if row.get::<_, String>(0)? != "table"
        || row.get::<_, String>(1)? != "items"
        || row.get::<_, String>(2)? != "items"
        || row.get::<_, String>(3)? != ITEMS
        || result.next()?.is_some()
    {
        return Err(Error("unexpected schema"));
    }
    let mut statement = connection.prepare("SELECT id, value FROM items ORDER BY id")?;
    let mut actual = statement.query([])?;
    for (id, value) in expected {
        let Some(row) = actual.next()? else {
            return Err(Error("rows differ"));
        };
        if row.get::<_, i64>(0)? != *id || row.get::<_, String>(1)? != *value {
            return Err(Error("rows differ"));
        }
    }
    if actual.next()?.is_some() {
        return Err(Error("rows differ"));
    }
    Ok(())
}

fn check_source_sidecars(path: &Path) -> Result<()> {
    for suffix in SIDECARS {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::symlink_metadata(name) {
            Ok(_) => return Err(Error("SQLite sidecar present")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn issuance_root(path: &Path, origin: &str, receiver: &str) -> Result<Directory> {
    if !valid_receiver(origin) || !valid_receiver(receiver) || origin == receiver {
        return Err(Error(
            "origin and receiver must be distinct recognized hosts",
        ));
    }
    let root = Directory::open(path, true)?;
    root.child("grants")?;
    Ok(root)
}

fn store_grant(root: &Directory, manifest: &Value, artifacts: &[(&str, &[u8])]) -> Result<Value> {
    let encoded = ascii_json(manifest) + "\n";
    if encoded.len() as u64 > MAX_BYTES {
        return Err(Error("manifest exceeds the verification size limit"));
    }
    let manifest_digest = digest(encoded.as_bytes());
    let id = manifest["grant_id"]
        .as_str()
        .ok_or(Error("invalid grant ID"))?;
    let grants = root.child("grants")?;
    let directory = grants.make_child(id)?;
    for (name, data) in artifacts {
        directory.write(OsStr::new(name), data)?;
    }
    directory.write(OsStr::new("manifest.json"), encoded.as_bytes())?;
    directory.sync()?;
    grants.sync()?;

    let mut connection = connect(root, true, false)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "INSERT INTO grants VALUES (?, ?, ?, ?, 'issued', NULL, NULL)",
        params![
            id,
            manifest_digest,
            manifest["origin"].as_str(),
            manifest["receiver"].as_str()
        ],
    )?;
    transaction.commit()?;
    Ok(json!({"grant_id": id, "manifest_sha256": manifest_digest, "state": "issued"}))
}

pub fn issue_sqlite(
    path: &Path,
    source: &Path,
    origin: &str,
    receiver: &str,
    expected: Value,
) -> Result<Value> {
    let root = issuance_root(path, origin, receiver)?;
    let expected = expected_rows(&expected)?;
    check_source_sidecars(source)?;
    let raw = safe_fs::read_sqlite_source(source)?;
    check_source_sidecars(source)?;
    check_sqlite(&raw, &expected)?;
    let manifest = json!({
        "version": 1, "grant_id": new_id()?, "origin": origin, "receiver": receiver,
        "action": "inspect", "budget": 1, "artifact_bytes": raw.len(),
        "artifact_sha256": digest(&raw), "expected_rows": expected,
    });
    store_grant(&root, &manifest, &[("artifact.sqlite3", &raw)])
}

pub fn issue_media(
    path: &Path,
    sources: [&Path; 3],
    origin: &str,
    receiver: &str,
) -> Result<Value> {
    let root = issuance_root(path, origin, receiver)?;
    let bytes = sources.map(safe_fs::read_source);
    let [video, captions, contract] = bytes;
    let media = [video?, captions?, contract?];
    crate::media::verify(&media[0], &media[1], &media[2])?;
    let [video, captions, contract] = &media;
    let artifacts = [
        (MEDIA_NAMES[0], video.as_slice()),
        (MEDIA_NAMES[1], captions.as_slice()),
        (MEDIA_NAMES[2], contract.as_slice()),
    ];
    let files = artifacts
        .iter()
        .map(|(name, bytes)| {
            (
                name.to_string(),
                json!({"bytes": bytes.len(), "sha256": digest(bytes)}),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let manifest = json!({
        "version": 2, "grant_id": new_id()?, "origin": origin, "receiver": receiver,
        "action": "inspect", "budget": 1, "kind": "wide_sidecar", "files": files,
    });
    store_grant(&root, &manifest, &artifacts)
}

#[derive(PartialEq)]
enum Artifact {
    Sqlite(Vec<u8>, Vec<Item>),
    Media([Vec<u8>; 3]),
}

#[derive(PartialEq)]
struct Snapshot {
    manifest: Value,
    artifact: Artifact,
}

impl Snapshot {
    fn verify(&self, deadline: Instant) -> Result<()> {
        remaining(deadline)?;
        match &self.artifact {
            Artifact::Sqlite(raw, expected) => check_sqlite(raw, expected)?,
            Artifact::Media([video, captions, contract]) => {
                crate::media::verify_until(video, captions, contract, deadline)?;
            }
        }
        remaining(deadline)?;
        Ok(())
    }

    fn digest(&self) -> &Value {
        match self.artifact {
            Artifact::Sqlite(..) => &self.manifest["artifact_sha256"],
            Artifact::Media(..) => &self.manifest["files"]["delivery.mp4"]["sha256"],
        }
    }
}

fn snapshot(root: &Directory, row: &Grant) -> Result<Snapshot> {
    if !valid_id(&row.id) {
        return Err(Error("invalid grant id"));
    }
    let directory = root.child("grants")?.child(&row.id)?;
    let raw = directory.read(OsStr::new("manifest.json"))?;
    if digest(&raw) != row.digest {
        return Err(Error("manifest digest mismatch"));
    }
    let manifest: Value = serde_json::from_slice(&raw)?;
    if manifest["grant_id"] != row.id
        || manifest["origin"] != row.origin
        || manifest["receiver"] != row.receiver
        || manifest["action"] != "inspect"
        || manifest["budget"].as_i64() != Some(1)
    {
        return Err(Error("invalid manifest"));
    }
    let artifact = match manifest["version"].as_i64() {
        Some(1) => {
            if !keys(
                &manifest,
                &[
                    "version",
                    "grant_id",
                    "origin",
                    "receiver",
                    "action",
                    "budget",
                    "artifact_bytes",
                    "artifact_sha256",
                    "expected_rows",
                ],
            ) || !directory.contains_exactly(&["manifest.json", "artifact.sqlite3"])?
            {
                return Err(Error("invalid manifest"));
            }
            let expected = expected_rows(&manifest["expected_rows"])?;
            if json!(expected) != manifest["expected_rows"] {
                return Err(Error("invalid manifest"));
            }
            let name = OsStr::new("artifact.sqlite3");
            let raw = directory.read_sqlite(name)?;
            if !directory.contains_exactly(&["manifest.json", "artifact.sqlite3"])?
                || manifest["artifact_bytes"].as_u64() != Some(raw.len() as u64)
                || manifest["artifact_sha256"] != digest(&raw)
            {
                return Err(Error("artifact digest mismatch"));
            }
            Artifact::Sqlite(raw, expected)
        }
        Some(2) => {
            if !keys(
                &manifest,
                &[
                    "version", "grant_id", "origin", "receiver", "action", "budget", "kind",
                    "files",
                ],
            ) || manifest["kind"] != "wide_sidecar"
                || !keys(&manifest["files"], &MEDIA_NAMES)
                || !directory.contains_exactly(&MEDIA_FILES)?
            {
                return Err(Error("invalid media manifest"));
            }
            let [video, captions, contract] = MEDIA_NAMES.map(|name| {
                let raw = directory.read(OsStr::new(name))?;
                let entry = &manifest["files"][name];
                if !keys(entry, &["bytes", "sha256"])
                    || entry["bytes"].as_u64() != Some(raw.len() as u64)
                    || entry["sha256"] != digest(&raw)
                {
                    return Err(Error("media digest mismatch"));
                }
                Ok(raw)
            });
            let media = [video?, captions?, contract?];
            if !directory.contains_exactly(&MEDIA_FILES)? {
                return Err(Error("invalid media manifest"));
            }
            Artifact::Media(media)
        }
        _ => return Err(Error("invalid manifest version")),
    };
    directory.check_path()?;
    Ok(Snapshot { manifest, artifact })
}

fn check_snapshot(root: &Directory, row: &Grant, deadline: Option<Instant>) -> Result<Value> {
    if row.state != "issued" {
        return Ok(
            json!({"status": "refused", "reason": "grant_consumed", "grant_id": row.id, "state": row.state}),
        );
    }
    if let Some(deadline) = deadline {
        remaining(deadline)?;
    }
    let snapshot = snapshot(root, row)?;
    if let Some(deadline) = deadline {
        snapshot.verify(deadline)?;
    }
    Ok(
        json!({"status": "verified", "reason": "eligible", "grant_id": row.id, "state": "issued", "manifest_sha256": row.digest}),
    )
}

/// Trusted host operation. Failure after the durable claim leaves it consumed.
pub fn consume(path: &Path, receiver: &str, id: &str, action: &str) -> Result<Value> {
    if action != "inspect" {
        return Err(Error("only inspect is permitted"));
    }
    let inspection = LocalInspection::new(path, receiver, None)?;
    if !valid_id(id) {
        return Ok(refusal("invalid_grant_id", None));
    }
    let load = || -> Result<_> {
        let root = Directory::open(path, true)?;
        let (pin, _) = registry(&root)?;
        let report = inspection.preflight_at(&root, id, None, Some(&pin))?;
        Ok((root, pin, report))
    };
    let Ok((root, pin, preflight)) = load() else {
        return Ok(refusal("invalid_or_unavailable", Some(id)));
    };
    if preflight["status"] != "verified" {
        return Ok(preflight);
    }
    let attempt = new_id()?;
    let Ok(mut connection) = connect_pinned(&root, true, false, Some(&pin)) else {
        return Ok(refusal("invalid_or_unavailable", Some(id)));
    };
    let Ok(transaction) = connection.transaction_with_behavior(TransactionBehavior::Immediate)
    else {
        return Ok(refusal("invalid_or_unavailable", Some(id)));
    };
    match version(&transaction)? {
        Mode::Local => {}
        Mode::Managed => return Ok(refusal("enrollment_required", None)),
        Mode::Remote => return Ok(refusal("remote_identity_required", None)),
    }
    root.check_path()?;
    ensure_same_file(&pin, &registry(&root)?.0)?;
    let updated = transaction.execute(
        "UPDATE grants SET state='claimed', attempt_id=? WHERE grant_id=? AND receiver=? AND state='issued' AND manifest_sha256=?",
        params![attempt, id, receiver, preflight["manifest_sha256"].as_str()],
    )?;
    if updated != 1 {
        return Ok(refusal("grant_consumed", Some(id)));
    }
    transaction.commit()?;

    let row = grant_row(&connection, id)?.ok_or(Error("claim changed"))?;
    if row.state != "claimed"
        || row.receiver != receiver
        || preflight["manifest_sha256"] != row.digest
    {
        return Err(Error("claim changed"));
    }
    let inspected = snapshot(&root, &row)?;
    inspected.verify(Instant::now() + ADVISORY_TIMEOUT)?;
    if snapshot(&root, &row)? != inspected {
        return Err(Error("artifact changed during inspection"));
    }
    let receipt = json!({
        "grant_id": id, "attempt_id": attempt, "action": "inspect", "manifest_sha256": row.digest,
        "artifact_sha256": inspected.digest(), "origin": row.origin, "receiver": receiver, "result": "passed",
    });
    let encoded = ascii_json(&receipt);
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if version(&transaction)? != Mode::Local {
        return Err(Error("claim changed"));
    }
    root.check_path()?;
    ensure_same_file(&pin, &registry(&root)?.0)?;
    let updated = transaction.execute(
        "UPDATE grants SET state='inspected', receipt=? WHERE grant_id=? AND state='claimed' AND attempt_id=? AND manifest_sha256=?",
        params![encoded, id, attempt, row.digest],
    )?;
    if updated != 1 {
        return Err(Error("claim changed"));
    }
    transaction.commit()?;
    Ok(
        json!({"status": "inspected", "receipt": receipt, "receipt_sha256": digest(encoded.as_bytes())}),
    )
}

pub fn seed_demo(path: &Path, receiver: &str) -> Result<Value> {
    let origin = other_receiver(receiver)?;
    let temporary = tempfile::tempdir()?;
    let source = temporary.path().join("draft.sqlite3");
    let connection = Connection::open(&source)?;
    connection.execute(ITEMS, [])?;
    connection.execute(
        "INSERT INTO items VALUES (1, 'draft retained'), (2, 'inspection pending')",
        [],
    )?;
    drop(connection);
    initialize_if_absent(path)?;
    issue_sqlite(
        path,
        &source,
        origin,
        receiver,
        json!([[1, "draft retained"], [2, "inspection pending"]]),
    )
}

pub fn seed_media_demo(path: &Path, receiver: &str) -> Result<Value> {
    let origin = other_receiver(receiver)?;
    let temporary = tempfile::tempdir()?;
    let sources = MEDIA_NAMES.map(|name| temporary.path().join(name));
    crate::media::make_fixture([&sources[0], &sources[1], &sources[2]])?;
    initialize_if_absent(path)?;
    issue_media(
        path,
        [&sources[0], &sources[1], &sources[2]],
        origin,
        receiver,
    )
}

fn initialize_if_absent(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => initialize(path, Mode::Local),
        Err(error) => Err(error.into()),
        Ok(_) => Ok(()),
    }
}

fn other_receiver(receiver: &str) -> Result<&'static str> {
    match receiver {
        "freefall" => Ok("hermes"),
        "hermes" => Ok("freefall"),
        _ => Err(Error("unknown receiver")),
    }
}
