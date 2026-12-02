//! `comedy`: dispatches to `comedy_is_art::cli`.

use comedy_is_art::app::Config;
use comedy_is_art::cli;

const USAGE: &str = "usage: comedy [serve | reset-code | backup <file>]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = Config::from_env();
    if let Err(e) = config.validate() {
        eprintln!("error: {e}");
        std::process::exit(2);
    }
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["serve"] => cli::serve(config),
        ["reset-code"] => cli::reset_code::run(&config),
        ["backup", dest] => cli::backup::run(&config, dest),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
