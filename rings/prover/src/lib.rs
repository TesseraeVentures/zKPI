//! The circuits' witnesses, by the gnark field names of `circuits/account`, and their native
//! prover through Helius's gnark FFI bridge.

use std::collections::HashMap;

pub use spr_client::{MerkleProof, NonInclusionProof, ProofInputUtxo};
use spr_gnark_ffi_prover::{decimal, utxo_proof_inputs, utxo_read_proof_inputs};
pub use spr_gnark_ffi_prover::{CompressedProof, ProofInputMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitId {
    Open,
    Fund,
    Withdraw,
    OpenPosition,
    ClosePosition,
    Margin,
    Liquidate,
    End,
    Claim,
    /// The one circuit no instruction checks: an auditor's own program does.
    Audit,
    /// A shielded member enters a program/kpi contract (binary, range, or slope option).
    EnterContract,
    /// A shielded member claims a settled contract or refunds a timed-out contract.
    ClaimContract,
    /// The zk-TEE's epoch proof: a quoting key from an approved enclave, which the perps
    /// program checks, not the ring (docs/zk_tee.md).
    Attest,
}

impl spr_gnark_ffi_prover::Circuit for CircuitId {
    const ALL: &'static [Self] = &[
        Self::Open,
        Self::Fund,
        Self::Withdraw,
        Self::OpenPosition,
        Self::ClosePosition,
        Self::Margin,
        Self::Liquidate,
        Self::End,
        Self::Claim,
        Self::Audit,
        Self::EnterContract,
        Self::ClaimContract,
        Self::Attest,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Fund => "fund",
            Self::Withdraw => "withdraw",
            Self::OpenPosition => "open_position",
            Self::ClosePosition => "close_position",
            Self::Margin => "margin",
            Self::Liquidate => "liquidate",
            Self::End => "end",
            Self::Claim => "claim",
            Self::Audit => "audit",
            Self::EnterContract => "enter_contract",
            Self::ClaimContract => "claim_contract",
            Self::Attest => "attest",
        }
    }
}

/// The variable that names the folder holding each circuit's `pk.bin`, one folder per circuit.
pub const KEYS_VARIABLE: &str = "WHETHER_RING_KEYS";

/// Where the circuits' keys are read from: the folder `WHETHER_RING_KEYS` names, or the
/// workspace's `build/gnark`, where the localnet's test keys are made. A service on a host sets
/// the variable, because the folder this crate was built in is not there.
pub fn keys_root() -> &'static str {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        std::env::var(KEYS_VARIABLE)
            .ok()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/../build/gnark").to_string())
    })
}

pub static PROVER: std::sync::LazyLock<spr_gnark_ffi_prover::Prover<CircuitId>> =
    std::sync::LazyLock::new(|| spr_gnark_ffi_prover::prover!(keys_root()));

fn witness(scalars: &[(&str, &[u8; 32])], notes: &[(&str, &ProofInputUtxo)]) -> ProofInputMap {
    let mut map: ProofInputMap = HashMap::new();
    for (name, value) in scalars {
        map.insert((*name).to_string(), vec![decimal(value)]);
    }
    for (prefix, note) in notes {
        map.extend(utxo_proof_inputs(note, prefix));
    }
    map
}

/// The open circuit's witness: a plain note of the member in, their account note out, and the
/// opening of their owner hash, which the member's tag is made from.
#[derive(Debug, Clone)]
pub struct OpenWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub tag: [u8; 32],
    pub funding: ProofInputUtxo,
    pub account: ProofInputUtxo,
    pub key_hash: [u8; 32],
    pub nullifier_secret: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

/// The fund circuit's witness: the account note and a plain note of the member in, the account
/// note out.
#[derive(Debug, Clone)]
pub struct FundWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub account: ProofInputUtxo,
    pub funding: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub private_tx_blinding: [u8; 32],
}

/// The withdraw circuit's witness: the account note in, the account note out, and the plain
/// note the amount goes into when it stays in the pool.
#[derive(Debug, Clone)]
pub struct WithdrawWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub account: ProofInputUtxo,
    pub after: ProofInputUtxo,
    /// The plain note, or `None` for a withdrawal out of the pool.
    pub paid: Option<ProofInputUtxo>,
    pub private_tx_blinding: [u8; 32],
}

/// What stands in the witness for a note that is not there. The circuit reads none of it.
fn no_note() -> ProofInputUtxo {
    ProofInputUtxo {
        domain: [0; 32],
        owner_hash: [0; 32],
        asset: [0; 32],
        amount: [0; 32],
        blinding: [0; 32],
        data_hash: [0; 32],
        ring_data_hash: [0; 32],
        ring_program_id: [0; 32],
        tree_id: [0; 32],
    }
}

