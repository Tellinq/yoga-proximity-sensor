use std::{fs, process::ExitCode};

use clap::Parser;
use yoga_book_modes::conf;
use yoga_proximity_sensor::{config::Config, run_loop, run_tests, Args, Cmd};

fn main() -> ExitCode {
    let args = Args::parse();
    match &args.command {
        Some(Cmd::Status) => {
            print!("{}", conf::status(&args.state_path()));
        }
        Some(Cmd::Set { key, value }) => {
            let path = args.config_path();
            let text = fs::read_to_string(&path).unwrap_or_default();
            let written = Config::set(&text, key, value)
                .and_then(|changed| conf::write_atomic(&path, &changed).map_err(|err| err.to_string()));
            if let Err(err) = written {
                eprintln!("prox: {err}");
                return ExitCode::FAILURE;
            }
        }
        None if args.test => run_tests(),
        None => run_loop(args),
    }
    ExitCode::SUCCESS
}
