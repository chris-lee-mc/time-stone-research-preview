use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

use super::ax::{MAX_ELEMENTS, MAX_TEXT, domain};
use super::unicode::{printable, whitespace};
use crate::{Error, Result, random_bytes};

const SCOPE_SCHEMA: &str = "
CREATE TABLE ff_scope_store (id TEXT PRIMARY KEY NOT NULL);
CREATE TABLE ff_scope_accounts (account TEXT PRIMARY KEY NOT NULL, generation TEXT NOT NULL);
CREATE TABLE ff_scope_records (
    account TEXT NOT NULL REFERENCES ff_scope_accounts(account),
    record TEXT NOT NULL, generation TEXT NOT NULL, PRIMARY KEY (account, record)
);
CREATE TABLE ff_scope_controls (
    control TEXT PRIMARY KEY NOT NULL, account TEXT NOT NULL, record TEXT NOT NULL,
    title TEXT NOT NULL, role TEXT NOT NULL,
    FOREIGN KEY (account, record) REFERENCES ff_scope_records(account, record)
);
CREATE INDEX ff_scope_controls_by_record ON ff_scope_controls(account, record, control);
CREATE TABLE ff_scope_active (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    account TEXT NOT NULL, record TEXT NOT NULL, generation TEXT NOT NULL,
    FOREIGN KEY (account, record) REFERENCES ff_scope_records(account, record)
);";

const CONDITIONAL_SCHEMA: &str = "
CREATE TABLE conditional_records (
    account TEXT NOT NULL,
    record TEXT NOT NULL,
    generation TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (typeof(revision) = 'integer' AND revision >= 0),
    PRIMARY KEY (account, record)
);
CREATE TABLE conditional_controls (
    account TEXT NOT NULL,
    record TEXT NOT NULL,
    control TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (account, record, control),
    FOREIGN KEY (account, record) REFERENCES conditional_records ON DELETE CASCADE
);
CREATE TABLE conditional_receipts (
    operation_id TEXT PRIMARY KEY NOT NULL,
    account TEXT NOT NULL,
    record TEXT NOT NULL,
    control TEXT NOT NULL,
    generation TEXT NOT NULL,
    prior_revision INTEGER NOT NULL,
    prior_value TEXT NOT NULL,
    value TEXT NOT NULL
);";

fn opaque_id() -> Result<String> {
    use std::fmt::Write;
    let mut bytes = random_bytes::<16>()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(32);
    for value in bytes {
        write!(id, "{value:02x}").expect("writing to a String cannot fail");
    }
    Ok(id)
}

fn nonempty(text: &str) -> bool {
    !text.trim_matches(whitespace).is_empty()
}

fn valid_scope_text(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= MAX_TEXT
        && text.chars().all(printable)
        && text
            .split(whitespace)
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            == text
}

fn scope_key(key: &str) -> Result<&str> {
    if valid_scope_text(key) {
        Ok(key)
    } else {
        Err(Error("Invalid scope identifier"))
    }
}

fn open_db(path: &Path, flags: OpenFlags, timeout: Duration) -> Result<Connection> {
    // Resolve parent aliases such as macOS /var while leaving SQLite to
    // enforce SQLITE_OPEN_NOFOLLOW on the selected database file itself.
    let name = path.file_name().ok_or(Error("Invalid SQLite path"))?;
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let path = fs::canonicalize(parent)?.join(name);
    let db = Connection::open_with_flags(
        path,
        flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(timeout)?;
    db.pragma_update(None, "trusted_schema", false)?;
    if flags.contains(OpenFlags::SQLITE_OPEN_READ_ONLY) {
        db.pragma_update(None, "query_only", true)?;
    } else {
        db.pragma_update(None, "fullfsync", true)?;
    }
    // Match the reference's connection configuration. The provisioning
    // operations below explicitly enable foreign-key enforcement.
    db.pragma_update(None, "foreign_keys", false)?;
    Ok(db)
}

fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)?;
    Ok(())
}

