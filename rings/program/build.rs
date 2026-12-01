//! A `devnet` build needs files that only Ben's keys can make. Say which is missing, and how
//! to make it, before the compiler reports a missing include.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=../deployments/devnet");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_DEVNET").is_none() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../deployments/devnet");
    let needed = [
        (
            "deployment.rs",
            "run `whether-ring-setup ids --ring <the ring program's address>`",
        ),
        ("open_vk.rs", "run the circuit setup for `open`"),
        ("fund_vk.rs", "run the circuit setup for `fund`"),
        ("withdraw_vk.rs", "run the circuit setup for `withdraw`"),
        ("open_position_vk.rs", "run the circuit setup for `open_position`"),
        ("close_position_vk.rs", "run the circuit setup for `close_position`"),
        ("margin_vk.rs", "run the circuit setup for `margin`"),
        ("liquidate_vk.rs", "run the circuit setup for `liquidate`"),
        ("end_vk.rs", "run the circuit setup for `end`"),
        ("claim_vk.rs", "run the circuit setup for `claim`"),
        ("audit_vk.rs", "run the circuit setup for `audit`"),
    ];
    let missing: Vec<String> = needed
        .iter()
        .filter(|(file, _)| !dir.join(file).is_file())
        .map(|(file, how)| format!("  rings/deployments/devnet/{file}: {how}"))
        .collect();
    if !missing.is_empty() {
        panic!(
            "the devnet build is missing what Ben's keys make (rings/README.md):\n{}",
            missing.join("\n")
        );
    }
}