fn flag(set: bool) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    bytes[31] = u8::from(set);
    bytes
}

impl OpenWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Tag", &self.tag),
                ("KeyHash", &self.key_hash),
                ("NullifierSecret", &self.nullifier_secret),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[("Funding", &self.funding), ("Account", &self.account)],
        )
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Open, &self.inputs())?.compress()
    }
}

impl FundWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("Funding", &self.funding),
                ("After", &self.after),
            ],
        )
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Fund, &self.inputs())?.compress()
    }
}

impl WithdrawWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let absent = no_note();
        let has_paid = flag(self.paid.is_some());
        witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("HasPaid", &has_paid),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("After", &self.after),
                ("Paid", self.paid.as_ref().unwrap_or(&absent)),
            ],
        )
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Withdraw, &self.inputs())?.compress()
    }
}

/// How many positions one account holds at once, as the circuits' `position.ListLen`.
pub const LIST_LEN: usize = 16;

/// The witness of a position opened from an account note: the public values it hashes, the three
/// notes, the account's list before the trade, the place the position's commitment goes into,
/// the close key and the blinding.
#[derive(Debug, Clone)]
pub struct OpenPositionWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub maker: [u8; 32],
    pub market: [u8; 32],
    pub side: [u8; 32],
    pub lots: [u8; 32],
    pub price: [u8; 32],
    pub funding_entry: [u8; 32],
    pub margin_per_lot: [u8; 32],
    pub deadline: [u8; 32],
    pub account: ProofInputUtxo,
    pub position: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub list: [[u8; 32]; LIST_LEN],
    /// The place of the list the commitment goes into.
    pub place: usize,
    pub close_key: [u8; 32],
    pub margin_remainder: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl OpenPositionWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let mut map = witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Authority", &self.authority),
                ("Maker", &self.maker),
                ("Market", &self.market),
                ("Side", &self.side),
                ("Lots", &self.lots),
                ("Price", &self.price),
                ("FundingEntry", &self.funding_entry),
                ("MarginPerLot", &self.margin_per_lot),
                ("Deadline", &self.deadline),
                ("CloseKey", &self.close_key),
                ("MarginRemainder", &self.margin_remainder),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("Position", &self.position),
                ("After", &self.after),
            ],
        );
        map.insert("List".to_string(), self.list.iter().map(decimal).collect());
        map.insert(
            "Place".to_string(),
            (0..LIST_LEN).map(|place| decimal(&flag(place == self.place))).collect(),
        );
        map
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::OpenPosition, &self.inputs())?.compress()
    }
}

/// The witness of a position closed into an account note: the public values it hashes, the
/// account note and the position in, the account note out, the account's list before the close,
/// the place that holds the position's commitment, the closing secret and the blinding.
#[derive(Debug, Clone)]
pub struct ClosePositionWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub maker: [u8; 32],
    pub market: [u8; 32],
    pub side: [u8; 32],
    pub lots: [u8; 32],
    pub entry: [u8; 32],
    pub funding_entry: [u8; 32],
    pub margin: [u8; 32],
    pub deadline: [u8; 32],
    pub account: ProofInputUtxo,
    pub position: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub list: [[u8; 32]; LIST_LEN],
    /// The place of the list that holds the position's commitment.
    pub place: usize,
    pub close_secret: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl ClosePositionWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let mut map = witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Authority", &self.authority),
                ("Maker", &self.maker),
                ("Market", &self.market),
                ("Side", &self.side),
                ("Lots", &self.lots),
                ("Entry", &self.entry),
                ("FundingEntry", &self.funding_entry),
                ("Margin", &self.margin),
                ("Deadline", &self.deadline),
                ("CloseSecret", &self.close_secret),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("Position", &self.position),
                ("After", &self.after),
            ],
        );
        map.insert("List".to_string(), self.list.iter().map(decimal).collect());
        map.insert(
            "Place".to_string(),
            (0..LIST_LEN).map(|place| decimal(&flag(place == self.place))).collect(),
        );
        map
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::ClosePosition, &self.inputs())?.compress()
    }
}

