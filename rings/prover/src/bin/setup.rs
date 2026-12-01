use std::process::ExitCode;

fn main() -> ExitCode {
    spr_gnark_ffi_prover::setup_cli::main(&*whether_perps_ring_prover::PROVER)
}
