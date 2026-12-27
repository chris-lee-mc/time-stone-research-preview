#![forbid(unsafe_code)]

#[cfg(unix)]
mod posix {
    use clap::{Args, CommandFactory, Parser, Subcommand, error::ErrorKind};
    use serde_json::json;
    use std::net::Ipv4Addr;
    use std::path::PathBuf;
    use std::process::ExitCode;
    use time_stone_controller::Result;
    use time_stone_controller::authority::{Mode, initialize};
    use time_stone_controller::{enrollment, freefall, mcp, remote};

    #[derive(Parser)]
    #[command(about = "Operate or use a mutual-TLS dry-run inspection authority")]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Args)]
    struct Authority {
        #[arg(long)]
        authority_dir: PathBuf,
    }

    #[derive(Args)]
    struct Grant {
        #[command(flatten)]
        authority: Authority,
        #[arg(long)]
        grant_id: String,
    }

    #[derive(Args)]
    struct Tls {
        #[arg(long)]
        ca: PathBuf,
        #[arg(long)]
        cert: PathBuf,
        #[arg(long)]
        key: PathBuf,
    }

    impl From<Tls> for remote::TlsFiles {
        fn from(tls: Tls) -> Self {
            Self {
                ca: tls.ca,
                cert: tls.cert,
                key: tls.key,
            }
        }
    }

    #[derive(Args)]
    struct RemoteClient {
        #[command(flatten)]
        tls: Tls,
        #[arg(long)]
        endpoint: String,
    }

    #[derive(Subcommand)]
    enum Command {
        Init(Authority),
        Enroll {
            #[command(flatten)]
            grant: Grant,
            #[arg(long)]
            host_id: String,
            #[arg(long)]
            cert: PathBuf,
        },
        Rotate {
            #[command(flatten)]
            grant: Grant,
            #[arg(long)]
            cert: PathBuf,
        },
        Revoke(Grant),
        Recover(Authority),
        Serve {
            #[command(flatten)]
            authority: Authority,
            #[command(flatten)]
            tls: Tls,
            #[arg(long, default_value = "127.0.0.1")]
            listen_address: Ipv4Addr,
            #[arg(long, default_value_t = 0)]
            port: u16,
            #[arg(
                long,
                required = true,
                help = "Required because all operations are advisory"
            )]
            dry_run: bool,
        },
        Freefall {
            #[command(flatten)]
            remote: RemoteClient,
            #[arg(long)]
            grant_id: String,
            #[arg(long)]
            profile: PathBuf,
            #[arg(
                long,
                default_value = freefall::DEFAULT_PYTHON,
                help = "Absolute path to the interpreter with Freefall installed"
            )]
            freefall_python: PathBuf,
        },
        Hermes(RemoteClient),
    }

    fn run(command: Command) -> Result<ExitCode> {
        let status = match command {
            Command::Init(args) => {
                initialize(&args.authority_dir, Mode::Remote)?;
                "init"
            }
            Command::Enroll {
                grant,
                host_id,
                cert,
            } => {
                remote::enroll(
                    &grant.authority.authority_dir,
                    &grant.grant_id,
                    &host_id,
                    &cert,
                )?;
                "enroll"
            }
            Command::Rotate { grant, cert } => {
                remote::rotate(&grant.authority.authority_dir, &grant.grant_id, &cert)?;
                "rotate"
            }
            Command::Revoke(grant) => {
                enrollment::revoke(
                    &grant.authority.authority_dir,
                    &grant.grant_id,
                    Mode::Remote,
                )?;
                "revoke"
            }
            Command::Recover(args) => {
                enrollment::recover(&args.authority_dir, Mode::Remote)?;
                "recover"
            }
            Command::Serve {
                authority,
                tls,
                listen_address,
                port,
                ..
            } => {
                remote::serve(&authority.authority_dir, &tls.into(), listen_address, port)?;
                return Ok(ExitCode::SUCCESS);
            }
            Command::Freefall {
                remote,
                grant_id,
                profile,
                freefall_python,
            } => {
                let report = freefall::inspect_remote(
                    &remote.endpoint,
                    &remote.tls.into(),
                    &grant_id,
                    &profile,
                    &freefall_python,
                )?;
                println!("{report}");
                return Ok(ExitCode::from(u8::from(
                    report["ready"] != true || report["advice"] != "inspect",
                )));
            }
            Command::Hermes(remote) => {
                let client = remote::Client::new(&remote.endpoint, &remote.tls.into(), "hermes")?;
                mcp::serve(&client)?;
                return Ok(ExitCode::SUCCESS);
            }
        };
        println!("{}", json!({"status": status, "dry_run": true}));
        Ok(ExitCode::SUCCESS)
    }

    pub(super) fn main() -> ExitCode {
        match run(Cli::parse().command) {
            Ok(exit) => exit,
            Err(error) => Cli::command().error(ErrorKind::InvalidValue, error).exit(),
        }
    }
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    posix::main()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("secure inspection unsupported on this platform");
    std::process::ExitCode::FAILURE
}
