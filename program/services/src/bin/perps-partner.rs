//! The operator's command for partners, desks and their API keys. It writes the two files the
//! relayer reads and reaches no chain: `perps-partner --help` says what it takes.

use whether_perps_services::cli::{now_ns, run};
use whether_perps_services::partner_admin;

fn main() -> std::process::ExitCode {
    run("perps-partner", |raw| {
        for line in partner_admin::run(raw, now_ns() / 1_000_000_000)? {
            println!("{line}");
        }
        Ok(())
    })
}
