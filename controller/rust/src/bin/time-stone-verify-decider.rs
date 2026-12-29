#![forbid(unsafe_code)]

#[cfg(unix)]
mod posix {
    use clap::{CommandFactory, Parser, error::ErrorKind};
    use std::path::PathBuf;
    use time_stone_controller::decision;

    #[derive(Parser)]
    #[command(about = "Serve advisory inspection decisions on loopback")]
    struct Args {
        #[arg(long)]
        authority_dir: PathBuf,
        #[arg(long)]
        grant_id: String,
        #[arg(long, default_value = "freefall", value_parser = ["freefall"])]
        receiver: String,
        #[arg(long, default_value_t = 0)]
        port: u16,
        #[arg(
            long,
            required = true,
            help = "Required because all decisions are advisory"
        )]
        dry_run: bool,
    }

    pub(super) fn main() {
        let args = Args::parse();
        if let Err(error) = decision::serve_local(&args.authority_dir, args.grant_id, args.port) {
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
