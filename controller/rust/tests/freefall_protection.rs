#![forbid(unsafe_code)]
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use time_stone_controller::authority::{self, Mode};

const PROFILE: &str =
    "decider = \"structured:openai-compatible:time-stone-inspection\"\ndry_run = true\n";
const BAD_PROFILE: &str = "decider = \"wrong\"\ndry_run = true\n";

fn private(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn call(
    mut command: Command,
    python: &Path,
    grant: &str,
    profile: &Path,
    overrides: &[(&str, &str)],
) -> Output {
    command
        .arg("--freefall-python")
        .arg(python)
        .args(["--grant-id", grant])
        .arg("--profile")
        .arg(profile)
        .env_remove("FREEFALL_OPENAI_COMPATIBLE_BASE_URL")
        .env_remove("FREEFALL_DECIDER")
        .env_remove("FREEFALL_DRY_RUN");
    command.envs(overrides.iter().copied());
    command.output().unwrap()
}

fn refused(output: Output, reason: &str) {
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(reason), "{error}");
}

#[test]
fn invalid_and_effectively_overridden_profiles_refuse_before_loading_credentials() {
    let Some(python) = std::env::var_os("TIME_STONE_TEST_FREEFALL_PYTHON") else {
        eprintln!("protected profile test requires TIME_STONE_TEST_FREEFALL_PYTHON and loopback");
        return;
    };
    let python = Path::new(&python);
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = home.join("authority");
    authority::initialize(&root, Mode::Managed).unwrap();
    let grant = authority::seed_demo(&root, "freefall").unwrap();
    let grant = grant["grant_id"].as_str().unwrap();
    let credential = home.join("operand.credential");
    let profile = home.join("freefall.toml");
    let certificate = home.join("fixture.pem");
    private(&credential, "invalid credential");
    private(&certificate, "invalid certificate");

    let local = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_time-stone-freefall-inspection"));
        command
            .arg("--authority-dir")
            .arg(&root)
            .arg("--credential-file")
            .arg(&credential);
        command
    };
    let remote = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_time-stone-remote-inspection"));
        command.args(["freefall", "--endpoint", "https://127.0.0.1:1"]);
        for option in ["--ca", "--cert", "--key"] {
            command.arg(option).arg(&certificate);
        }
        command
    };

    // A valid profile reaches the disposable invalid credential. A rejected
    // profile must exit for the profile error even with the same credential.
    private(&profile, PROFILE);
    refused(
        call(local(), python, grant, &profile, &[]),
        "invalid enrollment credential",
    );
    refused(
        call(remote(), python, grant, &profile, &[]),
        "invalid TLS certificate",
    );

    for text in [
        BAD_PROFILE,
        "decider = \"structured:openai-compatible:time-stone-inspection\"\ndry_run = false\n",
        "decider = \"structured:openai-compatible:time-stone-inspection\"\ndry_run = true\nextra = true\n",
    ] {
        private(&profile, text);
        for command in [local(), remote()] {
            refused(
                call(command, python, grant, &profile, &[]),
                "Freefall inspection unavailable",
            );
        }
    }

    private(&profile, PROFILE);
    for (name, value) in [("FREEFALL_DECIDER", "wrong"), ("FREEFALL_DRY_RUN", "false")] {
        for command in [local(), remote()] {
            refused(
                call(command, python, grant, &profile, &[(name, value)]),
                "Freefall inspection unavailable",
            );
        }
    }
    for command in [local(), remote()] {
        refused(
            call(
                command,
                python,
                grant,
                &profile,
                &[(
                    "FREEFALL_OPENAI_COMPATIBLE_BASE_URL",
                    "http://example.invalid",
                )],
            ),
            "remove the Freefall endpoint override",
        );
    }
    // The native argument guard refuses traversal before starting the shim.
    refused(
        call(local(), python, "../other", &profile, &[]),
        "grant id must be",
    );
    refused(
        call(remote(), python, "../other", &profile, &[]),
        "grant id must be",
    );
    refused(
        call(local(), Path::new("python3"), grant, &profile, &[]),
        "absolute path",
    );
}
