#![forbid(unsafe_code)]

#[cfg(unix)]
mod posix {
    use clap::{CommandFactory, Parser, error::ErrorKind};
    use std::path::PathBuf;
    use time_stone_controller::Result;
    use time_stone_controller::authority::{LocalInspection, Mode, authority_mode};
    use time_stone_controller::enrollment::read_credential;
    use time_stone_controller::mcp;

    #[derive(Parser)]
    #[command(about = "Serve Hermes read-only inspection over MCP stdio")]
    struct Args {
        #[arg(long)]
        authority_dir: PathBuf,
        #[arg(long)]
        credential_file: Option<PathBuf>,
    }

    fn serve(args: Args) -> Result<()> {
        let mode = authority_mode(&args.authority_dir)?;
        let error = match (mode, args.credential_file.is_some()) {
            (Mode::Remote, _) => Some("remote-only authority requires the mTLS broker"),
            (Mode::Managed, false) => {
                Some("a managed authority requires its enrolled credential file")
            }
            (Mode::Local, true) => Some("a local fixture authority does not use a credential file"),
            (Mode::Managed, true) | (Mode::Local, false) => None,
        };
        if let Some(error) = error {
            Args::command().error(ErrorKind::InvalidValue, error).exit();
        }
        let credential = args
            .credential_file
            .as_deref()
            .map(read_credential)
            .transpose()?;
        let authority = LocalInspection::new(args.authority_dir, "hermes", credential)?;
        mcp::serve(&authority)
    }

    pub(super) fn main() {
        if let Err(error) = serve(Args::parse()) {
            Args::command().error(ErrorKind::InvalidValue, error).exit();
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
