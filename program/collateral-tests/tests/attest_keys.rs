//! The fixed test keys the zk-TEE's fixture proofs were made for (tests/fixtures/attest.json):
//! the desk that registers a quoting key, and the quoting key. Test keys, on a local SVM only.

use solana_keypair::Keypair;
use solana_signer::Signer;

pub const DESK_SECRET: [u8; 32] = [7; 32];
pub const QUOTER_SECRET: [u8; 32] = [9; 32];

#[test]
#[ignore = "prints the addresses the fixture is made for: run with --ignored"]
fn addresses() {
    println!("desk {}", Keypair::new_from_array(DESK_SECRET).pubkey());
    println!("quoter {}", Keypair::new_from_array(QUOTER_SECRET).pubkey());
}
