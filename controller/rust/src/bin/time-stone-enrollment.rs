#![forbid(unsafe_code)]

#[cfg(unix)]
mod posix {
    use clap::{CommandFactory, Parser, Subcommand, error::ErrorKind};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use time_stone_controller::Result;
    use time_stone_controller::authority::{Mode, initialize};
    use time_stone_controller::enrollment::{self, read_credential};

    #[derive(Parser)]
    #[command(about = "Manage credentials for a local read-only inspection authority")]
    struct Args {
        #[command(subcommand)]
        command: Command,
    }

    #[derive(clap::Args)]
    struct Authority {
        #[arg(long)]
        authority_dir: PathBuf,
    }

    #[derive(clap::Args)]
    struct Grant {
        #[command(flatten)]
        authority: Authority,
        #[arg(long)]
        grant_id: String,
    }

    #[derive(clap::Args)]
    struct Credential {
        #[arg(long)]
        credential_file: PathBuf,
    }

    #[derive(Subcommand)]
    enum Command {
        Init(Authority),
        Mint(Credential),
        Enroll {
            #[command(flatten)]
            grant: Grant,
            #[command(flatten)]
            credential: Credential,
            #[arg(long)]
            host_id: String,
        },
        Rotate {
            #[command(flatten)]
            grant: Grant,
            #[command(flatten)]
            credential: Credential,
        },
        Provision {
            #[command(flatten)]
            grant: Grant,
            #[command(flatten)]
            credential: Credential,
            #[arg(long)]
            host_id: String,
        },
        Replace {
            #[command(flatten)]
            grant: Grant,
            #[command(flatten)]
            credential: Credential,
        },
        Revoke(Grant),
        Status {
            #[command(flatten)]
            grant: Grant,
            #[arg(long)]
            credential_file: Option<PathBuf>,
        },
        Recover(Authority),
    }

    fn run(command: Command) -> Result<Value> {
        match command {
            Command::Init(args) => {
                initialize(&args.authority_dir, Mode::Managed)?;
                Ok(json!({"status": "initialized", "dry_run_only": true}))
            }
            Command::Mint(args) => {
                enrollment::mint_credential(&args.credential_file)?;
                Ok(json!({"status": "credential_created"}))
            }
            Command::Recover(args) => {
                enrollment::recover(&args.authority_dir, Mode::Managed)?;
                Ok(json!({"status": "authority_available"}))
            }
            Command::Enroll {
                grant,
                credential,
                host_id,
            } => {
                let path = grant.authority.authority_dir;
                let id = grant.grant_id;
                let credential = read_credential(&credential.credential_file)?;
                enrollment::enroll(&path, &id, &host_id, &credential)?;
                enrollment::status(&path, &id, Some(&credential))
            }
            Command::Rotate { grant, credential } => {
                let path = grant.authority.authority_dir;
                let id = grant.grant_id;
                let credential = read_credential(&credential.credential_file)?;
                enrollment::rotate(&path, &id, &credential)?;
                enrollment::status(&path, &id, Some(&credential))
            }
            Command::Provision {
                grant,
                credential,
                host_id,
            } => provision(grant, credential, Some(&host_id)),
            Command::Replace { grant, credential } => provision(grant, credential, None),
            Command::Revoke(grant) => {
                let path = grant.authority.authority_dir;
                let id = grant.grant_id;
                enrollment::revoke(&path, &id, Mode::Managed)?;
                enrollment::status(&path, &id, None)
            }
            Command::Status {
                grant,
                credential_file,
            } => {
                let credential = credential_file
                    .as_deref()
                    .map(read_credential)
                    .transpose()?;
                enrollment::status(
                    &grant.authority.authority_dir,
                    &grant.grant_id,
                    credential.as_deref(),
                )
            }
        }
    }

    fn provision(grant: Grant, credential: Credential, host: Option<&str>) -> Result<Value> {
        let path = grant.authority.authority_dir;
        let id = grant.grant_id;
        enrollment::provision(&path, &id, &credential.credential_file, host)?;
        let credential = read_credential(&credential.credential_file)?;
        enrollment::status(&path, &id, Some(&credential))
    }

    pub(super) fn main() {
        match run(Args::parse().command) {
            Ok(report) => println!("{report}"),
            Err(error) => Args::command().error(ErrorKind::InvalidValue, error).exit(),
        }
    }
}

#[cfg(unix)]
fn main() {
    posix::main()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("secure inspection unsupported on this platform");
    std::process::ExitCode::FAILURE
}
