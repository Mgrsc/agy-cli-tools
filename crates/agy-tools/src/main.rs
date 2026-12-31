mod accounts;
mod advisor;
mod agyconfig;
mod cli;
mod compact_tune;
mod db;
mod fs_atomic;
mod indexer;
mod live_quota;
mod oauth;
mod paths;
mod pricing;
mod query;
mod server;
mod service;
mod statusline;
mod ui;
mod update;
mod warmup;

use clap::FromArgMatches;

fn main() {
    let bin_name = cli::invoked_bin_name();
    let matches = cli::build_command(bin_name).get_matches();
    let cli = cli::Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    if let Err(err) = cli::run(cli) {
        let style = ui::Style::stderr();
        eprintln!("{} {err:#}", style.fg_bold("✗ error:", ui::COLOR_RED));
        std::process::exit(1);
    }
}
