//! What the SVM tests of the program with collateral share: its SBF build, the Python fill
//! cases and the Python collateral cases.

use serde::Deserialize;
use std::{fs, path::PathBuf};
pub use whether_fill::Quoting;

/// The program's SBF build with the zk-TEE's insecure test key
/// (target/deploy/test/whether_perps_collateral.so), for the attestation's tests alone.
pub fn program_with_test_key() -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../target/deploy/test/whether_perps_collateral.so");
    fs::read(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing: build it with ./build-sbf.sh",
            path.display()
        )
    })
}

/// The tranche fund's SBF build (target/deploy/whether_tranches.so).
pub fn tranches_program() -> Vec<u8> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/deploy/whether_tranches.so");
    fs::read(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing: build it with ./build-sbf.sh",
            path.display()
        )
    })
}

/// The program's SBF build (target/deploy/whether_perps_collateral.so).
pub fn program() -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../target/deploy/whether_perps_collateral.so");
    fs::read(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing: build it with ./build-sbf.sh",
            path.display()
        )
    })
}

#[derive(Deserialize)]
pub struct Tenor {
    pub tenor: String,
    pub fair: f64,
    pub daily_move: f64,
}

#[derive(Deserialize)]
pub struct Listed {
    pub market: String,
    pub floor: Option<f64>,
    pub tenors: Vec<Tenor>,
}

/// The price snapshot `python -m wat snapshot` writes for the Aomi app.
#[derive(Deserialize)]
pub struct Prices {
    pub quoting: Quoting,
    pub markets: Vec<Listed>,
}

/// One trade priced by `wat/impact.py`.
#[derive(Deserialize)]
pub struct Case {
    pub market: String,
    pub tenor: String,
    pub inventory: f64,
    pub size: f64,
    pub filled: f64,
    pub refused: f64,
    pub price: Option<f64>,
}

pub fn prices() -> Prices {
    serde_json::from_str(include_str!("../../../tests/fixtures/fills/prices.json"))
        .expect("prices.json")
}

pub fn cases() -> Vec<Case> {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/fills/fill_cases.json"
    ))
    .expect("fill_cases.json")
}

/// The collateral rules' cases, as `python -m wat collateral` writes them: each has the rule's
/// name, its inputs and what the reference gives.
pub fn collateral_cases() -> Vec<serde_json::Value> {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/collateral_cases.json"
    ))
    .expect("collateral_cases.json")
}

/// A number as the program holds it: `one` to the unit, to the nearest whole.
pub fn scaled(value: f64, one: i64) -> i64 {
    (value * one as f64).round() as i64
}
