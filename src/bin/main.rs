use yoga_proximity_sensor::{run_loop, run_tests, Args};
use clap::Parser;

fn main() {
    let args = Args::parse();
    if args.test {
        run_tests();
    } else {
        run_loop(args);
    }
}