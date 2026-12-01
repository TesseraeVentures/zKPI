//! What the SVM tests share: the program loaded into a LiteSVM, a mint and token accounts made
//! inside the test, one helper for each instruction, and readers and writers for the program's
//! accounts. Nothing here touches a cluster: the SVM runs in this process.

#![allow(dead_code)]

use litesvm::LiteSVM;
use solana_account::Account;
use solana_address::Address;
use solana_instruction::{error::InstructionError, AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use solana_transaction::Transaction;
use solana_transaction_error::TransactionError;
use std::collections::HashMap;
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::processor::{BPF_LOADER_UPGRADEABLE_ID, SYSTEM_PROGRAM_ID};
use whether_perps_collateral::state::MAKER_TIER;
use whether_perps_collateral::state::{
    Config, DepositorEntry, Maker, MakerMarket, PositionAccount, Published, Receipt, TermsAccount,
    VaultAccount, VaultBounds,
};
use whether_perps_collateral::token::{ACCOUNT_LEN, MINT_LEN, TOKEN_PROGRAM_ID};
use whether_perps_collateral::PerpsError;
use whether_perps_collateral_tests::program;
use whether_program_core::collateral::Position;
use whether_program_core::{Entry, Side, CURVE_ONE, LOT_ONE, PRICE_ONE, RATIO_ONE};

pub type Sent = Result<litesvm::types::TransactionMetadata, (TransactionError, Vec<String>)>;
/// A market and a tenor: the market's number and the tenor's days.
pub type Id = (u16, u16);

/// One unit of the test's money: a mint of six decimals, as USDC has.
pub const USDC: i64 = 1_000_000;
pub const MARKET: Id = (7, 30);

pub fn custom(code: PerpsError) -> TransactionError {
    TransactionError::InstructionError(0, InstructionError::Custom(code as u32))
}

pub fn failed(sent: Sent) -> TransactionError {
    sent.expect_err("the transaction should fail").0
}

/// A fair value with a half spread of 0.25 and a slope of 0.05 a lot.
pub fn entry(fair: i64) -> Entry {
    Entry {
        fair,
        half_spread: CURVE_ONE / 4,
        slope: CURVE_ONE / 20,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    }
}

/// A curve with no spread and no slope: every fill is at the fair value exactly.
pub fn flat(fair: i64) -> Entry {
    Entry {
        half_spread: 0,
        slope: 0,
        ..entry(fair)
    }
}

pub fn entry_bytes(e: &Entry) -> Vec<u8> {
    let mut out = Vec::with_capacity(48);
    out.extend(e.fair.to_le_bytes());
    out.extend(e.half_spread.to_le_bytes());
    out.extend(e.slope.to_le_bytes());
    out.extend(e.release_slot.to_le_bytes());
    out.extend(e.release_window_slots.to_le_bytes());
    out.extend(e.stale_after_slots.to_le_bytes());
    out
}

pub fn settings() -> MakerSettings {
    MakerSettings {
        convex_inventory: 10 * LOT_ONE,
        slot_cap: 8 * LOT_ONE,
        surge: 3 * RATIO_ONE,
        max_inventory: 20 * LOT_ONE,
    }
}

/// The issue day the tests' terms price from, in days since 1970 UTC.
pub const ISSUE: i64 = 20_000;

/// The terms of a market whose daily move is 2: an initial margin of four daily moves a lot, a
/// maintenance margin of two, a penalty of half of one, at a point value of one unit of money.
/// No taker fee: a test that charges one sets it. The issue day is [`ISSUE`]: a test that
/// rolls the market's window publishes a later one.
pub fn terms(reference_fair: i64) -> Published {
    Published {
        initial_per_lot: 8 * USDC,
        maintenance_per_lot: 4 * USDC,
        penalty_per_lot: USDC,
        min_close_share: 200,
        min_left: 100,
        mark_max_move: 6 * PRICE_ONE,
        roll_per_day: 0,
        skew_scale: 100 * LOT_ONE,
        skew_cap: 0,
        reference_fair,
        fee_per_lot: 0,
        issue_day: ISSUE,
    }
}

pub struct World {
    pub svm: LiteSVM,
    pub program_id: Address,
    pub mint: Address,
    pub authority: Keypair,
    pub platform: Keypair,
    pub house: Keypair,
    pub trader: Keypair,
    pub other: Keypair,
    pub keeper: Keypair,
    /// Each key's token account, made when first asked for.
    wallets: HashMap<Address, Address>,
}

impl World {
    /// The program loaded, a mint made, and nothing initialized.
    pub fn new() -> Self {
        Self::with_program(&program())
    }

    /// The same with another build of the program: the zk-TEE's tests load the one with its
    /// insecure test key.
    pub fn with_program(bytes: &[u8]) -> Self {
        let mut svm = LiteSVM::new();
        let program_id = Keypair::new().pubkey();
        svm.add_program(program_id, bytes)
            .expect("the program loads");
        let keys: Vec<Keypair> = (0..6).map(|_| Keypair::new()).collect();
        for key in &keys {
            svm.airdrop(&key.pubkey(), 100_000_000_000)
                .expect("an airdrop");
        }
        let Ok([authority, platform, house, trader, other, keeper]) =
            <[Keypair; 6]>::try_from(keys)
        else {
            panic!("six keys");
        };
        let mut w = World {
            svm,
            program_id,
            mint: Keypair::new().pubkey(),
            authority,
            platform,
            house,
            trader,
            other,
            keeper,
            wallets: HashMap::new(),
        };
        // the upgrade authority, as `solana program deploy` leaves it in the ProgramData
        let pd = w.program_data();
        let mut account = w.svm.get_account(&pd).expect("the ProgramData");
        account.data[12] = 1;
        account.data[13..45].copy_from_slice(w.authority.pubkey().as_ref());
        w.svm.set_account(pd, account).unwrap();
        w.make_mint(w.mint, TOKEN_PROGRAM_ID, MINT_LEN);
        w
    }

    /// Initialized, with one market listed and its terms published at a reference of 100, the
    /// house admitted with a pool of 10,000, its market opened and a first update in force.
    pub fn live() -> Self {
        let mut w = World::new();
        let (authority, platform, house) = (
            w.authority.insecure_clone(),
            w.platform.insecure_clone(),
            w.house.insecure_clone(),
        );
        w.initialize(&authority).expect("initialize");
        w.list(&platform, MARKET, USDC, None).expect("list");
        w.publish_terms(&platform, MARKET, &terms(100 * PRICE_ONE), &[])
            .expect("terms");
        w.admit(&platform, &house.pubkey(), true).expect("admit");
        w.fund_pool(&house, &house.pubkey(), 10_000 * USDC)
            .expect("fund the pool");
        w.open_market(&house, MARKET, &settings()).expect("open");
        w.publish(&house, 1, &[(MARKET, entry(100 * PRICE_ONE))])
            .expect("publish");
        w
    }

    // ─── addresses ───────────────────────────────────────────────────────────

    fn pda(&self, seeds: &[&[u8]]) -> (Address, u8) {
        Address::find_program_address(seeds, &self.program_id)
    }
    pub fn program_data(&self) -> Address {
        Address::find_program_address(&[self.program_id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0
    }
    pub fn config(&self) -> Address {
        self.pda(&[b"config"]).0
    }
    pub fn insurance(&self) -> Address {
        self.pda(&[b"insurance"]).0
    }
    pub fn treasury(&self) -> Address {
        self.pda(&[b"treasury"]).0
    }
    pub fn terms(&self, id: Id) -> Address {
        self.pda(&[b"terms", &id.0.to_le_bytes(), &id.1.to_le_bytes()])
            .0
    }
    pub fn maker(&self, key: &Address) -> Address {
        self.pda(&[b"maker", key.as_ref()]).0
    }
    pub fn pool(&self, key: &Address) -> Address {
        self.pda(&[b"pool", key.as_ref()]).0
    }
    pub fn margin(&self, key: &Address) -> Address {
        self.pda(&[b"margin", key.as_ref()]).0
    }
    pub fn market(&self, key: &Address, id: Id) -> Address {
        self.pda(&[
            b"market",
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ])
        .0
    }
    pub fn position(&self, trader: &Address, key: &Address, id: Id) -> Address {
        self.position_bump(trader, key, id).0
    }
    fn position_bump(&self, trader: &Address, key: &Address, id: Id) -> (Address, u8) {
        self.pda(&[
            b"position",
            trader.as_ref(),
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ])
    }

    pub fn vault(&self, key: &Address) -> Address {
        self.pda(&[b"vault", key.as_ref()]).0
    }
    pub fn waiting(&self, key: &Address) -> Address {
        self.pda(&[b"waiting", key.as_ref()]).0
    }
    pub fn receipt(&self, key: &Address, depositor: &Address, tier: u8) -> Address {
        self.pda(&[b"receipt", key.as_ref(), depositor.as_ref(), &[tier]])
            .0
    }
    pub fn depositor(&self, key: &Address, depositor: &Address) -> Address {
        self.pda(&[b"depositor", key.as_ref(), depositor.as_ref()])
            .0
    }
    pub fn vault_bounds(&self) -> Address {
        self.pda(&[b"vault_bounds"]).0
    }

    // ─── tokens ──────────────────────────────────────────────────────────────

    /// Writes a mint account of `len` bytes under `token_program`, initialized, six decimals.
    pub fn make_mint(&mut self, address: Address, token_program: Address, len: usize) {
        let mut data = vec![0u8; len];
        data[44] = 6;
        data[45] = 1;
        let lamports = self.svm.minimum_balance_for_rent_exemption(len);
        self.svm
            .set_account(
                address,
                Account {
                    lamports,
                    data,
                    owner: token_program,
                    executable: false,
                    rent_epoch: 0,
                },
            )
            .unwrap();
    }

    /// Writes a token account of `mint` holding `amount` for `owner`, at a new address.
    pub fn make_tokens(&mut self, mint: &Address, owner: &Address, amount: i64) -> Address {
        let address = Keypair::new().pubkey();
        let mut data = vec![0u8; ACCOUNT_LEN];
        data[..32].copy_from_slice(mint.as_ref());
        data[32..64].copy_from_slice(owner.as_ref());
        data[64..72].copy_from_slice(&(amount as u64).to_le_bytes());
        data[108] = 1;
        let lamports = self.svm.minimum_balance_for_rent_exemption(ACCOUNT_LEN);
        self.svm
            .set_account(
                address,
                Account {
                    lamports,
                    data,
                    owner: TOKEN_PROGRAM_ID,
                    executable: false,
                    rent_epoch: 0,
                },
            )
            .unwrap();
        address
    }

    /// The key's own token account, made with a million units of money when first asked for.
    pub fn wallet(&mut self, owner: &Address) -> Address {
        if let Some(address) = self.wallets.get(owner) {
            return *address;
        }
        let mint = self.mint;
        let address = self.make_tokens(&mint, owner, 1_000_000 * USDC);
        self.wallets.insert(*owner, address);
        address
    }

    /// What a token account holds.
    pub fn balance(&self, address: &Address) -> i64 {
        let data = self.svm.get_account(address).expect("a token account").data;
        u64::from_le_bytes(data[64..72].try_into().unwrap()) as i64
    }

    /// Sets what a token account holds, as a test fixture.
    pub fn set_balance(&mut self, address: &Address, amount: i64) {
        let mut account = self.svm.get_account(address).expect("a token account");
        account.data[64..72].copy_from_slice(&(amount as u64).to_le_bytes());
        self.svm.set_account(*address, account).unwrap();
    }

    // ─── sending ─────────────────────────────────────────────────────────────

    pub fn send(&mut self, signer: &Keypair, accounts: Vec<AccountMeta>, data: Vec<u8>) -> Sent {
        let ix = Instruction {
            program_id: self.program_id,
            accounts,
            data,
        };
        let message = Message::new(&[ix], Some(&signer.pubkey()));
        let tx = Transaction::new(&[signer], message, self.svm.latest_blockhash());
        let sent = self
            .svm
            .send_transaction(tx)
            .map_err(|e| (e.err, e.meta.logs));
        self.svm.expire_blockhash();
        sent
    }

    fn ro(address: Address) -> AccountMeta {
        AccountMeta::new_readonly(address, false)
    }
    fn rw(address: Address) -> AccountMeta {
        AccountMeta::new(address, false)
    }

    /// Every maker named, as PublishTerms and UpdateMark take them: its maker market and its
    /// maker, in the order of the maker markets' addresses.
    pub fn makers_of(&self, id: Id, keys: &[Address]) -> Vec<AccountMeta> {
        let mut pairs: Vec<(Address, Address)> = keys
            .iter()
            .map(|key| (self.market(key, id), self.maker(key)))
            .collect();
        pairs.sort_by_key(|pair| pair.0.to_bytes());
        pairs
            .into_iter()
            .flat_map(|(market, maker)| [Self::rw(market), Self::rw(maker)])
            .collect()
    }

    // ─── the platform ────────────────────────────────────────────────────────

    pub fn initialize(&mut self, authority: &Keypair) -> Sent {
        let (platform, mint) = (self.platform.pubkey(), self.mint);
        self.initialize_with(authority, &platform, &mint, &TOKEN_PROGRAM_ID)
    }

    pub fn initialize_with(
        &mut self,
        authority: &Keypair,
        platform: &Address,
        mint: &Address,
        token_program: &Address,
    ) -> Sent {
        let mut data = vec![0u8];
        data.extend(platform.to_bytes());
        data.extend((50_000 * USDC).to_le_bytes());
        data.extend(200i64.to_le_bytes());
        let accounts = vec![
            AccountMeta::new(authority.pubkey(), true),
            Self::rw(self.config()),
            Self::ro(self.program_data()),
            Self::ro(*mint),
            Self::rw(self.insurance()),
            Self::rw(self.treasury()),
            Self::ro(*token_program),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(authority, accounts, data)
    }

    pub fn list(
        &mut self,
        platform: &Keypair,
        id: Id,
        point_value: i64,
        floor: Option<i64>,
    ) -> Sent {
        self.list_with(
            platform,
            id,
            point_value,
            floor,
            (1_000 * LOT_ONE, 500 * LOT_ONE),
        )
    }

    pub fn list_with(
        &mut self,
        platform: &Keypair,
        id: Id,
        point_value: i64,
        floor: Option<i64>,
        bounds: (i64, i64),
    ) -> Sent {
        let data = Self::list_data(id, point_value, floor, bounds);
        self.list_as(platform, id, data)
    }

    /// A market inside a collar: the data of `list_with` and the nine bytes of its cap.
    pub fn list_capped(
        &mut self,
        platform: &Keypair,
        id: Id,
        floor: Option<i64>,
        cap: i64,
    ) -> Sent {
        let mut data = Self::list_data(id, USDC, floor, (1_000 * LOT_ONE, 500 * LOT_ONE));
        data.push(1);
        data.extend(cap.to_le_bytes());
        self.list_as(platform, id, data)
    }

    pub fn list_data(id: Id, point_value: i64, floor: Option<i64>, bounds: (i64, i64)) -> Vec<u8> {
        let mut data = vec![1u8];
        data.extend(id.0.to_le_bytes());
        data.extend(id.1.to_le_bytes());
        data.extend(point_value.to_le_bytes());
        data.push(u8::from(floor.is_some()));
        data.extend(floor.unwrap_or(0).to_le_bytes());
        data.extend(bounds.0.to_le_bytes());
        data.extend(bounds.1.to_le_bytes());
        data
    }

    /// ListMarket with whatever data it is given.
    pub fn list_as(&mut self, platform: &Keypair, id: Id, data: Vec<u8>) -> Sent {
        let accounts = vec![
            AccountMeta::new(platform.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(platform, accounts, data)
    }

    pub fn publish_terms(
        &mut self,
        platform: &Keypair,
        id: Id,
        published: &Published,
        makers: &[Address],
    ) -> Sent {
        let mut data = vec![2u8; 1 + Published::LEN];
        published.write(&mut data[1..]);
        let mut accounts = vec![
            AccountMeta::new_readonly(platform.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
        ];
        accounts.extend(self.makers_of(id, makers));
        self.send(platform, accounts, data)
    }

    pub fn admit(&mut self, by: &Keypair, key: &Address, admitted: bool) -> Sent {
        let mut data = vec![3u8];
        data.extend(key.to_bytes());
        data.push(u8::from(admitted));
        let accounts = vec![
            AccountMeta::new(by.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.maker(key)),
            Self::rw(self.pool(key)),
            Self::rw(self.margin(key)),
            Self::ro(self.mint),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(by, accounts, data)
    }

    pub fn set_admission_open(&mut self, platform: &Keypair, open: bool) -> Sent {
        let accounts = vec![
            AccountMeta::new_readonly(platform.pubkey(), true),
            Self::rw(self.config()),
        ];
        self.send(platform, accounts, vec![4u8, u8::from(open)])
    }

    pub fn set_ring(&mut self, platform: &Keypair, ring: Option<&Address>) -> Sent {
        let mut data = vec![5u8, u8::from(ring.is_some())];
        data.extend(ring.map_or([0u8; 32], |r| r.to_bytes()));
        let accounts = vec![
            AccountMeta::new_readonly(platform.pubkey(), true),
            Self::rw(self.config()),
        ];
        self.send(platform, accounts, data)
    }

    /// SetFund: the insurance fund's target, its share of revenue below the target, and its
    /// share from the target up, the shares in thousandths.
    pub fn set_fund(&mut self, by: &Keypair, target: i64, share: i64, share_above: i64) -> Sent {
        let mut data = vec![24u8];
        data.extend(target.to_le_bytes());
        data.extend(share.to_le_bytes());
        data.extend(share_above.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(by.pubkey(), true),
            Self::rw(self.config()),
        ];
        self.send(by, accounts, data)
    }

    pub fn fund_insurance(&mut self, payer: &Keypair, amount: i64) -> Sent {
        let source = self.wallet(&payer.pubkey());
        let mut data = vec![18u8];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(payer.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.insurance()),
            Self::rw(source),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(payer, accounts, data)
    }

    /// The platform takes `amount` out of `vault`, which the program holds to be the treasury,
    /// into the token account `to`.
    pub fn withdraw_treasury_from(
        &mut self,
        platform: &Keypair,
        vault: Address,
        to: Address,
        amount: i64,
    ) -> Sent {
        let mut data = vec![20u8];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(platform.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(vault),
            Self::rw(to),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(platform, accounts, data)
    }

    /// The platform takes `amount` of what the protocol has earned into its own token account.
    pub fn withdraw_treasury(&mut self, platform: &Keypair, amount: i64) -> Sent {
        let (vault, to) = (self.treasury(), self.wallet(&platform.pubkey()));
        self.withdraw_treasury_from(platform, vault, to, amount)
    }

    // ─── a maker ─────────────────────────────────────────────────────────────

    pub fn fund_pool(&mut self, payer: &Keypair, key: &Address, amount: i64) -> Sent {
        let source = self.wallet(&payer.pubkey());
        let mut data = vec![6u8];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(payer.pubkey(), true),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.pool(key)),
            Self::rw(source),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(payer, accounts, data)
    }

    pub fn withdraw_pool(&mut self, maker: &Keypair, key: &Address, amount: i64) -> Sent {
        let destination = self.wallet(&maker.pubkey());
        let mut data = vec![7u8];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(maker.pubkey(), true),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.pool(key)),
            Self::rw(destination),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(maker, accounts, data)
    }

    pub fn open_market(&mut self, maker: &Keypair, id: Id, s: &MakerSettings) -> Sent {
        let key = maker.pubkey();
        self.open_market_as(maker, &key, id, s)
    }

    pub fn open_market_as(
        &mut self,
        signer: &Keypair,
        key: &Address,
        id: Id,
        s: &MakerSettings,
    ) -> Sent {
        let mut data = vec![8u8];
        for value in [s.convex_inventory, s.slot_cap, s.surge, s.max_inventory] {
            data.extend(value.to_le_bytes());
        }
        let accounts = vec![
            AccountMeta::new(signer.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
            Self::rw(self.maker(key)),
            Self::rw(self.market(key, id)),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(signer, accounts, data)
    }

    pub fn publish(&mut self, maker: &Keypair, sequence: u64, entries: &[(Id, Entry)]) -> Sent {
        let key = maker.pubkey();
        let markets: Vec<(Address, Entry)> = entries
            .iter()
            .map(|(id, e)| (self.market(&key, *id), *e))
            .collect();
        self.publish_to(maker, &key, sequence, &markets)
    }

    /// An update for the maker `key`, signed by `signer`, naming market accounts directly.
    pub fn publish_to(
        &mut self,
        signer: &Keypair,
        key: &Address,
        sequence: u64,
        markets: &[(Address, Entry)],
    ) -> Sent {
        let mut data = vec![9u8];
        data.extend(sequence.to_le_bytes());
        data.push(markets.len() as u8);
        let mut accounts = vec![
            AccountMeta::new_readonly(signer.pubkey(), true),
            Self::rw(self.maker(key)),
        ];
        for (market, e) in markets {
            data.extend(entry_bytes(e));
            accounts.push(Self::rw(*market));
        }
        self.send(signer, accounts, data)
    }

    pub fn pause(&mut self, signer: &Keypair, key: &Address, id: Id, paused: bool) -> Sent {
        let accounts = vec![
            AccountMeta::new_readonly(signer.pubkey(), true),
            Self::ro(self.maker(key)),
            Self::rw(self.market(key, id)),
        ];
        self.send(signer, accounts, vec![10u8, u8::from(paused)])
    }

    // ─── a trader ────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn trade_with(
        &mut self,
        trader: &Keypair,
        key: &Address,
        id: Id,
        side: Side,
        lots: i64,
        limit: Option<i64>,
        expected: Option<u64>,
    ) -> Sent {
        let tokens = self.wallet(&trader.pubkey());
        let accounts = self.trade_accounts(&trader.pubkey(), key, id, tokens);
        self.send(
            trader,
            accounts,
            Self::trade_data(11, side, lots, limit, expected),
        )
    }

    pub fn trade_data(
        tag: u8,
        side: Side,
        lots: i64,
        limit: Option<i64>,
        expected: Option<u64>,
    ) -> Vec<u8> {
        let mut data = vec![tag, u8::from(side == Side::Sell)];
        data.extend(lots.to_le_bytes());
        data.push(u8::from(limit.is_some()));
        data.extend(limit.unwrap_or(0).to_le_bytes());
        data.push(u8::from(expected.is_some()));
        data.extend(expected.unwrap_or(0).to_le_bytes());
        data
    }

    pub fn trade_accounts(
        &self,
        trader: &Address,
        key: &Address,
        id: Id,
        tokens: Address,
    ) -> Vec<AccountMeta> {
        vec![
            AccountMeta::new(*trader, true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
            Self::rw(self.maker(key)),
            Self::rw(self.market(key, id)),
            Self::rw(self.position(trader, key, id)),
            Self::rw(tokens),
            Self::rw(self.pool(key)),
            Self::rw(self.margin(key)),
            Self::rw(self.insurance()),
            Self::rw(self.treasury()),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
            Self::ro(self.tag(key, trader)),
            Self::rw(self.limits(key, id)),
        ]
    }

    /// A maker's tag on a trader, and its limits in a market and tenor.
    pub fn tag(&self, key: &Address, trader: &Address) -> Address {
        self.pda(&[b"tag", key.as_ref(), trader.as_ref()]).0
    }
    pub fn limits(&self, key: &Address, id: Id) -> Address {
        self.pda(&[
            b"limits",
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ])
        .0
    }

    pub fn set_tagged(&mut self, maker: &Keypair, trader: &Address, tagged: bool) -> Sent {
        let key = maker.pubkey();
        let accounts = vec![
            AccountMeta::new(key, true),
            Self::ro(self.maker(&key)),
            Self::rw(self.tag(&key, trader)),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        let mut data = vec![38u8];
        data.extend(trader.as_ref());
        data.push(u8::from(tagged));
        self.send(maker, accounts, data)
    }

    pub fn set_limits(
        &mut self,
        maker: &Keypair,
        id: Id,
        max_position: i64,
        daily_loss_limit: i64,
    ) -> Sent {
        let key = maker.pubkey();
        let accounts = vec![
            AccountMeta::new(key, true),
            Self::ro(self.maker(&key)),
            Self::ro(self.market(&key, id)),
            Self::rw(self.limits(&key, id)),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        let mut data = vec![39u8];
        data.extend(max_position.to_le_bytes());
        data.extend(daily_loss_limit.to_le_bytes());
        self.send(maker, accounts, data)
    }

    /// The test's own trader against the house in the test's market.
    pub fn trade(&mut self, side: Side, lots: i64) -> Sent {
        let (trader, house) = (self.trader.insecure_clone(), self.house.pubkey());
        self.trade_with(&trader, &house, MARKET, side, lots, None, None)
    }

    pub fn add_margin(&mut self, trader: &Keypair, key: &Address, id: Id, amount: i64) -> Sent {
        let tokens = self.wallet(&trader.pubkey());
        let mut data = vec![12u8];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(trader.pubkey(), true),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.position(&trader.pubkey(), key, id)),
            Self::rw(tokens),
            Self::rw(self.margin(key)),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(trader, accounts, data)
    }

    pub fn remove_margin(&mut self, trader: &Keypair, key: &Address, id: Id, amount: i64) -> Sent {
        let owner = trader.pubkey();
        self.remove_margin_from(trader, &owner, key, id, amount)
    }

    /// Takes margin out of the position of `owner`, signed by `signer`.
    pub fn remove_margin_from(
        &mut self,
        signer: &Keypair,
        owner: &Address,
        key: &Address,
        id: Id,
        amount: i64,
    ) -> Sent {
        let tokens = self.wallet(&signer.pubkey());
        let mut data = vec![13u8];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(signer.pubkey(), true),
            Self::ro(self.config()),
            Self::ro(self.terms(id)),
            Self::ro(self.maker(key)),
            Self::rw(self.position(owner, key, id)),
            Self::rw(tokens),
            Self::rw(self.margin(key)),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(signer, accounts, data)
    }

    // ─── a keeper ────────────────────────────────────────────────────────────

    pub fn update_mark(&mut self, id: Id, makers: &[Address]) -> Sent {
        let mut accounts = vec![Self::rw(self.terms(id))];
        accounts.extend(self.makers_of(id, makers));
        let keeper = self.keeper.insecure_clone();
        self.send(&keeper, accounts, vec![14u8])
    }

    /// UpdateMark with the makers' accounts exactly as given.
    pub fn update_mark_with(&mut self, id: Id, makers: Vec<AccountMeta>) -> Sent {
        let mut accounts = vec![Self::rw(self.terms(id))];
        accounts.extend(makers);
        let keeper = self.keeper.insecure_clone();
        self.send(&keeper, accounts, vec![14u8])
    }

    pub fn liquidate(&mut self, keeper: &Keypair, trader: &Address, key: &Address, id: Id) -> Sent {
        let (trader_tokens, keeper_tokens) = (self.wallet(trader), self.wallet(&keeper.pubkey()));
        let accounts = vec![
            AccountMeta::new_readonly(keeper.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
            Self::rw(self.maker(key)),
            Self::rw(self.market(key, id)),
            Self::rw(self.position(trader, key, id)),
            Self::rw(trader_tokens),
            Self::rw(keeper_tokens),
            Self::rw(self.pool(key)),
            Self::rw(self.margin(key)),
            Self::rw(self.insurance()),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(keeper, accounts, vec![16u8])
    }

    pub fn reduce(&mut self, keeper: &Keypair, trader: &Address, key: &Address, id: Id) -> Sent {
        let trader_tokens = self.wallet(trader);
        let accounts = vec![
            AccountMeta::new_readonly(keeper.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
            Self::rw(self.maker(key)),
            Self::rw(self.market(key, id)),
            Self::rw(self.position(trader, key, id)),
            Self::rw(trader_tokens),
            Self::rw(self.pool(key)),
            Self::rw(self.margin(key)),
            Self::rw(self.insurance()),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(keeper, accounts, vec![17u8])
    }

    /// The ring's till: the token account the ring's address holds, which what crosses between
    /// the ring's notes and this program passes through. It starts with what a wallet starts
    /// with: a test that follows it sets what it holds.
    pub fn till(&mut self, ring: &Address) -> Address {
        self.wallet(ring)
    }

    /// The accounts every ring entry point takes.
    pub fn ring_accounts(&mut self, ring: &Address, key: &Address, id: Id) -> Vec<AccountMeta> {
        let till = self.till(ring);
        vec![
            AccountMeta::new_readonly(*ring, true),
            Self::ro(self.config()),
            Self::rw(self.terms(id)),
            Self::rw(self.maker(key)),
            Self::rw(self.market(key, id)),
            Self::rw(self.pool(key)),
            Self::rw(till),
            Self::rw(self.insurance()),
            Self::rw(self.treasury()),
            Self::ro(TOKEN_PROGRAM_ID),
        ]
    }

    /// A member of the ring opens a position at `limit`.
    pub fn trade_ring(
        &mut self,
        ring: &Keypair,
        key: &Address,
        id: Id,
        side: Side,
        lots: i64,
        limit: Option<i64>,
    ) -> Sent {
        let accounts = self.ring_accounts(&ring.pubkey(), key, id);
        self.send(
            ring,
            accounts,
            Self::trade_data(19, side, lots, limit, None),
        )
    }

    /// A member of the ring closes the whole of `held` at `limit`.
    pub fn close_ring(
        &mut self,
        ring: &Keypair,
        key: &Address,
        id: Id,
        held: &Position,
        limit: i64,
    ) -> Sent {
        let accounts = self.ring_accounts(&ring.pubkey(), key, id);
        self.send(ring, accounts, Self::close_ring_data(held, limit, None))
    }

    /// A keeper liquidates a member's position through the ring, the penalty's half going to
    /// `keeper_tokens`.
    pub fn liquidate_ring(
        &mut self,
        ring: &Keypair,
        key: &Address,
        id: Id,
        held: &Position,
        keeper_tokens: Address,
    ) -> Sent {
        let mut accounts = self.ring_accounts(&ring.pubkey(), key, id);
        accounts.push(Self::rw(keeper_tokens));
        let mut data = vec![22u8];
        for number in [held.lots, held.entry, held.margin, held.funding_entry] {
            data.extend(number.to_le_bytes());
        }
        self.send(ring, accounts, data)
    }

    /// A keeper closes a member's winning position against a short pool, through the ring.
    pub fn reduce_ring(&mut self, ring: &Keypair, key: &Address, id: Id, held: &Position) -> Sent {
        let accounts = self.ring_accounts(&ring.pubkey(), key, id);
        let mut data = vec![23u8];
        for number in [held.lots, held.entry, held.margin, held.funding_entry] {
            data.extend(number.to_le_bytes());
        }
        self.send(ring, accounts, data)
    }

    pub fn close_ring_data(held: &Position, limit: i64, expected: Option<u64>) -> Vec<u8> {
        let mut data = vec![21u8];
        for number in [
            held.lots,
            held.entry,
            held.margin,
            held.funding_entry,
            limit,
        ] {
            data.extend(number.to_le_bytes());
        }
        data.push(u8::from(expected.is_some()));
        data.extend(expected.unwrap_or(0).to_le_bytes());
        data
    }

    // ─── a maker's vault ─────────────────────────────────────────────────────

    /// SetVaultBounds, by the platform: the least wait in seconds, the most of a gain a tier may
    /// leave its depositor in thousandths, the longest lockup in seconds, and whether every
    /// vault keeps a list.
    pub fn set_vault_bounds(
        &mut self,
        by: &Keypair,
        min_wait: i64,
        max_share: i64,
        max_lockup: i64,
        list_required: bool,
    ) -> Sent {
        let mut data = vec![25u8];
        data.extend(min_wait.to_le_bytes());
        data.extend(max_share.to_le_bytes());
        data.extend(max_lockup.to_le_bytes());
        data.push(u8::from(list_required));
        let accounts = vec![
            AccountMeta::new(by.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.vault_bounds()),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(by, accounts, data)
    }

    pub fn open_vault(&mut self, maker: &Keypair) -> Sent {
        let key = maker.pubkey();
        let accounts = vec![
            AccountMeta::new(key, true),
            Self::ro(self.config()),
            Self::rw(self.maker(&key)),
            Self::rw(self.vault(&key)),
            Self::rw(self.waiting(&key)),
            Self::rw(self.receipt(&key, &key, MAKER_TIER)),
            Self::ro(self.vault_bounds()),
            Self::ro(self.mint),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(maker, accounts, vec![26u8])
    }

    /// SetTiers: each tier as its cap, the depositor's share in thousandths, and the lockup in
    /// seconds.
    pub fn set_tiers(
        &mut self,
        maker: &Keypair,
        open: bool,
        listed: bool,
        wait: i64,
        tiers: &[(i64, i64, i64)],
    ) -> Sent {
        let key = maker.pubkey();
        let mut data = vec![27u8, u8::from(open), u8::from(listed)];
        data.extend(wait.to_le_bytes());
        data.push(tiers.len() as u8);
        for (cap, share, lockup) in tiers {
            data.extend(cap.to_le_bytes());
            data.extend(share.to_le_bytes());
            data.extend(lockup.to_le_bytes());
        }
        let accounts = vec![
            AccountMeta::new_readonly(key, true),
            Self::ro(self.config()),
            Self::rw(self.maker(&key)),
            Self::rw(self.vault(&key)),
            Self::ro(self.vault_bounds()),
            Self::ro(self.pool(&key)),
            Self::rw(self.receipt(&key, &key, MAKER_TIER)),
        ];
        self.send(maker, accounts, data)
    }

    pub fn admit_depositor(
        &mut self,
        by: &Keypair,
        key: &Address,
        depositor: &Address,
        admitted: bool,
    ) -> Sent {
        let mut data = vec![28u8];
        data.extend(depositor.to_bytes());
        data.push(u8::from(admitted));
        let accounts = vec![
            AccountMeta::new(by.pubkey(), true),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.depositor(key, depositor)),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(by, accounts, data)
    }

    /// A depositor asks to buy shares of `key`'s vault in `tier`, from their own wallet.
    pub fn deposit(&mut self, depositor: &Keypair, key: &Address, tier: u8, amount: i64) -> Sent {
        let who = depositor.pubkey();
        let source = self.wallet(&who);
        let mut data = vec![29u8, tier];
        data.extend(amount.to_le_bytes());
        let accounts = vec![
            AccountMeta::new(who, true),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.vault(key)),
            Self::rw(self.receipt(key, &who, tier)),
            Self::ro(self.depositor(key, &who)),
            Self::rw(source),
            Self::rw(self.waiting(key)),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(depositor, accounts, data)
    }

    /// A depositor asks to sell `shares` of their receipt in `tier` back.
    pub fn withdraw(&mut self, depositor: &Keypair, key: &Address, tier: u8, shares: i64) -> Sent {
        let who = depositor.pubkey();
        let mut data = vec![30u8];
        data.extend(shares.to_le_bytes());
        let accounts = vec![
            AccountMeta::new_readonly(who, true),
            Self::ro(self.maker(key)),
            Self::ro(self.vault(key)),
            Self::rw(self.receipt(key, &who, tier)),
        ];
        self.send(depositor, accounts, data)
    }

    /// Anyone, here the keeper, claims what waits on `depositor`'s receipt in `tier`, into
    /// `tokens`.
    pub fn claim_to(
        &mut self,
        key: &Address,
        depositor: &Address,
        tier: u8,
        tokens: Address,
    ) -> Sent {
        let accounts = vec![
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.vault(key)),
            Self::rw(self.receipt(key, depositor, tier)),
            Self::ro(self.depositor(key, depositor)),
            Self::rw(self.pool(key)),
            Self::rw(self.waiting(key)),
            Self::rw(tokens),
            Self::rw(self.treasury()),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        let keeper = self.keeper.insecure_clone();
        self.send(&keeper, accounts, vec![31u8])
    }

    /// What waits on `depositor`'s receipt, claimed into their own wallet.
    pub fn claim(&mut self, key: &Address, depositor: &Address, tier: u8) -> Sent {
        let tokens = self.wallet(depositor);
        self.claim_to(key, depositor, tier, tokens)
    }

    /// CountMarkets: each market as its maker market and the positions open in it, which are
    /// given in the order of their addresses with the market's terms before them.
    pub fn count_markets(
        &mut self,
        maker: &Keypair,
        restart: bool,
        markets: &[(Id, Vec<Address>)],
    ) -> Sent {
        let key = maker.pubkey();
        let mut data = vec![32u8, u8::from(restart), markets.len() as u8];
        let mut accounts = vec![
            AccountMeta::new_readonly(key, true),
            Self::rw(self.maker(&key)),
        ];
        for (id, traders) in markets {
            data.push(traders.len() as u8);
            accounts.push(Self::ro(self.market(&key, *id)));
            if !traders.is_empty() {
                accounts.push(Self::ro(self.terms(*id)));
                let mut held: Vec<Address> = traders
                    .iter()
                    .map(|trader| self.position(trader, &key, *id))
                    .collect();
                held.sort_by_key(|address| address.to_bytes());
                accounts.extend(held.into_iter().map(Self::ro));
            }
        }
        self.send(maker, accounts, data)
    }

    pub fn vault_state(&self, key: &Address) -> VaultAccount {
        VaultAccount::load(&self.data(&self.vault(key)))
    }
    pub fn receipt_state(&self, key: &Address, depositor: &Address, tier: u8) -> Receipt {
        Receipt::load(&self.data(&self.receipt(key, depositor, tier)))
    }
    pub fn bounds_state(&self) -> VaultBounds {
        VaultBounds::load(&self.data(&self.vault_bounds()))
    }
    pub fn depositor_state(&self, key: &Address, depositor: &Address) -> DepositorEntry {
        DepositorEntry::load(&self.data(&self.depositor(key, depositor)))
    }
    pub fn maker_len(&self, key: &Address) -> usize {
        self.data(&self.maker(key)).len()
    }

    /// The cluster's time, in seconds since 1970.
    pub fn now(&self) -> i64 {
        self.svm.get_sysvar::<solana_clock::Clock>().unix_timestamp
    }

    /// Moves the cluster's clock on by `seconds`, and its slot by one.
    pub fn wait(&mut self, seconds: i64) {
        let mut clock = self.svm.get_sysvar::<solana_clock::Clock>();
        clock.unix_timestamp += seconds;
        clock.slot += 1;
        self.svm.set_sysvar(&clock);
    }

    pub fn set_vault(&mut self, key: &Address, change: impl FnOnce(&mut VaultAccount)) {
        self.rewrite(self.vault(key), |d| {
            let mut state = VaultAccount::load(d);
            change(&mut state);
            state.store(d);
        });
    }
    pub fn set_receipt(
        &mut self,
        key: &Address,
        depositor: &Address,
        tier: u8,
        change: impl FnOnce(&mut Receipt),
    ) {
        self.rewrite(self.receipt(key, depositor, tier), |d| {
            let mut state = Receipt::load(d);
            change(&mut state);
            state.store(d);
        });
    }

    // ─── reading and writing the program's accounts ──────────────────────────

    pub fn data(&self, address: &Address) -> Vec<u8> {
        self.svm
            .get_account(address)
            .unwrap_or_else(|| panic!("no account at {address}"))
            .data
    }
    pub fn config_state(&self) -> Config {
        Config::load(&self.data(&self.config()))
    }
    pub fn terms_state(&self, id: Id) -> TermsAccount {
        TermsAccount::load(&self.data(&self.terms(id)))
    }
    pub fn maker_state(&self, key: &Address) -> Maker {
        Maker::load(&self.data(&self.maker(key)))
    }
    pub fn market_state(&self, key: &Address, id: Id) -> MakerMarket {
        MakerMarket::load(&self.data(&self.market(key, id)))
    }
    pub fn position_state(&self, trader: &Address, key: &Address, id: Id) -> PositionAccount {
        PositionAccount::load(&self.data(&self.position(trader, key, id)))
    }

    fn rewrite(&mut self, address: Address, change: impl FnOnce(&mut Vec<u8>)) {
        let mut account = self
            .svm
            .get_account(&address)
            .unwrap_or_else(|| panic!("no account at {address}"));
        change(&mut account.data);
        self.svm.set_account(address, account).unwrap();
    }

    /// Each of these writes an account's state straight into it, as a test fixture.
    pub fn set_terms(&mut self, id: Id, change: impl FnOnce(&mut TermsAccount)) {
        self.rewrite(self.terms(id), |d| {
            let mut state = TermsAccount::load(d);
            change(&mut state);
            state.store(d);
        });
    }
    pub fn set_maker(&mut self, key: &Address, change: impl FnOnce(&mut Maker)) {
        self.rewrite(self.maker(key), |d| {
            let mut state = Maker::load(d);
            change(&mut state);
            state.store(d);
        });
    }
    pub fn set_market(&mut self, key: &Address, id: Id, change: impl FnOnce(&mut MakerMarket)) {
        self.rewrite(self.market(key, id), |d| {
            let mut state = MakerMarket::load(d);
            change(&mut state);
            state.store(d);
        });
    }

    /// Writes a trader's position against a maker, making its account if it is not there yet.
    pub fn set_position(
        &mut self,
        trader: &Address,
        key: &Address,
        id: Id,
        held: Option<&whether_program_core::collateral::Position>,
    ) {
        let (address, bump) = self.position_bump(trader, key, id);
        let mut state = PositionAccount {
            bump,
            market: id.0,
            days: id.1,
            trader: trader.to_bytes(),
            maker: key.to_bytes(),
            lots: 0,
            entry: 0,
            margin: 0,
            funding_entry: 0,
            last_sequence: 0,
        };
        state.set(held);
        let mut data = vec![0u8; PositionAccount::LEN];
        state.store(&mut data);
        let lamports = self
            .svm
            .minimum_balance_for_rent_exemption(PositionAccount::LEN);
        self.svm
            .set_account(
                address,
                Account {
                    lamports,
                    data,
                    owner: self.program_id,
                    executable: false,
                    rent_epoch: 0,
                },
            )
            .unwrap();
    }

    pub fn slot(&self) -> u64 {
        self.svm.get_sysvar::<solana_clock::Clock>().slot
    }
}