#[cfg(unix)]
#[derive(Clone, Debug)]
struct FileIdentity {
    dev: u64,
    inode: u64,
}

#[cfg(unix)]
impl FileIdentity {
    fn open(path: &Path) -> Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(Error("Unavailable scope store"));
        }
        Ok(Self {
            dev: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn matches(&self, path: &Path) -> Result<bool> {
        let current = Self::open(path)?;
        Ok(self.dev == current.dev && self.inode == current.inode)
    }
}

#[cfg(windows)]
#[derive(Clone, Debug)]
struct FileIdentity {
    handle: std::sync::Arc<fs::File>,
}

#[cfg(windows)]
impl FileIdentity {
    fn open(path: &Path) -> Result<Self> {
        // On Windows SQLite readers and writers can share this file. A direct
        // delete or replacement requires FILE_SHARE_DELETE, which we withhold.
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path)?;
        if !handle.metadata()?.is_file() {
            return Err(Error("Unavailable scope store"));
        }
        Ok(Self {
            handle: std::sync::Arc::new(handle),
        })
    }

    fn matches(&self, path: &Path) -> Result<bool> {
        let pinned = self.handle.metadata()?;
        let current = fs::symlink_metadata(path)?;
        // Stable std does not expose Windows volume serial or file index.
        // Pair the pinned handle and timestamp with canonical path and the
        // application store ID in same_store.
        Ok(current.is_file() && pinned.creation_time() == current.creation_time())
    }
}

