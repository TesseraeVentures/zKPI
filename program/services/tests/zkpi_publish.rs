//! The zKPI price file through the platform's publisher and the house's link, against the
//! program's SBF build on an SVM in this process (`./build-sbf.sh` first). Each perp is listed
//! with the collar of its card, in terms eight bytes longer than a weather market's, and the
//! house's curve in it is read with that cap (`docs/zkpi_program.md`, part A). Nothing here
//! touches a cluster.

mod common;

use common::*;
use maker_run::link::Outgoing;
use maker_state::Key;
use serde_json::{json, Value};
use solana_signer::Signer;
use whether_perps_collateral::state::TermsAccount;
use whether_perps_services::chain::Chain;
use whether_perps_services::client::Snapshot;
use whether_perps_services::numbers::USDC;

/// The file `python -m zkpi fair` wrote for epoch 1098, from Solana mainnet's own readings
/// and Trillium's history.
const FILE: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/fair_values.json");

/// Numbers for the three perps: the plan's margins of 20 and 5 moves at every tenor, and its
/// fee of eight hundredths of a percent of notional.
fn numbers() -> Value {
    json!({
        "move_value": 10,
        "margins": {"default": [20, 5]},
        "penalty": 0.5, "min_close_share": 0.2, "min_left": 0.1,
        "mark_max_move": 20, "fee_of_notional": 0.0008,
        "skew_scale": 100, "skew_cap": 0,
        "bound_max_inventory": 1000, "bound_slot_cap": 500,
    })
}

/// The file with one row's cap set to `cap`, or taken out.
fn with_cap(market: &str, cap: Option<f64>) -> Vec<u8> {
    let mut raw: Value = serde_json::from_slice(FILE).unwrap();
    let row = raw["rows"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["market"] == market)
        .unwrap();
    row["cap"] = cap.map_or(Value::Null, Value::from);
    serde_json::to_vec(&raw).unwrap()
}

#[test]
fn each_perp_is_listed_with_its_collar_and_its_cap_is_never_changed() {
    let mut stage = Stage::new("zkpi-collar");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    let paths = stage.paths();
    // the house has decided its first update, as on a first start
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(FILE),
        },
    );
    let report = publish_with(&stage, &mut svm, FILE, &numbers());
    assert_eq!(
        (report.listed, report.published, report.failed.len()),
        (3, 3, 0),
        "{:?}",
        report.failed
    );
    // the link opens each market for the house and sends its update
    assert_eq!(stage.link().step(&mut svm, T0, true).unwrap().0, 1);

    let snapshot = Snapshot::markets(&mut svm, &stage.program).unwrap();
    let registry = registry(&paths);
    let house = stage.house.pubkey();
    for (market, floor, cap, index) in [
        ("SOL-REV-PERP", 0, 2_400_000_000i64, 427_336_257),
        ("JITO-MEV-PERP", 0, 11_000_000_000, 1_478_442_565),
        ("SOL-APY-PERP", 4_100_000, 7_200_000, 5_044_975),
    ] {
        let id = registry.id(&Key::new(market, "7E")).unwrap();
        let terms = snapshot.terms_of(id).unwrap();
        assert_eq!(
            (terms.floor, terms.cap),
            (Some(floor), Some(cap)),
            "{market}"
        );
        // the reference is the index to the last digit, and so is the first mark
        assert_eq!(terms.published.reference_fair, index, "{market}");
        assert_eq!(terms.mark, Some(index), "{market}");
        let account = svm.account(&stage.program.terms(id)).unwrap().unwrap();
        assert_eq!(account.data.len(), TermsAccount::CAPPED, "{market}");
        // The house's curve as the services read it carries the market's cap, as each fill on
        // the chain does. Its own account holds none.
        let read = snapshot
            .markets
            .iter()
            .map(|(_, held)| held)
            .find(|held| held.maker == house.to_bytes() && (held.market, held.days) == id)
            .unwrap();
        assert_eq!(read.state.settings.cap, Some(cap), "{market}");
        assert_eq!(read.state.settings.floor, Some(floor), "{market}");
        assert_eq!(read.state.fair, index, "{market}");
        assert_eq!(
            market_of(&mut svm, &stage, id).state.settings.cap,
            None,
            "{market}"
        );
    }

    // the same file again: nothing to do
    let again = publish_with(&stage, &mut svm, FILE, &numbers());
    assert_eq!((again.listed, again.published, again.unchanged), (0, 0, 3));
    // A market's cap is set when it is listed. A file that gives it another, or none, is not
    // this market's: the row is refused and the others go on.
    for (cap, said) in [
        (Some(2500.0), "a cap of 2500000000 millionths"),
        (None, "no cap"),
    ] {
        let other = publish_with(&stage, &mut svm, &with_cap("SOL-REV-PERP", cap), &numbers());
        assert_eq!((other.listed, other.unchanged), (0, 2));
        let [(market, tenor, reason)] = other.failed.as_slice() else {
            panic!("{:?}", other.failed);
        };
        assert_eq!((market.as_str(), tenor.as_str()), ("SOL-REV-PERP", "7E"));
        assert!(
            reason.contains("listed with a cap of 2400000000 millionths") && reason.contains(said),
            "{reason}"
        );
    }
    clear(&stage.folder);
}

/// The house's market account as the chain holds it.
fn market_of(
    chain: &mut dyn Chain,
    stage: &Stage,
    id: whether_perps_services::client::Id,
) -> whether_perps_collateral::state::MakerMarket {
    market(chain, &stage.program, &stage.house.pubkey(), id)
}
