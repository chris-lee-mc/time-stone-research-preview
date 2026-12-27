#![forbid(unsafe_code)]

#[cfg(unix)]
mod posix {
    use clap::{CommandFactory, Parser, error::ErrorKind};
    use std::path::PathBuf;
    use std::process::ExitCode;
    use time_stone_controller::freefall;

    #[derive(Parser)]
    #[command(about = "Open a protected, dry-run Freefall inspection session")]
    struct Args {
        #[arg(long)]
        authority_dir: PathBuf,
        #[arg(long)]
        grant_id: String,
        #[arg(long)]
        profile: PathBuf,
        #[arg(long)]
        credential_file: PathBuf,
        #[arg(
            long,
            default_value = freefall::DEFAULT_PYTHON,
            help = "Absolute path to the interpreter with Freefall installed"
        )]
        freefall_python: PathBuf,
    }

    pub(super) fn main() -> ExitCode {
        let args = Args::parse();
        match freefall::inspect_local(
            &args.authority_dir,
            &args.grant_id,
            &args.profile,
            &args.credential_file,
            &args.freefall_python,
        ) {
            Ok(report) => {
                println!("{report}");
                ExitCode::from(u8::from(
                    report["ready"] != true || report["advice"] != "inspect",
                ))
            }
            Err(error) => Args::command().error(ErrorKind::InvalidValue, error).exit(),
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
