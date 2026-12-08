//! What runs beside `program/kpi` (`docs/zkpi_program.md`, part B): the index on chain and the
//! contracts that settle on it.
//!
//! - [`Kpi`]: the program's addresses and instructions, and [`Held`], what it holds, read
//!   whole.
//! - [`File`]: what `python -m zkpi onchain` writes. Each index's observations to post, and
//!   each card's contracts with their levels and the house's prices: an over and under, with
//!   one level and the sides NO and YES, a range, with two levels and the sides LOW, MID
//!   and HIGH, or an option, which is a slope: two levels and the sides LOW and HIGH, a
//!   unit split between them by where the sum falls. Every service here does what the file
//!   says and nothing it does not. A contract of a card that is not approved is proposed:
//!   nothing lists it and nothing quotes it.
//!
//! What a contract is, by levels or a slope, is read from its account on the chain
//! ([`kind_of`]) and never guessed from how many levels it has.
//! - [`attest`]: the attestor's pass. It posts the next observation of each index, makes an
//!   agreed one final once its window has passed, counts a contract's epochs, and pays every
//!   stake of a contract that has settled or run out of time. Only the posting needs its
//!   key: the rest is anyone's to send.
//! - [`list_indices`] and [`list_contracts`]: the platform's.
//! - [`Rfq`]: the house's quotes. A taker asks for a side of a contract, and is given a quote
//!   the house's quoting key has signed, in a transaction their own key has still to sign. A
//!   call and a put may be asked for together, as two legs.
//!
//! Like the rest of this crate it sends to Solana devnet or to a local validator and to
//! nothing else, and the keys it signs with are files its operator names.

use std::collections::BTreeMap;

use base64::Engine;
use maker_run::http::{Request, Response};
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signature::Signature;
use solana_signer::Signer;
use solana_transaction::Transaction;
use whether_kpi::instruction::{encode, Attestors, Instruction as Step, Quote};
use whether_kpi::processor::{BPF_LOADER_UPGRADEABLE_ID, ED25519_PROGRAM_ID, SYSTEM_PROGRAM_ID};
use whether_kpi::state::{
    is_kind, Config, ContractAccount, ContractSeeds, IndexAccount, Maker, StakeAccount, Used,
    CONFIG_SEED, ESCROW_SEED, INDEX_SEED, KIND_CONFIG, KIND_CONTRACT, KIND_INDEX, KIND_MAKER,
    KIND_STAKE, KIND_USED, MAKER_SEED, POOL_SEED, RING_SEED, STAKE_SEED, TREASURY_SEED, USED_SEED,
};
use whether_program_core::kpi::{
    enter_as, passed, slope, Contract, Kind, Vote, MAX_LEVELS, PAYOUT,
};

use crate::chain::Chain;
use crate::Res;

/// The instructions sysvar ("Sysvar1nstructions1111111111111111111111111"), which `Enter`
/// reads the check of its quote's signature from.
pub const INSTRUCTIONS_ID: Address = Address::new_from_array([
    0x06, 0xa7, 0xd5, 0x17, 0x18, 0x7b, 0xd1, 0x66, 0x35, 0xda, 0xd4, 0x04, 0x55, 0xfd, 0xc2, 0xc0,
    0xc1, 0x24, 0xc6, 0x8f, 0x21, 0x56, 0x75, 0xa5, 0xdb, 0xba, 0xcb, 0x5f, 0x08, 0x00, 0x00, 0x00,
]);

fn ro(address: Address) -> AccountMeta {
    AccountMeta::new_readonly(address, false)
}
fn rw(address: Address) -> AccountMeta {
    AccountMeta::new(address, false)
}
fn signer(address: Address) -> AccountMeta {
    AccountMeta::new_readonly(address, true)
}
fn payer(address: Address) -> AccountMeta {
    AccountMeta::new(address, true)
}

/// One deployment of the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kpi {
    pub id: Address,
}

impl Kpi {
    fn pda(&self, seeds: &[&[u8]]) -> Address {
        Address::find_program_address(seeds, &self.id).0
    }
    pub fn program_data(&self) -> Address {
        Address::find_program_address(&[self.id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0
    }
    pub fn config(&self) -> Address {
        self.pda(&[CONFIG_SEED])
    }
    pub fn treasury(&self) -> Address {
        self.pda(&[TREASURY_SEED])
    }
    pub fn index(&self, id: u16) -> Address {
        self.pda(&[INDEX_SEED, &id.to_le_bytes()])
    }
    /// The address of a contract by levels with number 0: its index, its last epoch and how
    /// many levels it has.
    pub fn contract(&self, index: u16, last_epoch: u64, levels: u8) -> Address {
        self.contract_as(index, last_epoch, levels, Kind::Levels, 0)
    }
    /// A contract's address, from the seeds the program makes it from: a slope, or a contract
    /// by levels with a number, has its kind and its number after the other four.
    pub fn contract_as(
        &self,
        index: u16,
        last_epoch: u64,
        levels: u8,
        kind: Kind,
        number: u8,
    ) -> Address {
        let held = ContractSeeds::of(index, last_epoch, levels, kind, number);
        let (seeds, count) = held.seeds();
        self.pda(&seeds[..count])
    }
    pub fn escrow(&self, contract: &Address) -> Address {
        self.pda(&[ESCROW_SEED, contract.as_ref()])
    }
    pub fn maker(&self, key: &Address) -> Address {
        self.pda(&[MAKER_SEED, key.as_ref()])
    }
    pub fn pool(&self, key: &Address) -> Address {
        self.pda(&[POOL_SEED, key.as_ref()])
    }
    pub fn stake(&self, contract: &Address, taker: &Address, maker: &Address, side: u8) -> Address {
        self.pda(&[
            STAKE_SEED,
            contract.as_ref(),
            taker.as_ref(),
            maker.as_ref(),
            &[side],
        ])
    }
    pub fn used(&self, maker: &Address, quote_id: u64) -> Address {
        self.pda(&[USED_SEED, maker.as_ref(), &quote_id.to_le_bytes()])
    }
    pub fn ring(&self) -> Address {
        self.pda(&[RING_SEED])
    }
    pub fn set_ring(&self, platform: &Address, authority: Option<&Address>) -> Instruction {
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                rw(self.ring()),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::SetRing {
                ring: authority.map(Address::to_bytes),
            },
        )
    }

    fn instruction(&self, accounts: Vec<AccountMeta>, step: &Step) -> Instruction {
        Instruction {
            program_id: self.id,
            accounts,
            data: encode::data(step),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn initialize(
        &self,
        authority: &Address,
        platform: &Address,
        attestors: &[Address],
        needed: u8,
        window: u64,
        fee_bps: u16,
        mint: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                payer(*authority),
                rw(self.config()),
                ro(self.program_data()),
                ro(*mint),
                rw(self.treasury()),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::Initialize {
                platform: platform.to_bytes(),
                attestors: attestors_of(attestors, needed),
                window,
                fee_bps,
            },
        )
    }

    pub fn set_attestors(
        &self,
        platform: &Address,
        attestors: &[Address],
        needed: u8,
    ) -> Instruction {
        self.instruction(
            vec![signer(*platform), rw(self.config())],
            &Step::SetAttestors {
                attestors: attestors_of(attestors, needed),
            },
        )
    }

    pub fn set_paused(&self, platform: &Address, paused: bool) -> Instruction {
        self.instruction(
            vec![signer(*platform), rw(self.config())],
            &Step::SetPaused { paused },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_index(
        &self,
        platform: &Address,
        id: u16,
        card: &[u8; 32],
        (floor, cap, steps): (i64, i64, u16),
        average: Option<i64>,
        epoch: u64,
    ) -> Instruction {
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                rw(self.index(id)),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::ListIndex {
                id,
                card: *card,
                floor,
                cap,
                steps,
                average,
                epoch,
            },
        )
    }

    pub fn post_observation(&self, attestor: &Address, index: u16, vote: Vote) -> Instruction {
        self.instruction(
            vec![signer(*attestor), ro(self.config()), rw(self.index(index))],
            &Step::PostObservation { vote },
        )
    }

    pub fn replace_observation(
        &self,
        attestors: &[Address],
        index: u16,
        vote: Vote,
    ) -> Instruction {
        let mut accounts = vec![ro(self.config()), rw(self.index(index))];
        accounts.extend(attestors.iter().map(|key| signer(*key)));
        self.instruction(accounts, &Step::ReplaceObservation { vote })
    }

    pub fn finalize_observation(&self, index: u16) -> Instruction {
        self.instruction(
            vec![ro(self.config()), rw(self.index(index))],
            &Step::FinalizeObservation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_contract(
        &self,
        platform: &Address,
        index: u16,
        first_epoch: u64,
        epochs: u8,
        levels: &[i64],
        (close_slot, timeout_slot): (u64, u64),
        mint: &Address,
        token_program: &Address,
    ) -> Instruction {
        let last = first_epoch + u64::from(epochs) - 1;
        let contract = self.contract(index, last, levels.len() as u8);
        let mut held = [0i64; 2];
        for (at, level) in levels.iter().take(2).enumerate() {
            held[at] = *level;
        }
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                ro(self.index(index)),
                rw(contract),
                rw(self.escrow(&contract)),
                ro(*mint),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::ListContract {
                first_epoch,
                epochs,
                level_count: levels.len() as u8,
                levels: held,
                close_slot,
                timeout_slot,
            },
        )
    }

    /// `ListContract` with a kind and a number: a slope, which has two levels, a low and a
    /// high, or a contract by levels that is not number 0.
    #[allow(clippy::too_many_arguments)]
    pub fn list_contract_as(
        &self,
        platform: &Address,
        index: u16,
        first_epoch: u64,
        epochs: u8,
        levels: &[i64],
        (close_slot, timeout_slot): (u64, u64),
        (kind, number): (Kind, u8),
        mint: &Address,
        token_program: &Address,
    ) -> Instruction {
        let last = first_epoch + u64::from(epochs) - 1;
        let contract = self.contract_as(index, last, levels.len() as u8, kind, number);
        let mut held = [0i64; 2];
        for (at, level) in levels.iter().take(2).enumerate() {
            held[at] = *level;
        }
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                ro(self.index(index)),
                rw(contract),
                rw(self.escrow(&contract)),
                ro(*mint),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::ListContractAs {
                first_epoch,
                epochs,
                level_count: levels.len() as u8,
                levels: held,
                close_slot,
                timeout_slot,
                kind: kind.byte(),
                number,
            },
        )
    }

    pub fn admit_maker(
        &self,
        platform: &Address,
        maker: &Address,
        admitted: bool,
        mint: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                rw(self.maker(maker)),
                rw(self.pool(maker)),
                ro(*mint),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::AdmitMaker {
                maker: maker.to_bytes(),
                admitted,
            },
        )
    }

    pub fn set_quoter(&self, maker: &Address, quoter: &Address) -> Instruction {
        self.instruction(
            vec![signer(*maker), rw(self.maker(maker))],
            &Step::SetQuoter {
                quoter: quoter.to_bytes(),
            },
        )
    }

    pub fn fund_pool(
        &self,
        from: &Address,
        maker: &Address,
        tokens: &Address,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*from),
                ro(self.config()),
                ro(self.maker(maker)),
                rw(self.pool(maker)),
                rw(*tokens),
                ro(*token_program),
            ],
            &Step::FundPool { amount },
        )
    }

    pub fn withdraw_pool(
        &self,
        maker: &Address,
        to: &Address,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*maker),
                ro(self.config()),
                ro(self.maker(maker)),
                rw(self.pool(maker)),
                rw(*to),
                ro(*token_program),
            ],
            &Step::WithdrawPool { amount },
        )
    }

    /// `Enter`: the taker takes `units` of `quote`, and `rent` pays for the taker's accounts.
    #[allow(clippy::too_many_arguments)]
    pub fn enter(
        &self,
        taker: &Address,
        rent: &Address,
        contract: &Address,
        maker: &Address,
        tokens: &Address,
        token_program: &Address,
        units: i64,
        quote: &Quote,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*taker),
                payer(*rent),
                ro(self.config()),
                rw(*contract),
                rw(self.escrow(contract)),
                ro(self.maker(maker)),
                rw(self.pool(maker)),
                rw(self.stake(contract, taker, maker, quote.side)),
                rw(self.used(maker, quote.id)),
                rw(*tokens),
                rw(self.treasury()),
                ro(INSTRUCTIONS_ID),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::Enter {
                units,
                quote: *quote,
            },
        )
    }

    pub fn settle(&self, index: u16, contract: &Address) -> Instruction {
        self.instruction(vec![ro(self.index(index)), rw(*contract)], &Step::Settle)
    }

    /// Claim or Refund of a stake: its rent to whoever paid it, the taker's part to `tokens`.
    pub fn pay(
        &self,
        stake: &StakeAccount,
        tokens: &Address,
        token_program: &Address,
        refund: bool,
    ) -> Instruction {
        let contract = Address::new_from_array(stake.contract);
        let (taker, maker) = (
            Address::new_from_array(stake.taker),
            Address::new_from_array(stake.maker),
        );
        self.instruction(
            vec![
                ro(self.config()),
                rw(contract),
                rw(self.escrow(&contract)),
                rw(self.stake(&contract, &taker, &maker, stake.state.side)),
                rw(Address::new_from_array(stake.payer)),
                rw(*tokens),
                ro(self.maker(&maker)),
                rw(self.pool(&maker)),
                ro(*token_program),
            ],
            if refund { &Step::Refund } else { &Step::Claim },
        )
    }

    pub fn withdraw_treasury(
        &self,
        platform: &Address,
        to: &Address,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*platform),
                ro(self.config()),
                rw(self.treasury()),
                rw(*to),
                ro(*token_program),
            ],
            &Step::WithdrawTreasury { amount },
        )
    }

    pub fn close_used(&self, used: &Used) -> Instruction {
        let maker = Address::new_from_array(used.maker);
        self.instruction(
            vec![
                rw(self.used(&maker, used.quote_id)),
                rw(Address::new_from_array(used.payer)),
            ],
            &Step::CloseUsed,
        )
    }
}

