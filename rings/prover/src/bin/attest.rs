//! The zk-TEE's epoch proof (docs/zk_tee.md): a proof for the witness `zktee witness` wrote, in
//! the form the perps program's `RegisterAttestedQuoter` takes.
//!
//!   whether-perps-attest-prove WITNESS.json OUT.json
//!
//! The proving key is read from `$WHETHER_RING_KEYS/attest/pk.bin`, as the ring's own are. OUT is
//! `{"a": hex, "b": hex, "c": hex, "public_input_hash": hex}`: `a` negated and every point
//! compressed, 32, 64 and 32 bytes.

use std::process::ExitCode;

use whether_perps_ring_prover::{CircuitId, ProofInputMap, PROVER};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (Some(witness), Some(out), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: whether-perps-attest-prove WITNESS.json OUT.json".into());
    };
    let text = std::fs::read_to_string(&witness).map_err(|e| format!("{witness}: {e}"))?;
    let inputs: ProofInputMap = serde_json::from_str(&text).map_err(|e| format!("{witness}: not a witness ({e})"))?;
    let started = std::time::Instant::now();
    let proved = PROVER
        .prove(CircuitId::Attest, &inputs)
        .map_err(|e| format!("the proof failed: {e}"))?;
    if proved.commitment.is_some() {
        return Err("the circuit gave a commitment, which the perps program does not take".into());
    }
    let compressed = proved
        .compress()
        .map_err(|e| format!("the proof could not be compressed: {e}"))?;
    let body = serde_json::json!({
        "a": hex(&compressed.proof_a),
        "b": hex(&compressed.proof_b),
        "c": hex(&compressed.proof_c),
        "public_input_hash": hex(&proved.public_input_hash),
    });
    let part = format!("{out}.part");
    std::fs::write(&part, format!("{body:#}\n")).map_err(|e| format!("{part}: {e}"))?;
    std::fs::rename(&part, &out).map_err(|e| format!("{out}: {e}"))?;
    eprintln!("proved in {:.1}s into {out}", started.elapsed().as_secs_f64());
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("whether-perps-attest-prove: {message}");
            ExitCode::FAILURE
        }
    }
}