/// The witness of margin added to a position or taken out of it: the public values it hashes,
/// the account note and the position in, the position and the account note out, the closing
/// secret and the blinding.
#[derive(Debug, Clone)]
pub struct MarginWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub maker: [u8; 32],
    pub market: [u8; 32],
    pub side: [u8; 32],
    pub lots: [u8; 32],
    pub entry: [u8; 32],
    pub funding_entry: [u8; 32],
    pub margin_before: [u8; 32],
    pub margin_after: [u8; 32],
    pub deadline: [u8; 32],
    pub account: ProofInputUtxo,
    pub position: ProofInputUtxo,
    pub position_after: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub close_secret: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl MarginWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Authority", &self.authority),
                ("Maker", &self.maker),
                ("Market", &self.market),
                ("Side", &self.side),
                ("Lots", &self.lots),
                ("Entry", &self.entry),
                ("FundingEntry", &self.funding_entry),
                ("MarginBefore", &self.margin_before),
                ("MarginAfter", &self.margin_after),
                ("Deadline", &self.deadline),
                ("CloseSecret", &self.close_secret),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("Position", &self.position),
                ("PositionAfter", &self.position_after),
                ("After", &self.after),
            ],
        )
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Margin, &self.inputs())?.compress()
    }
}

/// What a keeper's two circuits share: the public values of a position named in the clear, its
/// note, and its commitment.
#[derive(Debug, Clone)]
pub struct Named {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub maker: [u8; 32],
    pub market: [u8; 32],
    pub side: [u8; 32],
    pub lots: [u8; 32],
    pub entry: [u8; 32],
    pub funding_entry: [u8; 32],
    pub margin: [u8; 32],
    pub deadline: [u8; 32],
    pub position: ProofInputUtxo,
    pub commitment: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl Named {
    fn scalars(&self) -> Vec<(&'static str, &[u8; 32])> {
        vec![
            ("PublicInputHash", &self.public_input_hash),
            ("PrivateTxHash", &self.private_tx_hash),
            ("Ring", &self.ring),
            ("UsdcAsset", &self.usdc_asset),
            ("Authority", &self.authority),
            ("Maker", &self.maker),
            ("Market", &self.market),
            ("Side", &self.side),
            ("Lots", &self.lots),
            ("Entry", &self.entry),
            ("FundingEntry", &self.funding_entry),
            ("Margin", &self.margin),
            ("Deadline", &self.deadline),
            ("Commitment", &self.commitment),
            ("PrivateTxBlinding", &self.private_tx_blinding),
        ]
    }
}

/// The witness of part of a position liquidated: the position in, and what is left of it out.
#[derive(Debug, Clone)]
pub struct LiquidateWitness {
    pub named: Named,
    pub lots_left: [u8; 32],
    pub funding_now: [u8; 32],
    pub margin_left: [u8; 32],
    pub left: ProofInputUtxo,
}

impl LiquidateWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let mut scalars = self.named.scalars();
        scalars.extend([
            ("LotsLeft", &self.lots_left),
            ("FundingNow", &self.funding_now),
            ("MarginLeft", &self.margin_left),
        ]);
        witness(&scalars, &[("Position", &self.named.position), ("Left", &self.left)])
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Liquidate, &self.inputs())?.compress()
    }
}

/// The witness of a whole position ended by a keeper: the position in, and a settlement note for
/// what its member is owed out.
#[derive(Debug, Clone)]
pub struct EndWitness {
    pub named: Named,
    pub owed: [u8; 32],
    pub settlement: ProofInputUtxo,
}

impl EndWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let mut scalars = self.named.scalars();
        scalars.push(("Owed", &self.owed));
        witness(
            &scalars,
            &[("Position", &self.named.position), ("Settlement", &self.settlement)],
        )
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::End, &self.inputs())?.compress()
    }
}

/// The witness of a member's claim: the account note and the settlement note in, the account
/// note out, the account's list before, the place that holds the position's commitment, and the
/// closing secret.
#[derive(Debug, Clone)]
pub struct ClaimWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub deadline: [u8; 32],
    pub account: ProofInputUtxo,
    pub settlement: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub list: [[u8; 32]; LIST_LEN],
    pub place: usize,
    pub close_secret: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl ClaimWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let mut map = witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Authority", &self.authority),
                ("Deadline", &self.deadline),
                ("CloseSecret", &self.close_secret),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("Settlement", &self.settlement),
                ("After", &self.after),
            ],
        );
        map.insert("List".to_string(), self.list.iter().map(decimal).collect());
        map.insert(
            "Place".to_string(),
            (0..LIST_LEN).map(|place| decimal(&flag(place == self.place))).collect(),
        );
        map
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Claim, &self.inputs())?.compress()
    }
}