fn attestors_of(attestors: &[Address], needed: u8) -> Attestors {
    let mut keys = [[0u8; 32]; 3];
    for (at, key) in attestors.iter().take(3).enumerate() {
        keys[at] = key.to_bytes();
    }
    Attestors {
        count: attestors.len().min(255) as u8,
        needed,
        keys,
    }
}

/// The Ed25519 program's check of `signer`'s signature over `message`, made the usual way:
/// the key, the signature and the message inside the instruction itself. `Enter` takes a
/// quote only with this before it.
pub fn signed_check(signer: &Keypair, message: &[u8]) -> Instruction {
    let signature = signer.sign_message(message);
    let mut data = vec![1u8, 0];
    for word in [
        48u16,
        u16::MAX,
        16,
        u16::MAX,
        112,
        message.len() as u16,
        u16::MAX,
    ] {
        data.extend(word.to_le_bytes());
    }
    data.extend(signer.pubkey().to_bytes());
    data.extend(signature.as_ref());
    data.extend(message);
    Instruction {
        program_id: ED25519_PROGRAM_ID,
        accounts: vec![],
        data,
    }
}

/// What the program holds, read whole: one request, and so one slot's state.
#[derive(Debug, Clone, Default)]
pub struct Held {
    pub config: Option<Config>,
    pub indices: Vec<IndexAccount>,
    pub contracts: Vec<(Address, ContractAccount)>,
    pub makers: Vec<Maker>,
    pub stakes: Vec<StakeAccount>,
    pub used: Vec<Used>,
}

impl Held {
    pub fn read(chain: &mut dyn Chain, kpi: &Kpi) -> Res<Held> {
        let mut held = Held::default();
        let config = kpi.config();
        for (address, data) in chain.owned(&kpi.id)? {
            if is_kind(&data, KIND_CONFIG, Config::LEN) {
                if address == config {
                    held.config = Some(Config::load(&data));
                }
            } else if is_kind(&data, KIND_INDEX, IndexAccount::LEN) {
                held.indices.push(IndexAccount::load(&data));
            } else if is_kind(&data, KIND_CONTRACT, ContractAccount::LEN) {
                held.contracts.push((address, ContractAccount::load(&data)));
            } else if is_kind(&data, KIND_MAKER, Maker::LEN) {
                held.makers.push(Maker::load(&data));
            } else if is_kind(&data, KIND_STAKE, StakeAccount::LEN) {
                held.stakes.push(StakeAccount::load(&data));
            } else if is_kind(&data, KIND_USED, Used::LEN) {
                held.used.push(Used::load(&data));
            }
        }
        // the order a chain lists accounts in is its own: the same reading is the same state
        held.indices.sort_by_key(|index| index.id);
        held.contracts
            .sort_by_key(|(address, _)| address.to_bytes());
        held.makers.sort_by_key(|maker| maker.key);
        held.stakes
            .sort_by_key(|stake| (stake.contract, stake.taker, stake.maker, stake.state.side));
        held.used.sort_by_key(|used| (used.maker, used.quote_id));
        Ok(held)
    }

    pub fn index(&self, id: u16) -> Option<&IndexAccount> {
        self.indices.iter().find(|index| index.id == id)
    }

    pub fn contract(&self, address: &Address) -> Option<&ContractAccount> {
        self.contracts
            .iter()
            .find(|(held, _)| held == address)
            .map(|(_, contract)| contract)
    }

    fn settled(&self) -> Res<&Config> {
        self.config
            .as_ref()
            .ok_or_else(|| "the program is not initialized".to_string())
    }
}

// ─── the file ────────────────────────────────────────────────────────────────

/// One observation of an index, as the file gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub epoch: u64,
    pub value: i64,
    /// The average and the index after it, as the Python works them out: the chain's must
    /// be the same to the last digit.
    pub average: i64,
    pub index: i64,
    pub inputs: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIndex {
    pub card: String,
    pub id: u16,
    pub card_sha256: [u8; 32],
    pub floor: i64,
    pub cap: i64,
    pub steps: u16,
    pub observations: Vec<Seen>,
}

/// The name of a side of a contract by levels with `level_count` of them: the side's number
/// is how many of the levels the value reaches. `None` for a side the contract does not have.
pub fn side_name(level_count: u8, side: u8) -> Option<&'static str> {
    match (level_count, side) {
        (1, 0) => Some("no"),
        (1, 1) => Some("yes"),
        (2, 0) => Some("low"),
        (2, 1) => Some("mid"),
        (2, 2) => Some("high"),
        _ => None,
    }
}

/// What a contract by levels with `level_count` of them is called: an over and under, or a
/// range.
pub fn kind_name(level_count: u8) -> &'static str {
    if level_count == 1 {
        "over_under"
    } else {
        "range"
    }
}

/// What a contract is called, from what its account says it is: a slope, or by its levels an
/// over and under or a range. A slope has two levels as a range has, so the count of levels
/// alone does not say.
pub fn kind_of(contract: &Contract) -> &'static str {
    match contract.kind {
        Kind::Slope => "slope",
        Kind::Levels => kind_name(contract.level_count),
    }
}

/// The name of a side of a contract: of a slope, 0 is its low side and 1 its high side.
pub fn side_of(contract: &Contract, side: u8) -> Option<&'static str> {
    match (contract.kind, side) {
        (Kind::Slope, 0) => Some("low"),
        (Kind::Slope, 1) => Some("high"),
        (Kind::Slope, _) => None,
        (Kind::Levels, side) => side_name(contract.level_count, side),
    }
}

/// An option, as a slope makes one: a call is the high side of the slope that rises from its
/// strike to its cap, and a put the low side of the slope that rises from its floor to its
/// strike. The other side of each is the writer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    Call,
    Put,
}

impl OptionKind {
    /// Which of the two a slope is, by the rule its number is given by (`zkpi.option`): a
    /// chain's contracts are numbered two a strike, the call and then the put, so an even
    /// number is a call and an odd one a put.
    pub fn of(number: u8) -> OptionKind {
        if number.is_multiple_of(2) {
            OptionKind::Call
        } else {
            OptionKind::Put
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OptionKind::Call => "call",
            OptionKind::Put => "put",
        }
    }

    /// The side of the slope that is the option: whoever takes it buys the option, and
    /// whoever takes the other writes it.
    pub fn side(self) -> u8 {
        match self {
            OptionKind::Call => 1,
            OptionKind::Put => 0,
        }
    }

    /// The option's strike, from its slope's two levels: a call's is the low level and a
    /// put's the high one. The other level is the call's cap or the put's floor.
    pub fn strike(self, levels: &[i64; MAX_LEVELS]) -> i64 {
        match self {
            OptionKind::Call => levels[0],
            OptionKind::Put => levels[1],
        }
    }
}

/// What a settled contract pays the taker of a stake: the program's own rule, run on a copy
/// of the contract. By levels it is all of the stake's escrow or none of it. On a slope it
/// is the part of it the taker's side has at the contract's sum. `None` where the program
/// would refuse the claim.
pub fn taker_part(contract: &Contract, stake: &StakeAccount) -> Option<i64> {
    let mut copy = *contract;
    copy.claim(&stake.state).ok().map(|paid| paid.to_taker)
}

/// One contract, as the file names it: an over and under, a range or an option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContract {
    pub card: String,
    /// By levels, for an over and under and a range, or a slope, for an option.
    pub kind: Kind,
    /// The contract's number among those of its index, its last epoch and its kind: 0 for
    /// an over and under and a range, and an option's place in its card's chains.
    pub number: u8,
    pub index: u16,
    pub first_epoch: u64,
    pub last_epoch: u64,
    pub epochs: u8,
    /// How many levels the contract has: one for an over and under, two for a range and
    /// for an option.
    pub level_count: u8,
    /// The levels, rising, once they can be set. `None` until then.
    pub levels: Option<Vec<i64>>,
    /// Moments in seconds since 1970: the Friday it is named for, when entries stop, and
    /// when a contract that has not settled pays back.
    pub settles_on: u64,
    pub closes_at: u64,
    pub times_out_at: u64,
    pub listable: bool,
    /// Whether the contract's card may be listed and quoted. A card that may not is
    /// proposed: the file prices it, and the services do nothing with it.
    pub approved: bool,
    /// The last epoch of the contract's index that its price was made from. `None` in a file
    /// written before each index had its own: the file's epoch then.
    pub as_of: Option<u64>,
    /// What the house offers each side at, by the side's number, in millionths of the
    /// payout. `None` is no offer. One more side than there are levels, and a slope's two.
    pub asks: Vec<Option<i64>>,
}

impl FileContract {
    /// An over and under's one level.
    pub fn level(&self) -> Option<i64> {
        self.levels
            .as_ref()
            .and_then(|levels| levels.first().copied())
    }

