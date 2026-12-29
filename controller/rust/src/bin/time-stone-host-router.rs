use clap::Parser;
use serde_json::json;
use std::io::{self, Read};
use std::process::ExitCode;
use time_stone_controller::host_router::{self, Request};

#[derive(Parser)]
#[command(about = "Host-only route evaluator for disposable Time Stone dry runs")]
struct Cli {
    #[arg(long)]
    enable_host_first: bool,
    #[arg(long)]
    dry_run: bool,
}

fn evaluate() -> Result<serde_json::Value, String> {
    const MAX_REQUEST: u64 = 16384;
    let args = Cli::parse();
    if !args.enable_host_first || !args.dry_run {
        return Err("host-first routing requires explicit opt-in and dry-run".into());
    }
    let mut input = Vec::new();
    let length = io::stdin()
        .take(MAX_REQUEST + 1)
        .read_to_end(&mut input)
        .map_err(|_| "cannot read host request")?;
    if length as u64 > MAX_REQUEST {
        return Err("oversized host request".into());
    }
    let request = serde_json::from_slice(&input).map_err(|_| "invalid host request")?;
    match request {
        Request::Route { observed } => {
            let route = host_router::route(&observed).map_err(|e| e.to_string())?;
            Ok(json!({"route": route}))
        }
        Request::Admit {
            observed,
            current,
            action,
        } => {
            host_router::admit(&observed, &current, &action).map_err(|e| e.to_string())?;
            Ok(json!({"admitted": true}))
        }
        Request::ResolveCalcApproval {
            expected,
            current,
            rows,
        } => {
            let approval = host_router::resolve_calc_approval(&expected, &current, &rows)
                .map_err(|e| e.to_string())?;
            Ok(json!({"approval": approval}))
        }
    }
}

fn main() -> ExitCode {
    match evaluate() {
        Ok(value) => {
            println!("{}", json!({"ok": true, "result": value}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", json!({"ok": false, "error": error}));
            ExitCode::FAILURE
        }
    }
}