/// The witness of a member's account note shown to an auditor: the public values it hashes, the
/// note, the opening of its owner hash, and the indexer's two proofs that the note is in the
/// pool's tree and that its nullifier is not in the nullifier tree. Nothing is spent.
#[derive(Debug, Clone)]
pub struct AuditWitness {
    pub public_input_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub challenge: [u8; 32],
    pub nullifier: [u8; 32],
    pub utxo_root: [u8; 32],
    pub nullifier_root: [u8; 32],
    pub account: ProofInputUtxo,
    pub key_hash: [u8; 32],
    pub nullifier_secret: [u8; 32],
    pub state: MerkleProof,
    pub absent: NonInclusionProof,
}

impl AuditWitness {
    /// The inputs by gnark name.
    pub fn inputs(&self) -> ProofInputMap {
        let mut map = witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Challenge", &self.challenge),
                ("Nullifier", &self.nullifier),
                ("UtxoRoot", &self.utxo_root),
                ("NullifierRoot", &self.nullifier_root),
                ("KeyHash", &self.key_hash),
                ("NullifierSecret", &self.nullifier_secret),
            ],
            &[("Account", &self.account)],
        );
        map.extend(utxo_read_proof_inputs(&self.state, &self.absent, "Read"));
        map
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::Audit, &self.inputs())?.compress()
    }
}

/// The witness of a shielded member entering a program/kpi contract (binary, range, or slope
/// option) out of their account note.
#[derive(Debug, Clone)]
pub struct EnterContractWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub contract: [u8; 32],
    pub maker: [u8; 32],
    pub side: [u8; 32],
    pub units: [u8; 32],
    pub cost: [u8; 32],
    pub deadline: [u8; 32],
    pub account: ProofInputUtxo,
    pub contract_note: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub list: [[u8; 32]; LIST_LEN],
    pub place: usize,
    pub close_key: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl EnterContractWitness {
    pub fn inputs(&self) -> ProofInputMap {
        let mut map = witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Authority", &self.authority),
                ("Contract", &self.contract),
                ("Maker", &self.maker),
                ("Side", &self.side),
                ("Units", &self.units),
                ("Cost", &self.cost),
                ("Deadline", &self.deadline),
                ("CloseKey", &self.close_key),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("ContractNote", &self.contract_note),
                ("After", &self.after),
            ],
        );
        map.insert("List".to_string(), self.list.iter().map(decimal).collect());
        map.insert(
            "Place".to_string(),
            (0..LIST_LEN).map(|place| decimal(&flag(place == self.place))).collect(),
        );
        map
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::EnterContract, &self.inputs())?.compress()
    }
}

/// The witness of a shielded member claiming a settled contract or refunding a timed-out
/// contract back into their account note.
#[derive(Debug, Clone)]
pub struct ClaimContractWitness {
    pub public_input_hash: [u8; 32],
    pub private_tx_hash: [u8; 32],
    pub ring: [u8; 32],
    pub usdc_asset: [u8; 32],
    pub authority: [u8; 32],
    pub contract: [u8; 32],
    pub maker: [u8; 32],
    pub side: [u8; 32],
    pub units: [u8; 32],
    pub cost: [u8; 32],
    pub deadline: [u8; 32],
    pub account: ProofInputUtxo,
    pub contract_note: ProofInputUtxo,
    pub after: ProofInputUtxo,
    pub list: [[u8; 32]; LIST_LEN],
    pub place: usize,
    pub close_secret: [u8; 32],
    pub private_tx_blinding: [u8; 32],
}

impl ClaimContractWitness {
    pub fn inputs(&self) -> ProofInputMap {
        let mut map = witness(
            &[
                ("PublicInputHash", &self.public_input_hash),
                ("PrivateTxHash", &self.private_tx_hash),
                ("Ring", &self.ring),
                ("UsdcAsset", &self.usdc_asset),
                ("Authority", &self.authority),
                ("Contract", &self.contract),
                ("Maker", &self.maker),
                ("Side", &self.side),
                ("Units", &self.units),
                ("Cost", &self.cost),
                ("Deadline", &self.deadline),
                ("CloseSecret", &self.close_secret),
                ("PrivateTxBlinding", &self.private_tx_blinding),
            ],
            &[
                ("Account", &self.account),
                ("ContractNote", &self.contract_note),
                ("After", &self.after),
            ],
        );
        map.insert("List".to_string(), self.list.iter().map(decimal).collect());
        map.insert(
            "Place".to_string(),
            (0..LIST_LEN).map(|place| decimal(&flag(place == self.place))).collect(),
        );
        map
    }

    pub fn prove(&self) -> spr_gnark_ffi_prover::Result<CompressedProof> {
        PROVER.prove(CircuitId::ClaimContract, &self.inputs())?.compress()
    }
}