    /// What a side is offered at, if the contract has it and the house offers it.
    pub fn ask(&self, side: u8) -> Option<i64> {
        self.asks.get(usize::from(side)).copied().flatten()
    }

    /// Where the chain holds this contract.
    pub fn address(&self, kpi: &Kpi) -> Address {
        kpi.contract_as(
            self.index,
            self.last_epoch,
            self.level_count,
            self.kind,
            self.number,
        )
    }

    /// Which option this is, if it is one.
    pub fn option(&self) -> Option<OptionKind> {
        (self.kind == Kind::Slope).then(|| OptionKind::of(self.number))
    }

    /// The contract in a few words, for what the services say.
    fn words(&self) -> String {
        match (self.option(), &self.levels) {
            (Some(option), Some(levels)) => format!(
                "{} epochs {} to {}, {} {} struck at {}",
                self.card,
                self.first_epoch,
                self.last_epoch,
                self.number,
                option.name(),
                option.strike(&[levels[0], levels[1]])
            ),
            _ => format!(
                "{} epochs {} to {}",
                self.card, self.first_epoch, self.last_epoch
            ),
        }
    }
}

/// What `python -m zkpi onchain` wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub written_at: u64,
    /// The newest epoch any index of the file has observed.
    pub epoch: u64,
    pub quote_units: i64,
    pub quote_slots: u64,
    pub indices: Vec<FileIndex>,
    /// Every contract by levels the file names: the over and unders, then the ranges.
    pub contracts: Vec<FileContract>,
    /// Every option the file names: each contract of each chain, as a slope. None in a file
    /// written before an option existed.
    pub options: Vec<FileContract>,
}

fn hash_of(value: &Value, what: &str) -> Res<[u8; 32]> {
    let text = value.as_str().unwrap_or("");
    let bytes: Vec<u8> = (0..text.len() / 2)
        .filter_map(|at| u8::from_str_radix(text.get(2 * at..2 * at + 2)?, 16).ok())
        .collect();
    bytes
        .try_into()
        .ok()
        .filter(|_| text.len() == 64)
        .ok_or(format!("{what} is not a hash of 32 bytes"))
}

fn whole(value: &Value, what: &str) -> Res<i64> {
    value
        .as_i64()
        .ok_or(format!("{what} is not a whole number"))
}

fn count(value: &Value, what: &str) -> Res<u64> {
    value
        .as_u64()
        .ok_or(format!("{what} is not a whole number of nothing or more"))
}

fn perhaps(value: &Value, what: &str) -> Res<Option<i64>> {
    if value.is_null() {
        Ok(None)
    } else {
        whole(value, what).map(Some)
    }
}

/// A side's ask as the file gives it: nothing, or a price above nothing and below the payout.
fn ask_of(value: &Value, what: &str) -> Res<Option<i64>> {
    match perhaps(value, what)? {
        Some(price) if !(1..PAYOUT).contains(&price) => {
            Err(format!("{what} is not a price below the payout"))
        }
        other => Ok(other),
    }
}

/// One contract of the file. `level_count` is one for an entry of `binaries` and two for an
/// entry of `ranges`. An over and under may give its level and asks under the names it had
/// before a range existed (`level`, `asks.yes`, `asks.no`), under the names every contract
/// has (`levels`, `side_asks`), or both, which must then agree.
fn contract_of(made: &Value, level_count: u8) -> Res<FileContract> {
    let card = made["card"].as_str().ok_or("a contract has no `card`")?;
    let of = |name: &str| format!("{card}: `{name}`");
    let sides = usize::from(level_count) + 1;
    if let Some(kind) = made.get("kind") {
        if kind.as_str() != Some(kind_name(level_count)) {
            return Err(format!(
                "{card}: it is not {} and is among them",
                if level_count == 1 {
                    "an over and under"
                } else {
                    "a range"
                }
            ));
        }
    }
    let mut levels = match made.get("levels") {
        None if level_count == 1 => None,
        None => return Err(of("levels")),
        Some(Value::Null) => None,
        Some(given) => {
            let mut levels = Vec::new();
            for level in given.as_array().ok_or(of("levels"))? {
                levels.push(whole(level, &of("levels"))?);
            }
            let rising = levels.windows(2).all(|pair| pair[0] < pair[1]);
            if levels.len() != usize::from(level_count) || !rising || levels[0] < 0 {
                return Err(format!(
                    "{card}: `levels` is not {level_count} rising level(s) of nothing or more"
                ));
            }
            Some(levels)
        }
    };
    let mut asks = match made.get("side_asks") {
        None if level_count == 1 => None,
        None => return Err(of("side_asks")),
        Some(given) => {
            let given = given.as_array().ok_or(of("side_asks"))?;
            if given.len() != sides {
                return Err(format!("{card}: `side_asks` is not one ask a side"));
            }
            let mut asks = Vec::new();
            for ask in given {
                asks.push(ask_of(ask, &of("side_asks"))?);
            }
            Some(asks)
        }
    };
    if level_count == 1 {
        // the names an over and under has always had
        if let Some(level) = made.get("level") {
            let level = perhaps(level, &of("level"))?.map(|level| vec![level]);
            if made.get("levels").is_some() && levels != level {
                return Err(format!("{card}: `level` and `levels` disagree"));
            }
            levels = level;
        } else if made.get("levels").is_none() {
            return Err(of("level"));
        }
        if let Some(named) = made.get("asks") {
            let old = vec![
                ask_of(&named["no"], &of("asks.no"))?,
                ask_of(&named["yes"], &of("asks.yes"))?,
            ];
            if asks.as_ref().is_some_and(|asks| *asks != old) {
                return Err(format!("{card}: `asks` and `side_asks` disagree"));
            }
            asks = Some(old);
        }
    }
    let as_of = match made.get("as_of") {
        None | Some(Value::Null) => None,
        Some(epoch) => Some(count(epoch, &of("as_of"))?),
    };
    let approved = match made.get("approved") {
        // a file written before a card could be proposed names only cards that are live
        None => true,
        Some(given) => given.as_bool().ok_or(of("approved"))?,
    };
    Ok(FileContract {
        card: card.to_string(),
        kind: Kind::Levels,
        number: 0,
        index: u16::try_from(count(&made["index"], &of("index"))?).map_err(|_| of("index"))?,
        first_epoch: count(&made["first_epoch"], &of("first_epoch"))?,
        last_epoch: count(&made["last_epoch"], &of("last_epoch"))?,
        epochs: u8::try_from(count(&made["epochs"], &of("epochs"))?).map_err(|_| of("epochs"))?,
        level_count,
        levels,
        settles_on: count(&made["settles_on"], &of("settles_on"))?,
        closes_at: count(&made["closes_at"], &of("closes_at"))?,
        times_out_at: count(&made["times_out_at"], &of("times_out_at"))?,
        listable: made["listable"].as_bool().ok_or(of("listable"))?,
        approved,
        as_of,
        asks: asks.ok_or(of("asks"))?,
    })
}

/// One option of the file: an entry of `options`. It is a slope, with its number on the
/// chain, its two levels and an ask for each of its two sides. What it says of itself, a call
/// or a put and which side that is, must be what its number says, since the services read an
/// option from the chain by its number.
fn option_of(made: &Value) -> Res<FileContract> {
    let card = made["card"].as_str().ok_or("an option has no `card`")?;
    let of = |name: &str| format!("{card}: `{name}`");
    if made["kind"].as_str() != Some("slope") {
        return Err(format!(
            "{card}: it is not a slope and is among the options"
        ));
    }
    let number = u8::try_from(count(&made["number"], &of("number"))?).map_err(|_| of("number"))?;
    let option = OptionKind::of(number);
    if made["option"].as_str() != Some(option.name())
        || made["side"].as_u64() != Some(u64::from(option.side()))
    {
        return Err(format!(
            "{card}: contract {number} is a {} by its number, and the file says otherwise",
            option.name()
        ));
    }
    let mut levels = Vec::new();
    for level in made["levels"].as_array().ok_or(of("levels"))? {
        levels.push(whole(level, &of("levels"))?);
    }
    if levels.len() != MAX_LEVELS || levels[0] < 0 || levels[0] >= levels[1] {
        return Err(format!(
            "{card}: `levels` is not a low and a high, rising, of nothing or more"
        ));
    }
    if made["strike"].as_i64() != Some(option.strike(&[levels[0], levels[1]])) {
        return Err(format!(
            "{card}: contract {number}'s `strike` is not the level a {} is struck at",
            option.name()
        ));
    }
    let given = made["side_asks"].as_array().ok_or(of("side_asks"))?;
    if given.len() != 2 {
        return Err(format!("{card}: `side_asks` is not one ask a side"));
    }
    let mut asks = Vec::new();
    for ask in given {
        asks.push(ask_of(ask, &of("side_asks"))?);
    }
    Ok(FileContract {
        card: card.to_string(),
        kind: Kind::Slope,
        number,
        index: u16::try_from(count(&made["index"], &of("index"))?).map_err(|_| of("index"))?,
        first_epoch: count(&made["first_epoch"], &of("first_epoch"))?,
        last_epoch: count(&made["last_epoch"], &of("last_epoch"))?,
        epochs: u8::try_from(count(&made["epochs"], &of("epochs"))?).map_err(|_| of("epochs"))?,
        level_count: MAX_LEVELS as u8,
        levels: Some(levels),
        settles_on: count(&made["settles_on"], &of("settles_on"))?,
        closes_at: count(&made["closes_at"], &of("closes_at"))?,
        times_out_at: count(&made["times_out_at"], &of("times_out_at"))?,
        listable: made["listable"].as_bool().ok_or(of("listable"))?,
        approved: made["approved"].as_bool().ok_or(of("approved"))?,
        as_of: Some(count(&made["as_of"], &of("as_of"))?),
        asks,
    })
}

