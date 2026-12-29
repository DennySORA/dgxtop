//! dgxtop: the program that puts the crates of the workspace together.
//!
//! | Started | It is |
//! |---|---|
//! | by itself | the [`monitor`], or its Overview as text where no screen can be drawn |
//! | with `--snapshot-json` | one look at everything ([`snapshot`]) |
//! | with `--events-json` | what went wrong with the machine ([`events`]) |
//! | with `--incident-json` | all recorded readings around one problem ([`events`]) |
//! | with `--export-report` | all about the machine's errors in one package ([`package`]) |
//! | with `--diagnostics-json` | what it finds to read here ([`diagnostics`]) |
//! | with `--version`, `--check-config` | a short answer ([`modes`]) |
//! | by a reader of its own | the process of one adapter ([`sources`]) |

// Nothing depends on the executable: a `pub` item left unused in it is dead.
#![deny(dead_code_pub_in_binary)]

mod cli;
mod diagnostics;
mod events;
mod failure;
mod fast_gpu;
mod modes;
mod monitor;
mod package;
#[cfg(test)]
mod provenance;
mod snapshot;
mod sources;
mod startup;
mod version;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::Cli;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let done = if let Some(adapter) = &cli.adapter_host {
        sources::serve_one(adapter)
    } else if cli.version {
        Ok(modes::print_version(cli.verbose))
    } else if cli.check_config {
        modes::check_config(&cli)
    } else if cli.diagnostics_json {
        diagnostics::print_document(&cli)
    } else if cli.power_json {
        monitor::print_power(&cli)
    } else if cli.events_json {
        events::print_document(&cli)
    } else if let Some(number) = cli.incident_json {
        events::print_incident(&cli, number)
    } else if cli.export_report {
        package::print_path(&cli)
    } else if cli.snapshot_json {
        snapshot::print_document(&cli)
    } else {
        monitor::run(cli)
    };
    done.unwrap_or_else(|failure| failure.tell())
}
