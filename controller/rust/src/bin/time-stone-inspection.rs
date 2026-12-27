#![forbid(unsafe_code)]

#[cfg(unix)]
mod posix {
    use clap::{Parser, Subcommand, ValueEnum};
    use std::path::PathBuf;
    use std::process::ExitCode;
    use time_stone_controller::Result;
    use time_stone_controller::authority::{self, Inspection, LocalInspection, Operation};

    #[derive(Clone, Copy, ValueEnum)]
    enum Receiver {
        Freefall,
        Hermes,
    }

    impl Receiver {
        fn as_str(self) -> &'static str {
            match self {
                Self::Freefall => "freefall",
                Self::Hermes => "hermes",
            }
        }
    }

    #[derive(Parser)]
    #[command(about = "Create an isolated fixture or check it without consuming a grant")]
    struct Args {
        #[arg(long)]
        authority_dir: PathBuf,
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Subcommand)]
    enum Command {
        SeedDemo {
            #[arg(long)]
            receiver: Receiver,
        },
        SeedMediaDemo {
            #[arg(long)]
            receiver: Receiver,
        },
        Verify {
            #[arg(long)]
            receiver: Receiver,
            #[arg(long)]
            grant_id: String,
        },
        PlanResume {
            #[arg(long)]
            receiver: Receiver,
            #[arg(long)]
            grant_id: String,
        },
    }

    fn run(args: Args) -> Result<serde_json::Value> {
        let root = args.authority_dir;
        match args.command {
            Command::SeedDemo { receiver } => authority::seed_demo(&root, receiver.as_str()),
            Command::SeedMediaDemo { receiver } => {
                authority::seed_media_demo(&root, receiver.as_str())
            }
            Command::Verify { receiver, grant_id } => {
                let authority = LocalInspection::new(root, receiver.as_str(), None)?;
                Ok(authority.inspect(Operation::Verify, &grant_id))
            }
            Command::PlanResume { receiver, grant_id } => {
                let authority = LocalInspection::new(root, receiver.as_str(), None)?;
                Ok(authority.inspect(Operation::PlanResume, &grant_id))
            }
        }
    }

    pub(super) fn main() -> ExitCode {
        match run(Args::parse()) {
            Ok(result) => {
                println!("{result}");
                ExitCode::from(u8::from(result["status"] == "refused"))
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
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
