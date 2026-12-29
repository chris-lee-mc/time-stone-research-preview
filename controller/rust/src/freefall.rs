//! Protected Freefall client lifecycle. The actual Freefall client runs in a
//! small isolated helper, with no authority paths or long-lived credentials.

use crate::authority::{
    Inspection, LocalInspection, Mode, Operation, authority_mode, keys, remote_report,
};
use crate::{Error, Result, decision, enrollment, random_bytes, safe_fs};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub const DEFAULT_PYTHON: &str = "/usr/bin/python3";

const CLIENT: &str = include_str!("freefall_client.py");
const MAX_INPUT: usize = 16384;
const MAX_OUTPUT: usize = 4096;

fn trusted_python(path: &Path) -> Result<()> {
    let invalid = Error("provide an absolute path to a trusted Freefall Python interpreter");
    if !path.is_absolute() {
        return Err(invalid);
    }
    let meta = path.metadata().map_err(|_| Error(invalid.0))?;
    let owner = meta.uid();
    if !meta.is_file()
        || (owner != 0 && owner != rustix::process::geteuid().as_raw())
        || meta.mode() & 0o022 != 0
        || meta.mode() & 0o111 == 0
    {
        return Err(invalid);
    }
    Ok(())
}

fn run_client(python: &Path, input: &[u8]) -> Result<Value> {
    let private = tempfile::Builder::new()
        .prefix("time-stone-freefall-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let home = private.path().canonicalize()?;
    let mut command = Command::new(python);
    command
        .args(["-I", "-B", "-c", CLIENT])
        .env_clear()
        .current_dir(&home);
    for variable in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "TMPDIR",
    ] {
        command.env(variable, &home);
    }
    // These are effective profile selectors in Freefall. Pass them to its
    // loader so isolation cannot turn a disallowed override into approval.
    for variable in ["FREEFALL_DECIDER", "FREEFALL_DRY_RUN"] {
        if let Some(value) = std::env::var_os(variable) {
            command.env(variable, value);
        }
    }
    let bytes = crate::process::capture(
        &mut command,
        input,
        MAX_OUTPUT,
        Instant::now() + Duration::from_secs(15),
    )
    .map_err(|_| Error("Freefall inspection unavailable"))?;
    let result: Value = serde_json::from_slice(&bytes)?;
    if !keys(&result, &["ready", "advice", "dry_run", "executed"])
        || !result["ready"].is_boolean()
        || !matches!(result["advice"].as_str(), Some("inspect" | "decline"))
        || result["dry_run"] != true
        || result["executed"] != false
    {
        return Err(Error("Freefall inspection unavailable"));
    }
    Ok(result)
}

fn read_profile(profile: &Path) -> Result<String> {
    if std::env::var_os("FREEFALL_OPENAI_COMPATIBLE_BASE_URL")
        .is_some_and(|value| !value.is_empty())
    {
        return Err(Error(
            "remove the Freefall endpoint override from the inspection process",
        ));
    }
    let profile = safe_fs::read_private(profile)?;
    if profile.len() > MAX_INPUT {
        return Err(Error("use a dedicated Freefall inspection profile"));
    }
    String::from_utf8(profile).map_err(|_| Error("use a dedicated Freefall inspection profile"))
}

struct DeferredInspection<F> {
    initialize: F,
    session: OnceLock<Result<Box<dyn Inspection>>>,
}

impl<F> Inspection for DeferredInspection<F>
where
    F: Fn() -> Result<Box<dyn Inspection>> + Send + Sync,
{
    fn inspect(&self, operation: Operation, grant: &str) -> Value {
        self.inspect_until(
            operation,
            grant,
            Instant::now() + crate::authority::ADVISORY_TIMEOUT,
        )
    }

    fn inspect_until(&self, operation: Operation, grant: &str, deadline: Instant) -> Value {
        if Instant::now() >= deadline {
            return remote_report("refused");
        }
        // The bridge validates the ephemeral token and the complete advisory
        // request before calling this. The shim finishes load_config before
        // making a request, so invalid profiles never load host credentials.
        match self.session.get_or_init(&self.initialize) {
            Ok(authority) => authority.inspect_until(operation, grant, deadline),
            Err(_) => remote_report("refused"),
        }
    }
}

fn inspect(
    initialize: impl Fn() -> Result<Box<dyn Inspection>> + Send + Sync + 'static,
    grant: &str,
    profile: String,
    python: &Path,
) -> Result<Value> {
    let listener = decision::bind(0, grant)?;
    trusted_python(python)?;
    let token = format!("ts1_{}", URL_SAFE_NO_PAD.encode(random_bytes::<32>()?));
    let url = format!("http://{}/v1", listener.local_addr()?);
    let input =
        json!({"base_url": url, "session_token": token, "profile": profile}).to_string() + "\n";
    if input.len() > MAX_INPUT {
        return Err(Error("use a dedicated Freefall inspection profile"));
    }
    let grant = grant.to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let authority = Arc::new(DeferredInspection {
        initialize,
        session: OnceLock::new(),
    });
    let access = decision::Access::Session {
        token,
        authority: authority.clone(),
    };
    let worker = std::thread::Builder::new()
        .spawn(move || decision::serve(listener, grant, access, Some(worker_stop)))?;
    let report = run_client(python, input.as_bytes());
    stop.store(true, Ordering::Release);
    worker
        .join()
        .map_err(|_| Error("Freefall inspection unavailable"))??;
    if let Some(Err(error)) = authority.session.get() {
        return Err(Error(error.0));
    }
    report
}

pub fn inspect_local(
    path: &Path,
    grant: &str,
    profile: &Path,
    credential: &Path,
    python: &Path,
) -> Result<Value> {
    let profile = read_profile(profile)?;
    let path = path.to_owned();
    let credential = credential.to_owned();
    inspect(
        move || {
            if authority_mode(&path)? != Mode::Managed {
                return Err(Error("a managed inspection authority is required"));
            }
            let credential = enrollment::read_credential(&credential)?;
            Ok(Box::new(LocalInspection::new(
                &path,
                "freefall",
                Some(credential),
            )?))
        },
        grant,
        profile,
        python,
    )
}

pub fn inspect_remote(
    endpoint: &str,
    files: &crate::remote::TlsFiles,
    grant: &str,
    profile: &Path,
    python: &Path,
) -> Result<Value> {
    let profile = read_profile(profile)?;
    let endpoint = endpoint.to_owned();
    let files = files.clone();
    inspect(
        move || {
            Ok(Box::new(crate::remote::Client::new(
                &endpoint, &files, "freefall",
            )?))
        },
        grant,
        profile,
        python,
    )
}