impl File {
    pub fn parse(bytes: &[u8]) -> Res<File> {
        let raw: Value =
            serde_json::from_slice(bytes).map_err(|error| format!("the file: {error}"))?;
        let mut indices = Vec::new();
        for (card, made) in raw["indices"]
            .as_object()
            .ok_or("the file has no `indices`")?
        {
            let of = |name: &str| format!("{card}: `{name}`");
            let mut observations = Vec::new();
            for row in made["observations"].as_array().ok_or(of("observations"))? {
                observations.push(Seen {
                    epoch: count(&row["epoch"], &of("epoch"))?,
                    value: whole(&row["value"], &of("value"))?,
                    average: whole(&row["average"], &of("average"))?,
                    index: whole(&row["index"], &of("index"))?,
                    inputs: hash_of(&row["inputs_sha256"], &of("inputs_sha256"))?,
                });
            }
            if observations
                .windows(2)
                .any(|pair| pair[0].epoch >= pair[1].epoch)
            {
                return Err(format!("{card}: its observations are not in order"));
            }
            indices.push(FileIndex {
                card: card.clone(),
                id: u16::try_from(count(&made["id"], &of("id"))?).map_err(|_| of("id"))?,
                card_sha256: hash_of(&made["card_sha256"], &of("card_sha256"))?,
                floor: whole(&made["floor"], &of("floor"))?,
                cap: whole(&made["cap"], &of("cap"))?,
                steps: u16::try_from(count(&made["steps"], &of("steps"))?)
                    .map_err(|_| of("steps"))?,
                observations,
            });
        }
        indices.sort_by_key(|index| index.id);
        if indices.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err("two indices of the file have one number".into());
        }
        let mut contracts = Vec::new();
        for made in raw["binaries"]
            .as_array()
            .ok_or("the file has no `binaries`")?
        {
            contracts.push(contract_of(made, 1)?);
        }
        // a file written before a range existed has no `ranges`, and names none
        let none = Vec::new();
        let ranges = match raw.get("ranges") {
            None => &none,
            Some(ranges) => ranges.as_array().ok_or("`ranges` is not a list")?,
        };
        for made in ranges {
            contracts.push(contract_of(made, MAX_LEVELS as u8)?);
        }
        // a file written before an option existed has no `options`, and names none
        let options = match raw.get("options") {
            None => &none,
            Some(options) => options.as_array().ok_or("`options` is not a list")?,
        };
        let mut chains = Vec::new();
        for made in options {
            chains.push(option_of(made)?);
        }
        // one contract an index, a last epoch, a count of levels, a kind and a number, as
        // the chain has it
        let mut places: Vec<(u16, u64, u8, u8, u8)> = contracts
            .iter()
            .chain(&chains)
            .map(|named| {
                (
                    named.index,
                    named.last_epoch,
                    named.level_count,
                    named.kind.byte(),
                    named.number,
                )
            })
            .collect();
        places.sort_unstable();
        if places.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("two contracts of the file are one contract on the chain".into());
        }
        Ok(File {
            written_at: count(&raw["written_at"], "`written_at`")?,
            epoch: count(&raw["epoch"], "`epoch`")?,
            quote_units: whole(&raw["quote"]["units"], "`quote.units`")?,
            quote_slots: count(&raw["quote"]["slots"], "`quote.slots`")?,
            indices,
            contracts,
            options: chains,
        })
    }

    pub fn read(path: &std::path::Path) -> Res<File> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        File::parse(&bytes).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Every contract the file names, of either kind: those by levels, then the options.
    pub fn named(&self) -> impl Iterator<Item = &FileContract> {
        self.contracts.iter().chain(&self.options)
    }

    /// The contract of the file at this address, if it names one.
    pub fn contract_at(&self, kpi: &Kpi, address: &Address) -> Option<&FileContract> {
        self.named().find(|named| &named.address(kpi) == address)
    }
}

// ─── the attestor ────────────────────────────────────────────────────────────

/// What one pass of the attestor did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Did {
    pub posted: usize,
    pub finalized: usize,
    pub counted: usize,
    pub claimed: usize,
    pub refunded: usize,
    pub closed: usize,
    /// What the chain refused, or the file and the chain disagree on.
    pub failed: Vec<String>,
}

impl Did {
    pub fn idle(&self) -> bool {
        self.posted + self.finalized + self.counted + self.claimed + self.refunded + self.closed
            == 0
            && self.failed.is_empty()
    }

    pub fn line(&self) -> String {
        format!(
            "posted {}, made final {}, counted {}, claimed {}, refunded {}, closed {} record(s), \
             failed {}",
            self.posted,
            self.finalized,
            self.counted,
            self.claimed,
            self.refunded,
            self.closed,
            self.failed.len()
        )
    }
}

/// One pass of the attestor, signed and paid for by `key`.
///
/// For each index of the file that the chain holds: an agreed observation whose window has
/// passed is made final. Otherwise the next observation after the last epoch stepped is
/// posted, unless this key has posted it already. Where the chain's average after an epoch is
/// not the file's, nothing more is posted for that index and the pass says so: the two are
/// the same rule and must agree to the last digit.
///
/// Then what anyone may send: each contract's next epochs are counted, every stake of a
/// settled contract is claimed, every stake of one that ran out of time is refunded, and the
/// record of a quote past its last slot is closed. A claim on a slope pays the taker their
/// side's part and the maker's pool the rest, in one instruction.
pub fn attest(chain: &mut dyn Chain, kpi: &Kpi, key: &Keypair, file: &File) -> Res<Did> {
    let held = Held::read(chain, kpi)?;
    let config = *held.settled()?;
    let me = config
        .attestor(&key.pubkey().to_bytes())
        .ok_or("this key is not one of the program's attestors")?;
    let slot = chain.slot()?;
    let mut refused = Vec::new();
    let mut disagreed = Vec::new();
    let mut send = |chain: &mut dyn Chain, step: Instruction, what: String| -> Res<bool> {
        let landed = chain.send(&[step], key, &[])?;
        match landed.error {
            None => Ok(true),
            Some(error) => {
                refused.push(format!("{what}: {error}"));
                Ok(false)
            }
        }
    };
    let (mut posted, mut finalized) = (0, 0);
    for named in &file.indices {
        let Some(index) = held.index(named.id) else {
            continue;
        };
        let state = &index.state;
        if let Some(agreed) = &state.agreed {
            if passed(agreed.slot, config.window, slot)
                && send(
                    chain,
                    kpi.finalize_observation(named.id),
                    format!("{} epoch {}: not made final", named.card, agreed.epoch),
                )?
            {
                finalized += 1;
            }
            continue;
        }
        // the chain's average after the last epoch it stepped is the file's, or nothing more
        // is posted here
        if let (Some(average), Some(row)) = (
            state.average,
            named
                .observations
                .iter()
                .find(|row| row.epoch == state.epoch),
        ) {
            if average != row.average {
                disagreed.push(format!(
                    "{} epoch {}: the chain's average is {average} and the file's {}",
                    named.card, row.epoch, row.average
                ));
                continue;
            }
        }
        let next = named
            .observations
            .iter()
            .find(|row| state.average.is_none() || row.epoch > state.epoch);
        let Some(row) = next else {
            continue;
        };
        let vote = Vote {
            epoch: row.epoch,
            value: row.value,
            inputs: row.inputs,
        };
        if state.votes[me] == Some(vote) {
            continue; // posted, and waiting for the other attestors
        }
        if send(
            chain,
            kpi.post_observation(&key.pubkey(), named.id, vote),
            format!("{} epoch {}: not posted", named.card, row.epoch),
        )? {
            posted += 1;
        }
    }

    // what anyone may send
    let (mut counted, mut claimed, mut refunded, mut closed) = (0, 0, 0, 0);
    let mint = Address::new_from_array(config.mint);
    let token_program = Address::new_from_array(config.token_program);
    for (address, contract) in &held.contracts {
        let state = &contract.state;
        let waiting = state.next_epoch().filter(|_| slot < state.timeout_slot);
        let ready = waiting.is_some_and(|epoch| {
            held.index(contract.index)
                .is_some_and(|index| index.kept.of(epoch).is_some())
        });
        if ready
            && send(
                chain,
                kpi.settle(contract.index, address),
                format!("contract {address}: not counted"),
            )?
        {
            counted += 1;
        }
        let refund = state.refundable(slot);
        if !state.settled && !refund {
            continue;
        }
        for stake in held
            .stakes
            .iter()
            .filter(|stake| &stake.contract == address.as_array())
        {
            let taker = Address::new_from_array(stake.taker);
            // Whether any of the stake's escrow goes to the taker: all of it or none by
            // levels, and on a slope the part the taker's side has at the sum, which is
            // nothing only at or beyond one of its levels. A refund gives each side back
            // what it put in, and a taker always put something in.
            let owed = refund || taker_part(state, stake).is_none_or(|part| part > 0);
            // what is the taker's goes to tokens the taker holds: with none, it waits
            let tokens = match chain.token_accounts(&taker, &mint)?.first() {
                Some(tokens) => *tokens,
                None if owed => continue,
                // nothing goes to the taker, so the account named is not looked at
                None => kpi.pool(&Address::new_from_array(stake.maker)),
            };
            let what = if refund {
                "not refunded"
            } else {
                "not claimed"
            };
            if send(
                chain,
                kpi.pay(stake, &tokens, &token_program, refund),
                format!("contract {address}, taker {taker}: {what}"),
            )? {
                if refund {
                    refunded += 1;
                } else {
                    claimed += 1;
                }
            }
        }
    }
    for used in held.used.iter().filter(|used| slot > used.last_slot) {
        if send(
            chain,
            kpi.close_used(used),
            format!("quote {}: its record not closed", used.quote_id),
        )? {
            closed += 1;
        }
    }
    disagreed.extend(refused);
    Ok(Did {
        posted,
        finalized,
        counted,
        claimed,
        refunded,
        closed,
        failed: disagreed,
    })
}

// ─── the platform ────────────────────────────────────────────────────────────

/// List each index of the file that the chain does not hold yet, as of `from_epoch` if it is
/// given and as of the file's last observation otherwise: the average after that epoch is
/// where the chain's begins, and the attestor posts every later one. An index the chain
/// holds with another card or collar is said, and left as it is. Returns what was done.
pub fn list_indices(
    chain: &mut dyn Chain,
    kpi: &Kpi,
    platform: &Keypair,
    file: &File,
    from_epoch: Option<u64>,
) -> Res<Vec<String>> {
    let held = Held::read(chain, kpi)?;
    held.settled()?;
    let mut said = Vec::new();
    for named in &file.indices {
        if let Some(index) = held.index(named.id) {
            let same = index.card == named.card_sha256
                && (index.state.floor, index.state.cap, index.state.steps)
                    == (named.floor, named.cap, named.steps);
            if !same {
                said.push(format!(
                    "{}: the chain holds index {} with another card, collar or step",
                    named.card, named.id
                ));
            }
            continue;
        }
        let row = match from_epoch {
            Some(epoch) => named.observations.iter().find(|row| row.epoch == epoch),
            None => named.observations.last(),
        }
        .ok_or(format!(
            "{}: the file has no observation to list it from",
            named.card
        ))?;
        chain
            .send(
                &[kpi.list_index(
                    &platform.pubkey(),
                    named.id,
                    &named.card_sha256,
                    (named.floor, named.cap, named.steps),
                    Some(row.average),
                    row.epoch,
                )],
                platform,
                &[],
            )?
            .ok()?;
        said.push(format!(
            "{}: listed as index {} from epoch {}",
            named.card, named.id, row.epoch
        ));
    }
    Ok(said)
}

