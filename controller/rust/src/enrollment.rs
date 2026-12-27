//! Trusted enrollment operations and credential validation shared by transports.

use crate::authority::{
    Grant, Mode, authenticated, connect, connect_pinned, grant_row, registry, valid_id, version,
};
use crate::safe_fs::{Directory, private_path, read_private};
use crate::{Error, Result, digest, random_bytes};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn credential_hash(credential: Option<&str>) -> Option<String> {
    credential.and_then(|credential| {
        let suffix = credential.strip_prefix("ts1_")?;
        (suffix.len() == 43
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
        .then(|| digest(credential.as_bytes()))
    })
}

fn valid_host(id: &str) -> bool {
    let mut bytes = id.bytes();
    id.len() <= 128
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

pub fn read_credential(path: &Path) -> Result<String> {
    let bytes = read_private(path)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Error("invalid enrollment credential"))?;
    let credential = text.strip_suffix('\n').unwrap_or(text);
    require_credential(credential)?;
    Ok(credential.to_owned())
}

pub fn mint_credential(path: &Path) -> Result<()> {
    let (directory, name) = private_path(path)?;
    let credential = format!("ts1_{}\n", URL_SAFE_NO_PAD.encode(random_bytes::<32>()?));
    directory.write(&name, credential.as_bytes())?;
    directory.sync()
}

fn require_credential(credential: &str) -> Result<String> {
    credential_hash(Some(credential)).ok_or(Error("invalid enrollment credential"))
}

fn operator<T>(
    path: &Path,
    mode: Mode,
    transact: impl FnOnce(&Transaction) -> Result<T>,
) -> Result<T> {
    if mode == Mode::Local {
        return Err(Error("authority authentication mode does not match"));
    }
    let root = Directory::open(path, true)?;
    let (pin, stored_mode) = registry(&root)?;
    // Normal operation never changes the version. Check it without opening
    // SQLite so a command for another authority type leaves its journal alone.
    if stored_mode != mode as u32 {
        return Err(Error("authority authentication mode does not match"));
    }
    let mut connection = connect_pinned(&root, true, true, Some(&pin))?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if version(&transaction)? != mode {
        return Err(Error("authority authentication mode does not match"));
    }
    let value = transact(&transaction)?;
    transaction.commit()?;
    Ok(value)
}

fn issued_grant(connection: &Connection, id: &str) -> Result<Grant> {
    if !valid_id(id) {
        return Err(Error("invalid grant id"));
    }
    grant_row(connection, id)?
        .filter(|row| row.state == "issued")
        .ok_or(Error("an issued grant is required"))
}

fn has_history(connection: &Connection, id: &str) -> Result<bool> {
    Ok(connection
        .query_row("SELECT 1 FROM enrollments WHERE grant_id=?", [id], |_| {
            Ok(())
        })
        .optional()?
        .is_some())
}

fn insert(connection: &Connection, grant: &Grant, host: &str, identity: &str) -> Result<()> {
    if connection
        .query_row(
            "SELECT 1 FROM enrollments WHERE credential_hash=?",
            [identity],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        return Err(Error("credential has already been provisioned"));
    }
    connection.execute(
        "INSERT INTO enrollments (credential_hash, grant_id, host_id, manifest_sha256) VALUES (?, ?, ?, ?)",
        params![identity, grant.id, host, grant.digest],
    )?;
    Ok(())
}

pub(crate) fn enroll_digest(
    path: &Path,
    id: &str,
    host: &str,
    identity: &str,
    mode: Mode,
) -> Result<()> {
    if !valid_host(host) {
        return Err(Error("invalid host identifier"));
    }
    operator(path, mode, |transaction| {
        let grant = issued_grant(transaction, id)?;
        if has_history(transaction, id)? {
            return Err(Error("grant already has enrollment history"));
        }
        insert(transaction, &grant, host, identity)
    })
}

pub(crate) fn rotate_digest(path: &Path, id: &str, identity: &str, mode: Mode) -> Result<()> {
    operator(path, mode, |transaction| {
        let grant = issued_grant(transaction, id)?;
        let current: Option<(String, String)> = transaction
            .query_row(
                "SELECT host_id, manifest_sha256 FROM enrollments WHERE grant_id=? AND revoked=0",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (host, revision) = current.ok_or(Error("an active enrollment is required"))?;
        if revision != grant.digest {
            return Err(Error("grant revision no longer matches its enrollment"));
        }
        transaction.execute(
            "UPDATE enrollments SET revoked=1 WHERE grant_id=? AND revoked=0",
            [id],
        )?;
        insert(transaction, &grant, &host, identity)
    })
}

pub fn enroll(path: &Path, id: &str, host: &str, credential: &str) -> Result<()> {
    enroll_digest(
        path,
        id,
        host,
        &require_credential(credential)?,
        Mode::Managed,
    )
}

pub fn rotate(path: &Path, id: &str, credential: &str) -> Result<()> {
    rotate_digest(path, id, &require_credential(credential)?, Mode::Managed)
}

pub fn revoke(path: &Path, id: &str, mode: Mode) -> Result<()> {
    operator(path, mode, |transaction| {
        issued_grant(transaction, id)?;
        if !has_history(transaction, id)? {
            return Err(Error("grant has no enrollment"));
        }
        transaction.execute(
            "UPDATE enrollments SET revoked=1 WHERE grant_id=? AND revoked=0",
            [id],
        )?;
        Ok(())
    })
}

pub fn recover(path: &Path, mode: Mode) -> Result<()> {
    operator(path, mode, |_| Ok(()))
}

pub fn provision(path: &Path, id: &str, credential_path: &Path, host: Option<&str>) -> Result<()> {
    // Keep the durable staged credential for reconciliation if a later commit fails.
    mint_credential(credential_path)?;
    let credential = read_credential(credential_path)?;
    if let Some(host) = host {
        enroll(path, id, host, &credential)
    } else {
        rotate(path, id, &credential)
    }
}

pub fn status(path: &Path, id: &str, credential: Option<&str>) -> Result<Value> {
    let root = Directory::open(path, true)?;
    let mut connection = connect(&root, false, false)?;
    let transaction = connection.transaction()?;
    if version(&transaction)? != Mode::Managed {
        return Err(Error("a managed authority is required"));
    }
    let grant = issued_grant(&transaction, id)?;
    let row: Option<(String, bool)> = transaction
        .query_row(
            "SELECT host_id, revoked FROM enrollments WHERE grant_id=? ORDER BY revoked LIMIT 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let status = match row {
        None => "unenrolled",
        Some((_, true)) => "revoked",
        Some((_, false)) => "active",
    };
    let mut result = json!({"grant_id": id, "receiver": grant.receiver, "status": status, "host_id": row.map(|row| row.0)});
    if credential.is_some() {
        let active = match credential_hash(credential) {
            Some(identity) => {
                authenticated(&transaction, &identity, id, &grant.receiver)?.is_some()
            }
            None => false,
        };
        result["credential_active"] = json!(active);
    }
    Ok(result)
}
