#![forbid(unsafe_code)]

use clap::{Parser, builder::PossibleValuesParser};
use time_stone_controller::preview::{ADAPTERS, SCENARIOS, run_scenario};

const HELP: &str = "usage: time-stone-preview [-h] [--adapter {freefall,hermes}]\n\
                            \x20                         [--scenario {clean,stale-frame,wrong-scope,false-ack,premature-done,post-close-rollback,all}]\n\n\
                            Run the R3 AX controller against an isolated fictional settings app.\n\n\
                            options:\n\
                            \x20 -h, --help            show this help message and exit\n\
                            \x20 --adapter {freefall,hermes}\n\
                            \x20 --scenario {clean,stale-frame,wrong-scope,false-ack,premature-done,post-close-rollback,all}\n";

#[derive(Parser)]
#[command(
    name = "time-stone-preview",
    disable_version_flag = true,
    infer_long_args = true,
    args_override_self = true,
    override_help = HELP,
)]
struct Args {
    #[arg(long, default_value = "freefall", value_parser = PossibleValuesParser::new(ADAPTERS))]
    adapter: String,
    #[arg(long, default_value = "all", value_parser = PossibleValuesParser::new(SCENARIOS.into_iter().chain(["all"])))]
    scenario: String,
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let scenario = args.scenario.as_str();
    let scenarios = if scenario == "all" {
        &SCENARIOS[..]
    } else {
        std::slice::from_ref(&scenario)
    };
    let result = scenarios
        .iter()
        .map(|scenario| run_scenario(&args.adapter, scenario))
        .collect::<Result<Vec<_>, _>>();
    match result {
        Ok(rows) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&rows).expect("scenario result is JSON")
            );
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
