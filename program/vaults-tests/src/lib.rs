//! The vault program on a local SVM, beside the program with collateral. The tests are in
//! `tests/`.

use std::path::PathBuf;

/// The vault program's SBF build (target/deploy/whether_vaults.so).
pub fn program_bytes() -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/deploy/whether_vaults.so");
    std::fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "{}: {error}. Build the program first: ./build-sbf.sh",
            path.display()
        )
    })
}