/// List each contract the file says may be listed now and the chain does not hold yet: an
/// over and under with its level, a range with its two, and an option as a slope with its
/// number and its two levels. `now` is the time in seconds since
/// 1970 and `slot_ms` how long a slot of this cluster lasts: the file's moments become slots
/// by them. A contract whose window began before the chain's index did is not listed, since
/// it could never settle. A contract of a card that is not approved is never listed,
/// whatever else the file says of it. Returns what was done.
pub fn list_contracts(
    chain: &mut dyn Chain,
    kpi: &Kpi,
    platform: &Keypair,
    file: &File,
    now: u64,
    slot_ms: u64,
) -> Res<Vec<String>> {
    let held = Held::read(chain, kpi)?;
    let config = *held.settled()?;
    let slot = chain.slot()?;
    let after = |moment: u64| slot + moment.saturating_sub(now) * 1_000 / slot_ms.max(1);
    let mut said = Vec::new();
    for named in file.named() {
        let (Some(levels), true, true) = (&named.levels, named.listable, named.approved) else {
            continue;
        };
        let address = named.address(kpi);
        if held.contract(&address).is_some() {
            continue;
        }
        let window = named.words();
        let Some(index) = held.index(named.index) else {
            said.push(format!("{window}: index {} is not listed", named.index));
            continue;
        };
        // every epoch of the window the index has stepped past must be one it kept
        let lost = (named.first_epoch..=named.last_epoch).find(|epoch| {
            index.state.average.is_some()
                && *epoch <= index.state.epoch
                && index.kept.of(*epoch).is_none()
                && index
                    .state
                    .agreed
                    .is_none_or(|agreed| agreed.epoch != *epoch)
        });
        if let Some(epoch) = lost {
            said.push(format!(
                "{window}: not listed, the chain's index holds no observation of epoch {epoch}"
            ));
            continue;
        }
        if named.closes_at <= now {
            said.push(format!("{window}: not listed, its entries have stopped"));
            continue;
        }
        let moments = (after(named.closes_at), after(named.times_out_at));
        let (mint, token_program) = (
            Address::new_from_array(config.mint),
            Address::new_from_array(config.token_program),
        );
        // An over and under and a range are listed as they always were. An option is listed
        // as a slope with its number.
        let step = match named.kind {
            Kind::Levels => kpi.list_contract(
                &platform.pubkey(),
                named.index,
                named.first_epoch,
                named.epochs,
                levels,
                moments,
                &mint,
                &token_program,
            ),
            Kind::Slope => kpi.list_contract_as(
                &platform.pubkey(),
                named.index,
                named.first_epoch,
                named.epochs,
                levels,
                moments,
                (named.kind, named.number),
                &mint,
                &token_program,
            ),
        };
        chain.send(&[step], platform, &[])?.ok()?;
        said.push(match levels.as_slice() {
            [low, high] if named.kind == Kind::Slope => {
                format!("{window}: listed at {address} as the slope from {low} to {high}")
            }
            [level] => format!("{window}: listed at {address} with level {level}"),
            _ => format!(
                "{window}: listed at {address} with levels {}",
                levels
                    .iter()
                    .map(|level| level.to_string())
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
        });
    }
    Ok(said)
}

// ─── the house's quotes ──────────────────────────────────────────────────────

/// Why a request is refused: an HTTP status, a word for the page and a sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

fn refuse(status: u16, code: &'static str, message: &str) -> Refusal {
    Refusal {
        status,
        code,
        message: message.to_string(),
    }
}

fn down(error: String) -> Refusal {
    Refusal {
        status: 502,
        code: "chain",
        message: format!("The chain could not be read or reached: {error}"),
    }
}

/// How long a prepared entry waits for its taker's signature, in seconds.
pub const PREPARED_SECS: u64 = 60;
/// How old the file may be before the house stops quoting from it, in seconds: two epochs.
pub const STALE_SECS: u64 = 2 * 93_000;

/// How many legs a request for a quote may have: a call and a put taken together.
pub const MAX_LEGS: usize = 2;

/// Entries prepared for one taker: one, or the two legs of a request.
struct Prepared {
    messages: Vec<Message>,
    taker: Address,
    made: u64,
}

/// A side as a request names it.
enum Side {
    Named(String),
    Numbered(u8),
}

/// One leg of a request for a quote.
struct Wanted {
    address: Address,
    side: Side,
    units: i64,
}

/// The settings of the quote service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RfqSettings {
    /// What the API's addresses begin with, before `/api`.
    pub prefix: String,
    pub network: String,
    /// The most quotes given in one minute, to all takers together.
    pub quotes_per_minute: usize,
    /// How long what was read of the chain answers the pages that ask, in seconds.
    pub hold_secs: u64,
    /// The cluster's slot, in milliseconds. A quote is good on chain for a number of slots,
    /// and this is what turns that into the seconds a page counts down.
    pub slot_ms: u64,
}

/// How long a reading of the program's accounts is kept at most, whatever the chain says of
/// its newest transaction.
const VIEW_SECS: u64 = 600;

/// What the service last read of the chain. A page asks every half minute, and every page
/// that is open asks: this is what they are answered from, so that many pages cost what one
/// does, and a chain where nothing happened costs two small requests and no reading of every
/// account.
struct View {
    held: Held,
    pool: i64,
    slot: u64,
    /// The newest transaction that named the program when the accounts were read.
    newest: Option<String>,
    /// When the accounts were read, and when the slot was.
    read_at: u64,
    looked_at: u64,
}

/// Maximum TTL in seconds for an external market maker's indicative KPI contract quote (Spec Sec. 7).
pub const MAKER_QUOTE_MAX_TTL_SECS: u64 = 30;
/// Spec Sec. 11.4: challenger bond in micro-USDC (500 USDC).
pub const CHALLENGE_BOND_USDC: i64 = 500_000_000;
/// Spec Sec. 10.5 & 11.1: registry timelock for methodology card / fee-vault updates (48 hours).
pub const REGISTRY_TIMELOCK_SECS: u64 = 48 * 3_600;

/// Canonical 7-line UTF-8 message signed by an admitted KPI maker (or its registered `quoter` key)
/// for `POST /api/maker/quotes`.
pub fn kpi_quote_message(
    maker: &str,
    contract: &str,
    side: u8,
    ask: i64,
    max_units: i64,
    expiry: u64,
) -> String {
    format!(
        "whether.market devnet kpi quote\n\
         maker: {maker}\n\
         contract: {contract}\n\
         side: {side}\n\
         ask: {ask}\n\
         max_units: {max_units}\n\
         expiry: {expiry}"
    )
}

/// One external maker's signed indicative quote on a KPI contract side (taker identity never exposed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MakerKpiQuote {
    pub maker: String,
    pub contract: String,
    pub side: u8,
    pub ask: i64,
    pub max_units: i64,
    pub expiry: u64,
    pub received: u64,
    pub signer: String,
}

/// The house's quotes: the maker whose pool backs them, the key that signs them, and the key
/// that pays a taker's fee and rent.
pub struct Rfq {
    kpi: Kpi,
    maker: Address,
    quoter: Keypair,
    relayer: Keypair,
    settings: RfqSettings,
    prepared: BTreeMap<String, Prepared>,
    /// The next quote's number. It starts at the time in milliseconds, so a service that
    /// starts again never gives a number it gave before.
    next_id: u64,
    given: Vec<u64>,
    view: Option<View>,
    /// Fresh external admitted-maker indicative quotes keyed by `(contract, side, maker)`.
    maker_quotes: BTreeMap<(String, u8, String), MakerKpiQuote>,
}

type Answer = Result<Value, Refusal>;

fn field<'a>(body: &'a Value, name: &str) -> Result<&'a Value, Refusal> {
    body.get(name)
        .filter(|found| !found.is_null())
        .ok_or_else(|| refuse(400, "missing", &format!("The request has no `{name}`.")))
}

fn address_of(body: &Value, name: &str) -> Result<Address, Refusal> {
    field(body, name)?
        .as_str()
        .and_then(|text| crate::cli::address(text).ok())
        .ok_or_else(|| refuse(400, "address", &format!("`{name}` is not an address.")))
}

/// A price in millionths of the payout, as a decimal for a person.
fn price_text(price: i64) -> String {
    format!("{}.{:06}", price / PAYOUT, price % PAYOUT)
}

impl Rfq {
    pub fn new(
        kpi: Kpi,
        maker: Address,
        quoter: Keypair,
        relayer: Keypair,
        settings: RfqSettings,
        now_ms: u64,
    ) -> Self {
        Rfq {
            kpi,
            maker,
            quoter,
            relayer,
            settings,
            prepared: BTreeMap::new(),
            next_id: now_ms << 12,
            given: Vec::new(),
            view: None,
            maker_quotes: BTreeMap::new(),
        }
    }

    /// One request. `now` is the time in seconds since 1970.
    pub fn handle(
        &mut self,
        chain: &mut dyn Chain,
        file: &File,
        now: u64,
        request: &Request,
    ) -> Response {
        let api = format!("{}/api/", self.settings.prefix);
        let Some(name) = request.path.strip_prefix(&api) else {
            return Response::error(404, "not_found", "There is nothing at this address.");
        };
        let answer = match (request.method.as_str(), name) {
            ("GET", "contracts") => self.contracts(chain, file, now),
            ("GET", "options") => self.options(chain, file, now),
            ("GET", "stakes") => self.stakes(chain, now, request),
            ("GET", "governance") => self.governance(chain, now),
            ("GET", "maker/quotes") => {
                let contract = request.query.get("contract").map(String::as_str);
                self.list_maker_quotes(chain, now, contract)
            }
            ("POST", "maker/quotes") => self.submit_maker_quote(chain, now, &request.body),
            ("POST", "quote") => self.quote(chain, file, now, &request.body),
            ("POST", "enter") => self.enter(chain, now, &request.body),
            _ => Err(refuse(
                404,
                "not_found",
                "There is nothing at this address.",
            )),
        };
        match answer {
            Ok(value) => Response::json(200, &value),
            Err(refusal) => Response::error(refusal.status, refusal.code, &refusal.message),
        }
    }

    /// What the file's price is good for now: a side's ask, or why there is none.
    fn ask(
        &self,
        held: &Held,
        file: &File,
        contract: &ContractAccount,
        named: &FileContract,
        side: u8,
        (slot, now): (u64, u64),
    ) -> Result<i64, Refusal> {
        let closed = || refuse(409, "closed", "This contract takes no entry any more.");
        if contract.state.settled || slot >= contract.state.close_slot || now >= named.closes_at {
            return Err(closed());
        }
        if held.config.is_some_and(|config| config.paused) {
            return Err(refuse(409, "paused", "New entries are paused."));
        }
        // a card that is proposed is not quoted, whatever the chain holds of it
        if !named.approved {
            return Err(refuse(
                409,
                "no_offer",
                "The house does not quote this contract: its card is not approved.",
            ));
        }
        // the price is made from the observations the file knew of the contract's own index:
        // it is good only while the chain's index has stepped no further, and for two epochs
        // at most
        let known = named.as_of.unwrap_or(file.epoch);
        let ahead = held
            .index(contract.index)
            .is_some_and(|index| index.state.average.is_some() && index.state.epoch > known);
        if ahead || now.saturating_sub(file.written_at) > STALE_SECS {
            return Err(refuse(
                409,
                "stale",
                "The house's price is older than the index. It quotes again with the next one.",
            ));
        }
        let levels = &contract.state.levels[..usize::from(contract.state.level_count)];
        if named.levels.as_deref() != Some(levels) {
            return Err(refuse(
                409,
                "level",
                "The contract's levels are not the ones the house prices.",
            ));
        }
        named
            .ask(side)
            .ok_or_else(|| refuse(409, "no_offer", "The house does not offer this side now."))
    }

    /// Read the chain for the pages, if what is kept is too old to answer them. Inside
    /// `hold_secs` nothing is asked. After it the chain is asked for the newest transaction
    /// that names the program and for its slot, and the accounts are read again only if that
    /// transaction is another one: nothing the program holds changes without one.
    fn look(&mut self, chain: &mut dyn Chain, now: u64) -> Result<&View, Refusal> {
        let held_still = self
            .view
            .as_ref()
            .is_some_and(|view| now.saturating_sub(view.looked_at) < self.settings.hold_secs);
        if !held_still {
            let newest = chain.newest(&self.kpi.id).map_err(down)?;
            let slot = chain.slot().map_err(down)?;
            match self.view.as_mut() {
                Some(view)
                    if view.newest == newest && now.saturating_sub(view.read_at) < VIEW_SECS =>
                {
                    view.slot = slot;
                    view.looked_at = now;
                }
                _ => {
                    let held = Held::read(chain, &self.kpi).map_err(down)?;
                    let pool = self.pool(chain, &held)?;
                    self.view = Some(View {
                        held,
                        pool,
                        slot,
                        newest,
                        read_at: now,
                        looked_at: now,
                    });
                }
            }
        }
        self.view
            .as_ref()
            .ok_or_else(|| down("the chain was read and nothing is kept of it".into()))
    }

