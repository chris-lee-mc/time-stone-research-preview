#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::io::{self, Read};
    use std::path::PathBuf;

    use clap::Parser;
    use serde_json::json;
    use time_stone_controller::document;

    #[derive(Parser)]
    #[command(about = "Local disposable Time Stone release proof document")]
    struct Cli {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        enable_execution: bool,
        #[arg(long)]
        host_key_file: Option<PathBuf>,
        #[arg(long)]
        layout_fixture: bool,
        #[arg(long, conflicts_with = "layout_fixture")]
        approved_layout_fixture: bool,
        #[arg(long)]
        dry_run: bool,
    }

    const MAX_REQUEST_BYTES: u64 = 8192;
    let args = Cli::parse();
    let mut bytes = Vec::new();
    let input = io::stdin()
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut bytes);
    let response = if (args.layout_fixture || args.approved_layout_fixture) && !args.dry_run {
        Err("layout fixture requires explicit dry-run".into())
    } else if !matches!(input, Ok(length) if length as u64 <= MAX_REQUEST_BYTES) {
        Err("document request missing or oversized".into())
    } else {
        serde_json::from_slice(&bytes)
            .map_err(|_| "invalid document command".into())
            .and_then(|command| {
                let fixture = if args.approved_layout_fixture {
                    document::Fixture::ApprovedLayout
                } else if args.layout_fixture {
                    document::Fixture::Layout
                } else {
                    document::Fixture::ReleaseProof
                };
                document::run_fixture(
                    &args.workspace,
                    args.enable_execution,
                    args.host_key_file.as_deref(),
                    command,
                    fixture,
                )
                .map_err(|error| error.to_string())
            })
    };
    match response {
        Ok(result) => {
            println!("{}", json!({"ok": true, "result": result}));
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", json!({"ok": false, "error": error}));
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("The disposable document backend requires Unix");
    std::process::exit(1);
}