fn store_ids(db: &Connection) -> Result<Vec<String>> {
    let mut statement = db.prepare("SELECT id FROM main.ff_scope_store LIMIT 2")?;
    let ids = statement
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ScopeProof {
    pub(super) account: String,
    pub(super) record: String,
    active_generation: String,
    account_generation: String,
    record_generation: String,
    pub(super) controls: BTreeMap<String, (String, String)>,
}

#[derive(Clone, Debug)]
pub struct SQLiteScopeStore {
    path: PathBuf,
    file: FileIdentity,
    id: String,
}

impl SQLiteScopeStore {
    pub fn create(path: &Path) -> Result<Self> {
        create_private_file(path)?;
        let mut db = Self::connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(SCOPE_SCHEMA)?;
        tx.execute("INSERT INTO ff_scope_store VALUES (?)", [opaque_id()?])?;
        tx.commit()?;
        Self::open(path)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let path = fs::canonicalize(path)?;
        let file = FileIdentity::open(&path)?;
        let db = Self::connect(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let ids = store_ids(&db)?;
        let [id] = ids.as_slice() else {
            return Err(Error("Unavailable scope store"));
        };
        if !valid_scope_text(id) || !file.matches(&path)? {
            return Err(Error("Unavailable scope store"));
        }
        Ok(Self {
            path,
            file,
            id: id.clone(),
        })
    }

    fn connect(path: &Path, flags: OpenFlags) -> Result<Connection> {
        open_db(path, flags, Duration::from_millis(50))
    }

    fn same_store(&self, db: &Connection) -> Result<bool> {
        let mut statement = db.prepare("PRAGMA database_list")?;
        let databases = statement.query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?;
        for database in databases {
            let (name, path) = database?;
            if name == "main" {
                #[cfg(windows)]
                let path = fs::canonicalize(path)?;
                return Ok(Path::new(&path) == self.path
                    && self.file.matches(&self.path)?
                    && store_ids(db)? == [self.id.as_str()]
                    && self.file.matches(&self.path)?);
            }
        }
        Ok(false)
    }

    fn write(&self, update: impl FnOnce(&Transaction<'_>) -> Result<()>) -> Result<()> {
        let mut db = Self::connect(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.same_store(&tx)? {
            return Err(Error("Scope store changed"));
        }
        update(&tx)?;
        if !self.file.matches(&self.path)? {
            return Err(Error("Scope store changed"));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_account(&self, account: &str) -> Result<()> {
        let account = scope_key(account)?;
        self.write(|db| {
            db.execute(
                "INSERT INTO ff_scope_accounts VALUES (?, ?)",
                params![account, opaque_id()?],
            )?;
            Ok(())
        })
    }

    pub fn add_record(
        &self,
        account: &str,
        record: &str,
        controls: &[(&str, &str, &str)],
    ) -> Result<()> {
        let (account, record) = (scope_key(account)?, scope_key(record)?);
        if !(1..=MAX_ELEMENTS).contains(&controls.len())
            || controls.iter().any(|(control, title, role)| {
                !valid_scope_text(control) || !valid_scope_text(title) || domain(role).is_empty()
            })
        {
            return Err(Error("Invalid scope controls"));
        }
        self.write(|db| {
            db.execute(
                "INSERT INTO ff_scope_records VALUES (?, ?, ?)",
                params![account, record, opaque_id()?],
            )?;
            for (control, title, role) in controls {
                db.execute(
                    "INSERT INTO ff_scope_controls VALUES (?, ?, ?, ?, ?)",
                    params![control, account, record, title, role],
                )?;
            }
            Ok(())
        })
    }

    pub fn activate(&self, account: &str, record: &str) -> Result<()> {
        let (account, record) = (scope_key(account)?, scope_key(record)?);
        self.write(|db| {
            db.execute(
                "INSERT OR REPLACE INTO ff_scope_active VALUES (1, ?, ?, ?)",
                params![account, record, opaque_id()?],
            )?;
            Ok(())
        })
    }

    pub fn deactivate(&self) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM ff_scope_active", [])?;
            Ok(())
        })
    }

    pub fn rotate_account(&self, account: &str) -> Result<()> {
        let account = scope_key(account)?;
        self.write(|db| {
            if db.execute(
                "UPDATE ff_scope_accounts SET generation = ? WHERE account = ?",
                params![opaque_id()?, account],
            )? != 1
            {
                return Err(Error("Unknown scope account"));
            }
            db.execute("DELETE FROM ff_scope_active WHERE account = ?", [account])?;
            Ok(())
        })
    }

    pub fn rotate_record(&self, account: &str, record: &str) -> Result<()> {
        let (account, record) = (scope_key(account)?, scope_key(record)?);
        self.write(|db| {
            if db.execute(
                "UPDATE ff_scope_records SET generation = ? WHERE account = ? AND record = ?",
                params![opaque_id()?, account, record],
            )? != 1
            {
                return Err(Error("Unknown scope record"));
            }
            db.execute(
                "DELETE FROM ff_scope_active WHERE account = ? AND record = ?",
                params![account, record],
            )?;
            Ok(())
        })
    }

    pub(super) fn proof(&self, db: &Connection) -> Result<Option<ScopeProof>> {
        if !self.same_store(db)? {
            return Ok(None);
        }
        let mut active_statement = db.prepare(
            "SELECT active.account, active.record, active.generation, account.generation, record.generation
             FROM main.ff_scope_active AS active
             JOIN main.ff_scope_accounts AS account ON account.account = active.account
             JOIN main.ff_scope_records AS record ON record.account = active.account AND record.record = active.record
             WHERE active.singleton = 1 LIMIT 2"
        )?;
        let active_rows: Vec<[String; 5]> = active_statement
            .query_map([], |row| {
                Ok([
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ])
            })?
            .collect::<rusqlite::Result<_>>()?;
        let [
            [
                account,
                record,
                active_generation,
                account_generation,
                record_generation,
            ],
        ] = active_rows.as_slice()
        else {
            return Ok(None);
        };
        if ![
            account,
            record,
            active_generation,
            account_generation,
            record_generation,
        ]
        .into_iter()
        .all(|text| valid_scope_text(text))
        {
            return Ok(None);
        }
        let mut control_statement = db.prepare(
            "SELECT control, title, role FROM main.ff_scope_controls
             WHERE account = ? AND record = ? ORDER BY control LIMIT ?",
        )?;
        let controls: BTreeMap<String, (String, String)> = control_statement
            .query_map(params![account, record, MAX_ELEMENTS as i32 + 1], |row| {
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if !(1..=MAX_ELEMENTS).contains(&controls.len())
            || controls.iter().any(|(control, (title, role))| {
                !valid_scope_text(control) || !valid_scope_text(title) || domain(role).is_empty()
            })
            || !self.file.matches(&self.path)?
        {
            return Ok(None);
        }
        Ok(Some(ScopeProof {
            account: account.clone(),
            record: record.clone(),
            active_generation: active_generation.clone(),
            account_generation: account_generation.clone(),
            record_generation: record_generation.clone(),
            controls,
        }))
    }

    pub(super) fn read_proof(&self) -> Result<Option<ScopeProof>> {
        let mut db = Self::connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.transaction()?;
        self.proof(&tx)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionalSnapshot {
    pub account: String,
    pub record: String,
    pub control: String,
    pub generation: String,
    pub revision: i64,
    pub value: String,
}

impl ConditionalSnapshot {
    fn validate(&self) -> Result<()> {
        if ![
            &self.account,
            &self.record,
            &self.control,
            &self.generation,
            &self.value,
        ]
        .into_iter()
        .all(|text| nonempty(text))
        {
            return Err(Error("Incomplete conditional state"));
        }
        if self.revision < 0 {
            return Err(Error("Invalid conditional revision"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionalUpdate {
    before: ConditionalSnapshot,
    value: String,
    operation_id: String,
}

impl ConditionalUpdate {
    pub fn new(before: ConditionalSnapshot, value: &str) -> Result<Self> {
        Self::with_operation_id(before, value, &opaque_id()?)
    }

    pub fn with_operation_id(
        before: ConditionalSnapshot,
        value: &str,
        operation_id: &str,
    ) -> Result<Self> {
        before.validate()?;
        if !nonempty(value)
            || !nonempty(operation_id)
            || value == before.value
            || before.revision == i64::MAX
        {
            return Err(Error("Invalid conditional update"));
        }
        Ok(Self {
            before,
            value: value.to_owned(),
            operation_id: operation_id.to_owned(),
        })
    }

    pub fn before(&self) -> &ConditionalSnapshot {
        &self.before
    }

    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionalReceipt(pub ConditionalUpdate);

impl ConditionalReceipt {
    pub fn after(&self) -> ConditionalSnapshot {
        ConditionalSnapshot {
            revision: self.0.before.revision + 1,
            value: self.0.value.clone(),
            ..self.0.before.clone()
        }
    }
}

#[derive(Clone, Debug)]
pub struct SQLiteConditionalStore {
    pub(super) path: PathBuf,
}

impl SQLiteConditionalStore {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            path: std::path::absolute(path)?,
        })
    }

    fn connect(&self, flags: OpenFlags) -> Result<Connection> {
        open_db(&self.path, flags, Duration::from_secs(5))
    }

    pub fn create(path: &Path) -> Result<Self> {
        let store = Self::open(path)?;
        match create_private_file(&store.path) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
        let mut db = store.connect(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(CONDITIONAL_SCHEMA)?;
        tx.commit()?;
        Ok(store)
    }

    pub fn add_record(&self, account: &str, record: &str, controls: &[(&str, &str)]) -> Result<()> {
        if !nonempty(account)
            || !nonempty(record)
            || controls.is_empty()
            || controls
                .iter()
                .any(|(control, value)| !nonempty(control) || !nonempty(value))
        {
            return Err(Error("Invalid conditional record"));
        }
        let mut db = self.connect(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO conditional_records VALUES (?, ?, ?, 0)",
            params![account, record, opaque_id()?],
        )?;
        for (control, value) in controls {
            tx.execute(
                "INSERT INTO conditional_controls VALUES (?, ?, ?, ?)",
                params![account, record, control, value],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn observe_in(
        db: &Connection,
        account: &str,
        record: &str,
        control: &str,
    ) -> Result<Option<ConditionalSnapshot>> {
        let snapshot = db
            .query_row(
                "SELECT r.generation, r.revision, c.value FROM main.conditional_records r
             JOIN main.conditional_controls c USING (account, record)
             WHERE r.account=? AND r.record=? AND c.control=?",
                params![account, record, control],
                |row| {
                    Ok(ConditionalSnapshot {
                        account: account.to_owned(),
                        record: record.to_owned(),
                        control: control.to_owned(),
                        generation: row.get(0)?,
                        revision: row.get(1)?,
                        value: row.get(2)?,
                    })
                },
            )
            .optional()?;
        if let Some(snapshot) = &snapshot {
            snapshot.validate()?;
        }
        Ok(snapshot)
    }

    pub fn observe(
        &self,
        account: &str,
        record: &str,
        control: &str,
    ) -> Result<Option<ConditionalSnapshot>> {
        if ![account, record, control].into_iter().all(nonempty) {
            return Ok(None);
        }
        Self::observe_in(
            &self.connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?,
            account,
            record,
            control,
        )
    }

    /// Authorize and compare through the same immediate transaction that
    /// inserts the receipt, updates the control, and advances the revision.
    pub fn update(
        &self,
        update: &ConditionalUpdate,
        authorized: impl FnOnce(&Transaction<'_>, &ConditionalSnapshot) -> bool,
    ) -> Result<Option<ConditionalReceipt>> {
        let before = &update.before;
        let mut db = self.connect(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if Self::observe_in(&tx, &before.account, &before.record, &before.control)?.as_ref()
            != Some(before)
            || !authorized(&tx, before)
        {
            return Ok(None);
        }
        let recorded = tx.execute(
            "INSERT INTO main.conditional_receipts VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (operation_id) DO NOTHING",
            params![
                update.operation_id,
                before.account,
                before.record,
                before.control,
                before.generation,
                before.revision,
                before.value,
                update.value
            ],
        )?;
        if recorded != 1 {
            return Ok(None);
        }
        let changed = tx.execute(
            "UPDATE main.conditional_controls SET value=? WHERE account=? AND record=? AND control=? AND value=?",
            params![update.value, before.account, before.record, before.control, before.value],
        )?;
        let versioned = tx.execute(
            "UPDATE main.conditional_records SET revision=revision+1
             WHERE account=? AND record=? AND generation=? AND revision=?",
            params![
                before.account,
                before.record,
                before.generation,
                before.revision
            ],
        )?;
        if changed != 1 || versioned != 1 {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(ConditionalReceipt(update.clone())))
    }

    pub fn receipt(&self, operation_id: &str) -> Result<Option<ConditionalReceipt>> {
        if !nonempty(operation_id) {
            return Ok(None);
        }
        Self::receipt_in(
            &self.connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?,
            operation_id,
        )
    }

    pub(super) fn scoped_receipt(
        &self,
        scope: &SQLiteScopeStore,
        operation_id: &str,
    ) -> Result<Option<ConditionalReceipt>> {
        let mut db = self.connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.transaction()?;
        if !scope.same_store(&tx)? {
            return Ok(None);
        }
        let receipt = Self::receipt_in(&tx, operation_id)?;
        if !scope.same_store(&tx)? {
            return Ok(None);
        }
        Ok(receipt)
    }

    fn receipt_in(db: &Connection, operation_id: &str) -> Result<Option<ConditionalReceipt>> {
        let row = db
            .query_row(
                "SELECT account, record, control, generation, prior_revision, prior_value, value
             FROM main.conditional_receipts WHERE operation_id=?",
                [operation_id],
                |row| {
                    Ok((
                        ConditionalSnapshot {
                            account: row.get(0)?,
                            record: row.get(1)?,
                            control: row.get(2)?,
                            generation: row.get(3)?,
                            revision: row.get(4)?,
                            value: row.get(5)?,
                        },
                        row.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(before, value)| {
            ConditionalUpdate::with_operation_id(before, &value, operation_id)
                .map(ConditionalReceipt)
        })
        .transpose()
    }
}