    /// What a page is told beside the rows it asked for: who it deals with, and the
    /// program's own settings.
    fn envelope(&self, view: &View, file: &File) -> serde_json::Map<String, Value> {
        let held = &view.held;
        let told = json!({
            "network": self.settings.network,
            "test_tokens": true,
            "slot": view.slot,
            // what a taker's page checks an entry against before their key signs it
            "program": self.kpi.id.to_string(),
            "relayer": self.relayer.pubkey().to_string(),
            "maker": self.maker.to_string(),
            "pool": price_text(view.pool),
            "most_units": file.quote_units,
            // How long a quote is good for, for the page's countdown: the chain takes it for
            // the file's slots, and this service keeps the prepared entry no longer than its
            // own limit. The lesser of the two, and a second at least.
            "quote_secs": (file.quote_slots * self.settings.slot_ms / 1000).clamp(1, PREPARED_SECS),
            // the program's own settings, for the page's account of how a value becomes final
            "attestors": held.config.map(|config| json!({
                "needed": config.needed, "of": config.attestor_count,
            })),
            "window_slots": held.config.map(|config| config.window),
            "fee_bps": held.config.map(|config| config.fee_bps),
        });
        match told {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        }
    }

    /// Where a contract stands, in a word.
    fn state_of(state: &Contract, slot: u64) -> &'static str {
        if state.settled {
            "settled"
        } else if state.refundable(slot) {
            "pays back"
        } else if slot >= state.close_slot {
            "closed"
        } else {
            "open"
        }
    }

    /// The contracts by levels the chain holds: the over and unders and the ranges. An
    /// option is a slope, and is among the options.
    fn contracts(&mut self, chain: &mut dyn Chain, file: &File, now: u64) -> Answer {
        self.look(chain, now)?;
        let Some(view) = self.view.as_ref() else {
            return Err(down("the chain was read and nothing is kept of it".into()));
        };
        let (held, slot) = (&view.held, view.slot);
        let mut listed = Vec::new();
        for (address, contract) in &held.contracts {
            let state = &contract.state;
            if state.kind != Kind::Levels {
                continue;
            }
            let status = Self::state_of(state, slot);
            let named = file.contract_at(&self.kpi, address);
            // Automatically retire expired/settled zero-open-interest contracts once they roll
            // out of the active onchain schedule; any contract with open_units > 0 stays visible
            // so holders can always claim or refund.
            if named.is_none()
                && state.open_units == 0
                && matches!(status, "settled" | "pays back")
            {
                continue;
            }
            let asks = |side: u8| {
                named
                    .and_then(|named| {
                        self.ask(held, file, contract, named, side, (slot, now))
                            .ok()
                    })
                    .map(price_text)
            };
            let index = held.index(contract.index);
            let range = state.level_count > 1;
            // every side by its number, with its name and what the house offers it at
            let sides: Vec<Value> = (0..state.sides())
                .map(|side| {
                    json!({
                        "side": side,
                        "name": side_of(state, side),
                        "ask": asks(side),
                    })
                })
                .collect();
            listed.push(json!({
                "contract": address.to_string(),
                "card": named.map(|named| named.card.clone()),
                "kind": kind_of(state),
                "index": contract.index,
                "first_epoch": state.first_epoch,
                "last_epoch": state.last_epoch(),
                "level": price_text(state.levels[0]),
                "levels": state.levels[..usize::from(state.level_count)]
                    .iter()
                    .map(|level| price_text(*level))
                    .collect::<Vec<_>>(),
                "sides": sides,
                "settles_on": named.map(|named| named.settles_on),
                "closes_at": named.map(|named| named.closes_at),
                "state": Self::state_of(state, slot),
                "counted": state.counted,
                "sum": price_text(state.sum),
                "outcome": state
                    .settled
                    .then(|| side_of(state, state.outcome))
                    .flatten(),
                "outcome_side": state.settled.then_some(state.outcome),
                "open_units": state.open_units,
                // YES and NO of an over and under, as they have always been named. A range
                // has neither: its sides are in `sides`.
                "asks": if range {
                    json!({"yes": null, "no": null})
                } else {
                    json!({"yes": asks(1), "no": asks(0)})
                },
                "index_epoch": index.map(|index| index.state.epoch),
                "index_value": index.map(|index| price_text(index.state.index)),
            }));
        }
        let mut told = self.envelope(view, file);
        told.insert("contracts".into(), Value::Array(listed));
        Ok(Value::Object(told))
    }

    /// The options the chain holds: every slope, as a call or a put with its strike, its
    /// cap or floor, its state and what each of its two sides is offered at. Whoever takes
    /// the option's side buys it, and whoever takes the other writes it.
    fn options(&mut self, chain: &mut dyn Chain, file: &File, now: u64) -> Answer {
        self.look(chain, now)?;
        let Some(view) = self.view.as_ref() else {
            return Err(down("the chain was read and nothing is kept of it".into()));
        };
        let (held, slot) = (&view.held, view.slot);
        let mut listed = Vec::new();
        for (address, contract) in &held.contracts {
            let state = &contract.state;
            if state.kind != Kind::Slope {
                continue;
            }
            let status = Self::state_of(state, slot);
            let named = file.contract_at(&self.kpi, address);
            if named.is_none()
                && state.open_units == 0
                && matches!(status, "settled" | "pays back")
            {
                continue;
            }
            let option = OptionKind::of(contract.number);
            let index = held.index(contract.index);
            let sides: Vec<Value> = (0..state.sides())
                .map(|side| {
                    json!({
                        "side": side,
                        "name": side_of(state, side),
                        "takes": if side == option.side() { "buy" } else { "write" },
                        "ask": named
                            .and_then(|named| {
                                self.ask(held, file, contract, named, side, (slot, now)).ok()
                            })
                            .map(price_text),
                    })
                })
                .collect();
            // once settled, the share of a unit its high side is paid, by the program's rule
            let high_share = state
                .settled
                .then(|| slope(1, state.sum, state.levels[0], state.levels[1]).ok())
                .flatten()
                .map(|split| price_text(split.high));
            listed.push(json!({
                "contract": address.to_string(),
                "card": named.map(|named| named.card.clone()),
                "kind": kind_of(state),
                "option": option.name(),
                "option_side": option.side(),
                "number": contract.number,
                "index": contract.index,
                "first_epoch": state.first_epoch,
                "last_epoch": state.last_epoch(),
                "epochs": state.epochs,
                "strike": price_text(option.strike(&state.levels)),
                "levels": [price_text(state.levels[0]), price_text(state.levels[1])],
                "sides": sides,
                "settles_on": named.map(|named| named.settles_on),
                "closes_at": named.map(|named| named.closes_at),
                "state": Self::state_of(state, slot),
                "counted": state.counted,
                "sum": price_text(state.sum),
                "high_share": high_share,
                "open_units": state.open_units,
                "index_epoch": index.map(|index| index.state.epoch),
                "index_value": index.map(|index| price_text(index.state.index)),
            }));
        }
        let mut told = self.envelope(view, file);
        told.insert("options".into(), Value::Array(listed));
        Ok(Value::Object(told))
    }

    fn pool(&self, chain: &mut dyn Chain, held: &Held) -> Result<i64, Refusal> {
        held.settled().map_err(down)?;
        let account = chain.account(&self.kpi.pool(&self.maker)).map_err(down)?;
        Ok(account
            .filter(|account| account.data.len() >= 72)
            .map_or(0, |account| {
                u64::from_le_bytes(account.data[64..72].try_into().expect("8 bytes")) as i64
            }))
    }

    fn stakes(&mut self, chain: &mut dyn Chain, now: u64, request: &Request) -> Answer {
        let taker = request
            .query
            .get("taker")
            .and_then(|text| crate::cli::address(text).ok())
            .ok_or_else(|| refuse(400, "address", "`taker` is not an address."))?;
        let view = self.look(chain, now)?;
        let (held, slot) = (&view.held, view.slot);
        let stakes: Vec<Value> = held
            .stakes
            .iter()
            .filter(|stake| stake.taker == taker.to_bytes())
            .map(|stake| {
                let address = Address::new_from_array(stake.contract);
                let contract = held.contract(&address);
                let state = contract.map(|contract| contract.state);
                if let Some((contract, state)) = contract
                    .zip(state)
                    .filter(|(_, state)| state.kind == Kind::Slope)
                {
                    // a stake on an option: which option, whether it was bought or written,
                    // and once the option has settled what the stake is paid
                    let option = OptionKind::of(contract.number);
                    return json!({
                        "contract": address.to_string(),
                        "kind": kind_of(&state),
                        "option": option.name(),
                        "strike": price_text(option.strike(&state.levels)),
                        "levels": [price_text(state.levels[0]), price_text(state.levels[1])],
                        "side": side_of(&state, stake.state.side),
                        "side_number": stake.state.side,
                        "takes": if stake.state.side == option.side() { "buy" } else { "write" },
                        "units": stake.state.units,
                        "paid": price_text(stake.state.taker_paid),
                        "state": if state.settled {
                            "settled"
                        } else if state.refundable(slot) {
                            "pays back"
                        } else {
                            "open"
                        },
                        "receives": state
                            .settled
                            .then(|| taker_part(&state, stake))
                            .flatten()
                            .map(price_text),
                    });
                }
                // a stake is held only on a contract the chain holds, so its side has a name
                let level_count = state.map_or(1, |state| state.level_count);
                json!({
                    "contract": address.to_string(),
                    "kind": kind_name(level_count),
                    "side": side_name(level_count, stake.state.side),
                    "side_number": stake.state.side,
                    "units": stake.state.units,
                    "paid": price_text(stake.state.taker_paid),
                    "state": state.map(|state| if state.settled {
                        if state.outcome == stake.state.side { "won" } else { "lost" }
                    } else if state.refundable(slot) {
                        "pays back"
                    } else {
                        "open"
                    }),
                })
            })
            .collect();
        Ok(json!({"taker": taker.to_string(), "stakes": stakes}))
    }

    /// One leg of a request for a quote, as it was asked: a contract, a side by its name or
    /// its number, and a size. Which sides the contract has is known once the chain is read.
    fn wanted(file: &File, body: &Value) -> Result<Wanted, Refusal> {
        let address = address_of(body, "contract")?;
        let bad_side = || {
            refuse(
                400,
                "side",
                "`side` is yes or no for an over and under, low, mid or high for a range, low \
                 or high for an option, or the side's number.",
            )
        };
        let asked = field(body, "side")?;
        let side = match (asked.as_str(), asked.as_u64()) {
            (Some(name), _) if ["no", "yes", "low", "mid", "high"].contains(&name) => {
                Side::Named(name.to_string())
            }
            (None, Some(number)) if number <= MAX_LEVELS as u64 => Side::Numbered(number as u8),
            _ => return Err(bad_side()),
        };
        let units = field(body, "units")?
            .as_i64()
            .filter(|units| (1..=file.quote_units).contains(units))
            .ok_or_else(|| {
                refuse(
                    400,
                    "units",
                    &format!("`units` is a whole number from 1 to {}.", file.quote_units),
                )
            })?;
        Ok(Wanted {
            address,
            side,
            units,
        })
    }

    /// A quote for one taker, signed by the house's quoting key, in a transaction that waits
    /// for the taker's own signature. The service's key pays its fee and the rent.
    ///
    /// A request names one contract, a side and a size, or `legs`: two of those, for a call
    /// and a put taken together. Each leg is a quote and a transaction of its own, since one
    /// transaction of Solana is too short to hold two quotes' checks: the two are prepared
    /// together, signed together by the taker and sent one after the other.
    fn quote(&mut self, chain: &mut dyn Chain, file: &File, now: u64, body: &[u8]) -> Answer {
        let body: Value = serde_json::from_slice(body)
            .map_err(|_| refuse(400, "body", "The request is not JSON."))?;
        let taker = address_of(&body, "taker")?;
        let legs = match body.get("legs") {
            None => vec![Self::wanted(file, &body)?],
            Some(given) => {
                let given = given
                    .as_array()
                    .filter(|given| given.len() == MAX_LEGS)
                    .ok_or_else(|| refuse(400, "legs", "`legs` is two legs: no more, no fewer."))?;
                let mut legs = Vec::new();
                for leg in given {
                    legs.push(Self::wanted(file, leg)?);
                }
                legs
            }
        };
        let together = body.get("legs").is_some();
        if taker == self.maker || taker == self.relayer.pubkey() {
            return Err(refuse(400, "taker", "The house does not quote itself."));
        }
        self.given.retain(|at| now.saturating_sub(*at) < 60);
        if self.given.len() + legs.len() > self.settings.quotes_per_minute {
            return Err(refuse(
                429,
                "busy",
                "Too many quotes were asked for. Try again soon.",
            ));
        }

        let held = Held::read(chain, &self.kpi).map_err(down)?;
        let config = *held.settled().map_err(down)?;
        let slot = chain.slot().map_err(down)?;
        let mut priced = Vec::new();
        for leg in &legs {
            let contract = held
                .contract(&leg.address)
                .ok_or_else(|| refuse(404, "contract", "No contract is at this address."))?;
            let state = &contract.state;
            // the side asked for is one of this contract's, by the name the contract's own
            // kind gives it or by its number
            let side = match &leg.side {
                Side::Named(name) => {
                    (0..state.sides()).find(|side| side_of(state, *side) == Some(name.as_str()))
                }
                Side::Numbered(number) => Some(*number).filter(|side| *side < state.sides()),
            }
            .ok_or_else(|| refuse(400, "side", "`side` is not a side of this contract."))?;
            let named = file.contract_at(&self.kpi, &leg.address).ok_or_else(|| {
                refuse(409, "no_offer", "The house does not price this contract.")
            })?;
            let price = self.ask(&held, file, contract, named, side, (slot, now))?;
            priced.push((leg, contract, side, price));
        }
        if together && priced[0].0.address == priced[1].0.address && priced[0].2 == priced[1].2 {
            return Err(refuse(
                400,
                "legs",
                "The two legs are one side of one contract: ask for it once.",
            ));
        }
        let maker = held
            .makers
            .iter()
            .find(|maker| maker.key == self.maker.to_bytes())
            .filter(|maker| maker.admitted)
            .ok_or_else(|| refuse(409, "maker", "The house is not admitted as a maker."))?;
        if maker.quoter != self.quoter.pubkey().to_bytes() {
            return Err(down(
                "the quoting key is not the one the chain names".into(),
            ));
        }
        // what each leg moves, by the program's own rule for the contract's kind: a slope's
        // fee is not an over and under's
        let mut entries = Vec::new();
        for (leg, contract, _, price) in &priced {
            entries.push(
                enter_as(contract.state.kind, leg.units, *price, config.fee_bps).map_err(|_| {
                    refuse(400, "units", "This size cannot be entered at this price.")
                })?,
            );
        }
        let locked: i64 = entries.iter().map(|entry| entry.maker).sum();
        if self.pool(chain, &held)? < locked {
            return Err(refuse(
                409,
                "pool",
                "The house's pool cannot back this size now.",
            ));
        }
        let ring_mode = body.get("ring").and_then(Value::as_bool).unwrap_or(false);
        let mint = Address::new_from_array(config.mint);
        let tokens = chain
            .token_accounts(&taker, &mint)
            .map_err(down)?
            .first()
            .copied()
            .ok_or_else(|| refuse(409, "tokens", "This address holds no test USDC yet."))?;
        if together && !ring_mode {
            // Two legs are two transactions, and the first may land where the second does
            // not. What the taker holds is checked against both before either is prepared,
            // so that is not why the second would fail.
            let needed: i64 = entries.iter().map(|entry| entry.taker + entry.fee).sum();
            let has = chain
                .account(&tokens)
                .map_err(down)?
                .filter(|account| account.data.len() >= 72)
                .map_or(0, |account| {
                    u64::from_le_bytes(account.data[64..72].try_into().expect("8 bytes")) as i64
                });
            if has < needed {
                return Err(refuse(
                    409,
                    "balance",
                    "This address holds too little test USDC for the two legs together.",
                ));
            }
        }

        let blockhash = chain.blockhash().map_err(down)?;
        let last_slot = slot + file.quote_slots;
        let (mut messages, mut told) = (Vec::new(), Vec::new());
        let mut first_id = None;
        for ((leg, contract, side, price), entry) in priced.iter().zip(&entries) {
            let quote = Quote {
                side: *side,
                units: leg.units,
                price: *price,
                last_slot,
                id: self.next_id,
            };
            self.next_id += 1;
            first_id.get_or_insert(quote.id);
            let bytes = quote.bytes(
                &self.kpi.id.to_bytes(),
                &self.maker.to_bytes(),
                &taker.to_bytes(),
                &leg.address.to_bytes(),
            );
            let sig = self.quoter.sign_message(&bytes);
            let sig_hex: String = sig.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            let steps = [
                signed_check(&self.quoter, &bytes),
                self.kpi.enter(
                    &taker,
                    &self.relayer.pubkey(),
                    &leg.address,
                    &self.maker,
                    &tokens,
                    &Address::new_from_array(config.token_program),
                    leg.units,
                    &quote,
                ),
            ];
            let message =
                Message::new_with_blockhash(&steps, Some(&self.relayer.pubkey()), &blockhash);
            let state = &contract.state;
            let mut row = json!({
                "message": base64::engine::general_purpose::STANDARD.encode(message.serialize()),
                "contract": leg.address.to_string(),
                "side": side_of(state, *side),
                "side_number": side,
                "units": leg.units,
                "price": price_text(*price),
                "pays": price_text(entry.taker),
                "fee": price_text(entry.fee),
                "wins": price_text(leg.units * PAYOUT),
            });
            if ring_mode {
                row["maker"] = json!(self.maker.to_string());
                row["quoter"] = json!(self.quoter.pubkey().to_string());
                row["kind"] = json!(kind_of(state));
                row["quote_units"] = json!(leg.units);
                row["price_raw"] = json!(*price);
                row["pays_raw"] = json!(entry.taker);
                row["fee_raw"] = json!(entry.fee);
                row["last_slot"] = json!(last_slot);
                row["quote_id"] = json!(quote.id);
                row["quote_signature"] = json!(sig_hex);
            }
            if state.kind == Kind::Slope {
                // what an option's quote says beside an over and under's: which option, its
                // strike and whether this side buys it or writes it
                let option = OptionKind::of(contract.number);
                row["kind"] = json!(kind_of(state));
                row["option"] = json!(option.name());
                row["strike"] = json!(price_text(option.strike(&state.levels)));
                row["takes"] = json!(if *side == option.side() {
                    "buy"
                } else {
                    "write"
                });
            }
            messages.push(message);
            told.push(row);
        }
        let id = format!("{:016x}", first_id.unwrap_or(self.next_id));
        self.prepared
            .retain(|_, waiting| now.saturating_sub(waiting.made) < PREPARED_SECS);
        self.prepared.insert(
            id.clone(),
            Prepared {
                messages,
                taker,
                made: now,
            },
        );
        for _ in &legs {
            self.given.push(now);
        }
        let mut answer = json!({
            "id": id,
            "network": self.settings.network,
            "test_tokens": true,
            "last_slot": last_slot,
            "slot": slot,
        });
        if together {
            answer["pays"] = json!(price_text(entries.iter().map(|entry| entry.taker).sum()));
            answer["fee"] = json!(price_text(entries.iter().map(|entry| entry.fee).sum()));
            answer["legs"] = Value::Array(told);
        } else if let Some(Value::Object(row)) = told.pop() {
            // one contract asked for by itself is answered as it always was
            for (name, value) in row {
                answer[name] = value;
            }
        }
        Ok(answer)
    }

    /// The taker's signature of a prepared entry, or of each of two prepared together. Each
    /// is checked against the message kept here before anything is sent. The service's own
    /// signature is put beside it, and the entries are sent in order: if the chain refuses
    /// one, none after it is sent.
    fn enter(&mut self, chain: &mut dyn Chain, now: u64, body: &[u8]) -> Answer {
        let body: Value = serde_json::from_slice(body)
            .map_err(|_| refuse(400, "body", "The request is not JSON."))?;
        let id = field(&body, "id")?.as_str().unwrap_or("").to_string();
        let bad = || refuse(400, "signature", "`signature` is not a signature.");
        let read = |given: &Value| -> Result<Signature, Refusal> {
            given
                .as_str()
                .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
                .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok())
                .map(Signature::from)
                .ok_or_else(bad)
        };
        let together = body.get("signatures").is_some();
        let theirs: Vec<Signature> = match body.get("signatures") {
            Some(given) => given
                .as_array()
                .ok_or_else(bad)?
                .iter()
                .map(read)
                .collect::<Result<_, _>>()?,
            None => vec![read(field(&body, "signature")?)?],
        };
        let gone = || refuse(410, "gone", "This quote is gone. Ask for another.");
        let waiting = self
            .prepared
            .remove(&id)
            .filter(|waiting| now.saturating_sub(waiting.made) < PREPARED_SECS)
            .ok_or_else(gone)?;
        if theirs.len() != waiting.messages.len() {
            return Err(refuse(
                400,
                "signature",
                "There is not one signature for each entry that was prepared.",
            ));
        }
        // every signature is the taker's on its own entry, or nothing is sent
        let mut ready = Vec::new();
        for (message, signature) in waiting.messages.into_iter().zip(theirs) {
            let bytes = message.serialize();
            if !signature.verify(waiting.taker.as_ref(), &bytes) {
                return Err(refuse(
                    400,
                    "signature",
                    "The signature is not the taker's on this entry.",
                ));
            }
            let mut transaction = Transaction::new_unsigned(message);
            let signers = transaction.message.header.num_required_signatures as usize;
            for (at, key) in transaction.message.account_keys[..signers]
                .iter()
                .enumerate()
            {
                if *key == self.relayer.pubkey() {
                    transaction.signatures[at] = self.relayer.sign_message(&bytes);
                } else if *key == waiting.taker {
                    transaction.signatures[at] = signature;
                } else {
                    return Err(down(
                        "a prepared entry names a signer that is neither party".into(),
                    ));
                }
            }
            ready.push(transaction);
        }
        let mut entered = Vec::new();
        let mut refused = None;
        for (leg, transaction) in ready.iter().enumerate() {
            let landed = chain.submit(transaction);
            // whatever it did, the pages are answered from a new reading
            self.view = None;
            match landed {
                Ok(landed) => match landed.error {
                    None => {
                        entered.push(json!({"signature": landed.signature, "slot": landed.slot}))
                    }
                    Some(error) => {
                        refused = Some((leg, format!("The chain refused the entry: {error}")));
                        break;
                    }
                },
                // one entry may have landed already: say so, and not only that the chain
                // could not be reached
                Err(error) if !entered.is_empty() => {
                    refused = Some((leg, down(error).message));
                    break;
                }
                Err(error) => return Err(down(error)),
            }
        }
        match (together, entered.pop(), refused) {
            (false, Some(landed), None) => Ok(landed),
            (_, None, Some((_, message))) => Err(refuse(409, "refused", &message)),
            (true, Some(last), refused) => {
                entered.push(last);
                Ok(json!({
                    "entered": entered,
                    "refused": refused.map(|(leg, message)| json!({"leg": leg, "message": message})),
                }))
            }
            _ => Err(down("an entry was sent and nothing is known of it".into())),
        }
    }

    /// `GET /api/governance`: live on-chain index governance state (attestors, quorum,
    /// challenge window, challenge bond, 48-hour registry timelock, ring CPI authorization,
    /// and every on-chain index card hash & replay state; Spec v1.1 Sec. 10.5 & 11.4).
    fn governance(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let network = self.settings.network.clone();
        let program = self.kpi.id.to_string();
        let ring_pda = self.kpi.ring();
        let ring_auth = chain
            .account(&ring_pda)
            .map_err(down)?
            .and_then(|acc| {
                let d = &acc.data;
                if d.len() == whether_kpi::state::Ring::LEN
                    && d[0] == whether_kpi::state::KIND_RING
                    && d[1] == whether_kpi::state::LAYOUT_VERSION
                {
                    whether_kpi::state::Ring::load(d)
                        .authority
                        .map(|k| Address::new_from_array(k).to_string())
                } else {
                    None
                }
            });
        let view = self.look(chain, now)?;
        let config = view
            .held
            .config
            .ok_or_else(|| refuse(503, "uninitialized", "The KPI program is not initialized."))?;
        let attestors: Vec<String> = config.attestors[..usize::from(config.attestor_count).min(3)]
            .iter()
            .map(|k| Address::new_from_array(*k).to_string())
            .collect();
        let indices: Vec<Value> = view
            .held
            .indices
            .iter()
            .map(|idx| {
                let pending_challenge = idx.state.agreed.as_ref().map(|a| {
                    let finalizes_at_slot = a.slot.saturating_add(config.window);
                    json!({
                        "epoch": a.epoch,
                        "value": a.value,
                        "agreed_slot": a.slot,
                        "finalizes_at_slot": finalizes_at_slot,
                        "slots_remaining": finalizes_at_slot.saturating_sub(view.slot),
                        "inputs_sha256": hex32(&a.inputs),
                    })
                });
                json!({
                    "id": idx.id,
                    "card_sha256": hex32(&idx.card),
                    "epoch": idx.state.epoch,
                    "index": idx.state.index,
                    "average": idx.state.average,
                    "steps": idx.state.steps,
                    "floor": idx.state.floor,
                    "cap": idx.state.cap,
                    "kept_count": idx.kept.count,
                    "pending_challenge": pending_challenge,
                })
            })
            .collect();
        let admitted_makers: Vec<Value> = view
            .held
            .makers
            .iter()
            .filter(|m| m.admitted)
            .map(|m| {
                json!({
                    "maker": Address::new_from_array(m.key).to_string(),
                    "quoter": Address::new_from_array(m.quoter).to_string(),
                })
            })
            .collect();
        Ok(json!({
            "network": network,
            "program": program,
            "slot": view.slot,
            "time": now,
            "paused": config.paused,
            "fee_bps": config.fee_bps,
            "maker_rebate_bps": 2,
            "attestor_count": config.attestor_count,
            "attestor_quorum": config.needed,
            "attestors": attestors,
            "challenge_window_slots": config.window,
            "challenge_bond_usdc": CHALLENGE_BOND_USDC,
            "registry_timelock_secs": REGISTRY_TIMELOCK_SECS,
            "ring_pda": ring_pda.to_string(),
            "ring_authorized": ring_auth,
            "admitted_makers": admitted_makers,
            "indices": indices,
        }))
    }

    /// `POST /api/maker/quotes`: accepts an Ed25519-signed indicative quote from an admitted
    /// `program/kpi` market maker (or its registered `quoter` key) with max 30s TTL (Spec Sec. 7
    /// & 10.6 — taker identities are never shared with makers).
    fn submit_maker_quote(&mut self, chain: &mut dyn Chain, now: u64, raw: &[u8]) -> Answer {
        let body: Value = serde_json::from_slice(raw)
            .map_err(|_| refuse(400, "body", "The request is not JSON."))?;
        let maker = address_of(&body, "maker")?;
        let contract = address_of(&body, "contract")?;
        let side = field(&body, "side")?
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| refuse(400, "side", "`side` must be an integer side index (0..=2)."))?;
        let ask = field(&body, "ask")?
            .as_i64()
            .filter(|&a| a > 0 && a < PAYOUT)
            .ok_or_else(|| {
                refuse(
                    400,
                    "ask",
                    "`ask` must be strictly between 0 and 1,000,000 micro-USDC.",
                )
            })?;
        let max_units = field(&body, "max_units")?
            .as_i64()
            .filter(|&u| u > 0)
            .ok_or_else(|| refuse(400, "max_units", "`max_units` must be positive."))?;
        let expiry = field(&body, "expiry")?
            .as_u64()
            .ok_or_else(|| refuse(400, "expiry", "`expiry` must be a unix timestamp in seconds."))?;
        if expiry <= now {
            return Err(refuse(400, "expired", "Quote `expiry` is already in the past."));
        }
        if expiry > now.saturating_add(MAKER_QUOTE_MAX_TTL_SECS) {
            return Err(refuse(
                400,
                "ttl",
                &format!("Quote TTL exceeds the {MAKER_QUOTE_MAX_TTL_SECS}-second maximum."),
            ));
        }
        let sig_bytes: [u8; 64] = field(&body, "signature")?
            .as_str()
            .and_then(|t| bs58::decode(t).into_vec().ok())
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| {
                refuse(
                    400,
                    "signature",
                    "`signature` must be a 64-byte base58 Ed25519 signature.",
                )
            })?;
        let (quoter_key, side_count) = {
            let view = self.look(chain, now)?;
            let found_maker = view
                .held
                .makers
                .iter()
                .find(|m| m.admitted && m.key == maker.to_bytes())
                .ok_or_else(|| {
                    refuse(
                        403,
                        "not_admitted",
                        "Only admitted KPI market makers may submit quotes.",
                    )
                })?;
            let found_contract = view.held.contract(&contract).ok_or_else(|| {
                refuse(404, "unknown_contract", "That contract is not on chain.")
            })?;
            if found_contract.state.settled {
                return Err(refuse(409, "settled", "That contract is already settled."));
            }
            let side_count = match found_contract.state.kind {
                Kind::Slope => 2u8,
                Kind::Levels => found_contract.state.level_count + 1,
            };
            (Address::new_from_array(found_maker.quoter), side_count)
        };
        if side >= side_count {
            return Err(refuse(400, "side", "Side index out of range for this contract."));
        }
        let maker_str = maker.to_string();
        let contract_str = contract.to_string();
        let canonical = kpi_quote_message(&maker_str, &contract_str, side, ask, max_units, expiry);
        let sig = Signature::from(sig_bytes);
        let signer = if sig.verify(maker.as_ref(), canonical.as_bytes()) {
            maker_str.clone()
        } else if quoter_key.to_bytes() != [0u8; 32]
            && sig.verify(quoter_key.as_ref(), canonical.as_bytes())
        {
            quoter_key.to_string()
        } else {
            return Err(refuse(
                403,
                "signature",
                "Signature does not match the maker key or its registered quoter key.",
            ));
        };
        self.maker_quotes.retain(|_, q| q.expiry > now);
        let quote = MakerKpiQuote {
            maker: maker_str.clone(),
            contract: contract_str.clone(),
            side,
            ask,
            max_units,
            expiry,
            received: now,
            signer: signer.clone(),
        };
        self.maker_quotes
            .insert((contract_str.clone(), side, maker_str.clone()), quote);
        Ok(json!({
            "accepted": true,
            "maker": maker_str,
            "contract": contract_str,
            "side": side,
            "ask": ask,
            "ask_text": price_text(ask),
            "max_units": max_units,
            "expiry": expiry,
            "ttl_secs": expiry.saturating_sub(now),
            "signer": signer,
        }))
    }

    /// `GET /api/maker/quotes`: returns fresh external maker indicative quotes and implied
    /// binary/range probabilities per contract (Spec Sec. 7).
    fn list_maker_quotes(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        filter_contract: Option<&str>,
    ) -> Answer {
        let network = self.settings.network.clone();
        let slot = self.look(chain, now)?.slot;
        self.maker_quotes.retain(|_, q| q.expiry > now);
        let quotes: Vec<Value> = self
            .maker_quotes
            .values()
            .filter(|q| filter_contract.is_none_or(|c| q.contract == c))
            .map(|q| {
                json!({
                    "maker": q.maker,
                    "contract": q.contract,
                    "side": q.side,
                    "ask": q.ask,
                    "ask_text": price_text(q.ask),
                    "max_units": q.max_units,
                    "expiry": q.expiry,
                    "ttl_secs": q.expiry.saturating_sub(now),
                    "received": q.received,
                    "signer": q.signer,
                })
            })
            .collect();
        // Compute best ask per (contract, side) and implied binary probabilities
        let mut by_contract: BTreeMap<String, BTreeMap<u8, (i64, usize)>> = BTreeMap::new();
        for q in self
            .maker_quotes
            .values()
            .filter(|q| filter_contract.is_none_or(|c| q.contract == c))
        {
            let side_map = by_contract.entry(q.contract.clone()).or_default();
            side_map
                .entry(q.side)
                .and_modify(|(best, count)| {
                    if q.ask < *best {
                        *best = q.ask;
                    }
                    *count += 1;
                })
                .or_insert((q.ask, 1));
        }
        let implied: Vec<Value> = by_contract
            .into_iter()
            .map(|(contract, sides)| {
                let best_no = sides.get(&0).map(|(a, _)| *a);
                let best_yes = sides.get(&1).map(|(a, _)| *a);
                let implied_yes_bps = match (best_yes, best_no) {
                    (Some(y), Some(n)) => {
                        let mid = (i128::from(y) + i128::from(PAYOUT - n)) / 2;
                        Some(((mid * 10_000) / i128::from(PAYOUT)) as i64)
                    }
                    (Some(y), None) => Some(((i128::from(y) * 10_000) / i128::from(PAYOUT)) as i64),
                    (None, Some(n)) => {
                        Some(((i128::from(PAYOUT - n) * 10_000) / i128::from(PAYOUT)) as i64)
                    }
                    (None, None) => None,
                };
                json!({
                    "contract": contract,
                    "best_asks": sides.iter().map(|(s, (ask, n))| json!({"side": s, "best_ask": ask, "makers": n})).collect::<Vec<_>>(),
                    "implied_yes_bps": implied_yes_bps,
                })
            })
            .collect();
        Ok(json!({
            "network": network,
            "slot": slot,
            "time": now,
            "max_ttl_secs": MAKER_QUOTE_MAX_TTL_SECS,
            "maker_rebate_bps": 2,
            "quotes": quotes,
            "implied": implied,
        }))
    }
}

fn hex32(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
