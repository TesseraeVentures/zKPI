//! What the vault program's SVM tests share: the program with collateral and the vault
//! program loaded into one LiteSVM, a market set up with a house that quotes it, one helper
//! for each of the vault program's instructions, and the check every test runs after every
//! step. Nothing here touches a cluster: the SVM runs in this process, and every key is made
//! by the test and never leaves it.
//!
//! The perps program's own helpers are its tests' (`collateral-tests/tests/common`), used
//! here as they are.

#![allow(dead_code)]

#[path = "../../../collateral-tests/tests/common/mod.rs"]
pub mod perps;

pub use perps::{flat, Id, Sent, World, USDC};
use solana_address::Address;
use solana_instruction::{error::InstructionError, AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;
use solana_transaction_error::TransactionError;
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::processor::SYSTEM_PROGRAM_ID;
use whether_perps_collateral::state::{PositionAccount, Published};
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_collateral::PerpsError;
use whether_program_core::collateral as rules;
use whether_program_core::{Entry, Side, LOT_ONE, PRICE_ONE};
use whether_vaults::instruction::{Instruction as Vaults, Made};
use whether_vaults::processor::BPF_LOADER_UPGRADEABLE_ID;
use whether_vaults::state::{Config, Holding, Vault};
use whether_vaults::VaultError;
use whether_vaults_tests::program_bytes;

/// A settlement epoch of the tests: a week.
pub const WEEK: i64 = 604_800;
/// The first market of the tests, and two more for a basket.
pub const MARKET: Id = perps::MARKET;
pub const SECOND: Id = (8, 30);
pub const THIRD: Id = (9, 30);

pub fn ok(sent: Sent) -> litesvm::types::TransactionMetadata {
    sent.unwrap_or_else(|(error, logs)| panic!("{error:?}\n{}", logs.join("\n")))
}

/// The vault program refused, with this code.
pub fn refused(sent: Sent, code: VaultError) {
    let (error, logs) = sent.expect_err("the instruction should have been refused");
    assert_eq!(
        error,
        TransactionError::InstructionError(0, InstructionError::Custom(code as u32)),
        "{}",
        logs.join("\n")
    );
}

/// The perps program refused what the vault asked of it, with this code of its own.
pub fn refused_by_perps(sent: Sent, code: PerpsError) {
    let (error, logs) = sent.expect_err("the instruction should have been refused");
    assert_eq!(
        error,
        TransactionError::InstructionError(0, InstructionError::Custom(code as u32)),
        "{}",
        logs.join("\n")
    );
}

/// The terms of a market at an index: an initial margin of 8 a lot and a maintenance margin
/// of 4, no fee, and a mark that may follow the index wherever a test puts it.
pub fn terms(index: i64) -> Published {
    Published {
        mark_max_move: 1_000 * PRICE_ONE,
        ..perps::terms(index)
    }
}

/// A yield lock on the first market, as most tests make it.
pub fn yield_lock(house: &Address, cap: i64) -> Made {
    Made {
        number: 1,
        rule: 1,
        cap,
        period: WEEK,
        max_age_slots: 0,
        min_deposit: USDC,
        maker: house.to_bytes(),
        count: 1,
        markets: [MARKET, (0, 0), (0, 0)],
    }
}

pub struct Demo {
    pub w: World,
    /// The vault program.
    pub id: Address,
    /// The vault the helpers act on, and its markets.
    pub number: u16,
    pub markets: Vec<Id>,
    /// Every depositor a test has, for the sums the check takes over their holdings.
    pub owners: Vec<Address>,
    pub carol: Keypair,
    pub dave: Keypair,
    /// The house's last update.
    sequence: u64,
    /// Every test token there is, counted once the wallets are made.
    tokens: i64,
    /// Token accounts a test made beside the wallets.
    strays: Vec<Address>,
}

impl Demo {
    /// Both programs loaded and initialized, the house admitted with a pool of 100,000, and
    /// the first market listed at an index of 100 with a flat curve there: every fill is at
    /// the index exactly, so a test's numbers are exact.
    pub fn new() -> Self {
        let mut demo = Self::uninitialized();
        let authority = demo.w.authority.insecure_clone();
        ok(demo.initialize(&authority));
        demo
    }

    /// The same, with the vault program loaded and not yet initialized.
    pub fn uninitialized() -> Self {
        let mut w = World::new();
        let (authority, platform, house) = (
            w.authority.insecure_clone(),
            w.platform.insecure_clone(),
            w.house.insecure_clone(),
        );
        ok(w.initialize(&authority));
        ok(w.admit(&platform, &house.pubkey(), true));
        ok(w.fund_pool(&house, &house.pubkey(), 100_000 * USDC));

        let id = Keypair::new().pubkey();
        w.svm
            .add_program(id, &program_bytes())
            .expect("the vault program loads");
        // the upgrade authority, as `solana program deploy` leaves it in the ProgramData
        let (program_data, _) =
            Address::find_program_address(&[id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID);
        let mut account = w.svm.get_account(&program_data).expect("the ProgramData");
        account.data[12] = 1;
        account.data[13..45].copy_from_slice(authority.pubkey().as_ref());
        w.svm.set_account(program_data, account).unwrap();

        let (carol, dave) = (Keypair::new(), Keypair::new());
        for key in [&carol, &dave] {
            w.svm.airdrop(&key.pubkey(), 100_000_000_000).unwrap();
        }
        let owners = vec![
            w.trader.pubkey(),
            w.other.pubkey(),
            carol.pubkey(),
            dave.pubkey(),
        ];
        for owner in &owners {
            w.wallet(owner);
        }
        // the keeper's too, which a liquidation would pay: every token is there from the start
        let keeper = w.keeper.pubkey();
        w.wallet(&keeper);
        let mut demo = Demo {
            w,
            id,
            number: 1,
            markets: vec![MARKET],
            owners,
            carol,
            dave,
            sequence: 0,
            tokens: 0,
            strays: Vec::new(),
        };
        demo.list(MARKET, 100 * PRICE_ONE);
        demo.tokens = demo.all_tokens();
        demo
    }

    pub fn alice(&self) -> Keypair {
        self.w.trader.insecure_clone()
    }
    pub fn bob(&self) -> Keypair {
        self.w.other.insecure_clone()
    }
    pub fn house(&self) -> Address {
        self.w.house.pubkey()
    }

    // ─── the perps program's side ────────────────────────────────────────────

    /// Lists a market, publishes its terms at `index`, and has the house open it and quote a
    /// flat curve there.
    pub fn list(&mut self, id: Id, index: i64) {
        let platform = self.w.platform.insecure_clone();
        ok(self.w.list(&platform, id, USDC, None));
        ok(self.w.publish_terms(&platform, id, &terms(index), &[]));
        self.open(id, index);
    }

    /// The house opens a market that is listed, and quotes a flat curve at `index`.
    pub fn open(&mut self, id: Id, index: i64) {
        let house = self.w.house.insecure_clone();
        let settings = MakerSettings {
            convex_inventory: 100 * LOT_ONE,
            slot_cap: 50 * LOT_ONE,
            // no surge: with a spread, a fill is at the fair value and the half spread exactly
            surge: 0,
            max_inventory: 100 * LOT_ONE,
        };
        ok(self.w.open_market(&house, id, &settings));
        self.quote(id, flat(index));
    }

    /// The keeper tries to liquidate the vault's position in a market, as the perps program
    /// lets anyone try: what it left the vault would go to the vault's cash.
    pub fn liquidate(&mut self, id: Id) -> Sent {
        let (keeper, house) = (self.w.keeper.insecure_clone(), self.house());
        let keepers = self.w.wallet(&keeper.pubkey());
        let accounts = vec![
            AccountMeta::new_readonly(keeper.pubkey(), true),
            Self::ro(self.w.config()),
            Self::rw(self.w.terms(id)),
            Self::rw(self.w.maker(&house)),
            Self::rw(self.w.market(&house, id)),
            Self::rw(self.position(id)),
            Self::rw(self.cash()),
            Self::rw(keepers),
            Self::rw(self.w.pool(&house)),
            Self::rw(self.w.margin(&house)),
            Self::rw(self.w.insurance()),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.w.send(&keeper, accounts, vec![16u8])
    }

    /// The house publishes a curve for a market.
    pub fn quote(&mut self, id: Id, curve: Entry) {
        let house = self.w.house.insecure_clone();
        self.sequence += 1;
        ok(self.w.publish(&house, self.sequence, &[(id, curve)]));
    }

    /// The index of a market moves: the house quotes a flat curve there, and the platform
    /// publishes the market's terms there.
    pub fn set_index(&mut self, id: Id, index: i64) {
        self.publish(id, &terms(index));
    }

    /// The platform publishes a market's terms, the house quoting a flat curve at their
    /// reference first, so the mark is the reference too.
    pub fn publish(&mut self, id: Id, published: &Published) {
        let (platform, house) = (self.w.platform.insecure_clone(), self.house());
        self.quote(id, flat(published.reference_fair));
        ok(self.w.publish_terms(&platform, id, published, &[house]));
    }

    // ─── the vault program's addresses and accounts ──────────────────────────

    fn pda(&self, seeds: &[&[u8]]) -> Address {
        Address::find_program_address(seeds, &self.id).0
    }
    pub fn config(&self) -> Address {
        self.pda(&[b"config"])
    }
    pub fn vault(&self) -> Address {
        self.pda(&[b"vault", &self.number.to_le_bytes()])
    }
    pub fn authority(&self) -> Address {
        self.pda(&[b"authority", self.vault().as_ref()])
    }
    pub fn cash(&self) -> Address {
        self.pda(&[b"cash", self.vault().as_ref()])
    }
    pub fn waiting(&self) -> Address {
        self.pda(&[b"waiting", self.vault().as_ref()])
    }
    pub fn holding(&self, owner: &Address) -> Address {
        self.pda(&[b"holding", self.vault().as_ref(), owner.as_ref()])
    }
    pub fn position(&self, id: Id) -> Address {
        self.w.position(&self.authority(), &self.house(), id)
    }

    pub fn config_state(&self) -> Config {
        Config::load(&self.w.data(&self.config()))
    }
    pub fn state(&self) -> Vault {
        Vault::load(&self.w.data(&self.vault()))
    }
    pub fn holding_state(&self, owner: &Address) -> Option<Holding> {
        self.w
            .svm
            .get_account(&self.holding(owner))
            .filter(|account| account.owner == self.id)
            .map(|account| Holding::load(&account.data))
    }
    pub fn shares_of(&self, owner: &Address) -> i64 {
        self.holding_state(owner)
            .map_or(0, |holding| holding.shares)
    }
    /// The vault's position in a market, if a trade has made its account.
    pub fn held(&self, id: Id) -> Option<PositionAccount> {
        self.w
            .svm
            .get_account(&self.position(id))
            .filter(|account| account.owner == self.w.program_id)
            .map(|account| PositionAccount::load(&account.data))
    }
    pub fn lots(&self, id: Id) -> i64 {
        self.held(id).map_or(0, |position| position.lots)
    }
    pub fn margin(&self, id: Id) -> i64 {
        self.held(id).map_or(0, |position| position.margin)
    }
    pub fn wallet_balance(&mut self, owner: &Address) -> i64 {
        let wallet = self.w.wallet(owner);
        self.w.balance(&wallet)
    }

    // ─── sending ─────────────────────────────────────────────────────────────

    pub fn send(&mut self, signer: &Keypair, accounts: Vec<AccountMeta>, what: Vaults) -> Sent {
        let ix = Instruction {
            program_id: self.id,
            accounts,
            data: what.encode(),
        };
        let tx = Transaction::new_signed_with_payer(
            &[ix],
            Some(&signer.pubkey()),
            &[signer],
            self.w.svm.latest_blockhash(),
        );
        let sent = self
            .w
            .svm
            .send_transaction(tx)
            .map_err(|failed| (failed.err, failed.meta.logs));
        self.w.svm.expire_blockhash();
        sent
    }

    fn ro(address: Address) -> AccountMeta {
        AccountMeta::new_readonly(address, false)
    }
    fn rw(address: Address) -> AccountMeta {
        AccountMeta::new(address, false)
    }

    pub fn initialize(&mut self, by: &Keypair) -> Sent {
        let (platform, perps) = (self.w.platform.pubkey(), self.w.program_id);
        self.initialize_with(by, &platform, &perps)
    }

    pub fn initialize_with(&mut self, by: &Keypair, platform: &Address, perps: &Address) -> Sent {
        let (program_data, _) =
            Address::find_program_address(&[self.id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID);
        let accounts = vec![
            AccountMeta::new(by.pubkey(), true),
            Self::rw(self.config()),
            Self::ro(program_data),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(
            by,
            accounts,
            Vaults::Initialize {
                platform: platform.to_bytes(),
                perps: perps.to_bytes(),
            },
        )
    }

    /// Create, by `by`, of the vault `made` says, which the helpers then act on.
    pub fn create(&mut self, by: &Keypair, made: Made) -> Sent {
        let terms: Vec<Address> = made.markets[..made.count as usize]
            .iter()
            .map(|id| self.w.terms(*id))
            .collect();
        let maker = self.w.maker(&Address::new_from_array(made.maker));
        self.create_with(by, made, maker, &terms)
    }

    /// Create with the maker's account and the markets' terms exactly as given.
    pub fn create_with(
        &mut self,
        by: &Keypair,
        made: Made,
        maker: Address,
        terms: &[Address],
    ) -> Sent {
        self.number = made.number;
        self.markets = made.markets[..made.count as usize].to_vec();
        let mut accounts = vec![
            AccountMeta::new(by.pubkey(), true),
            Self::ro(self.config()),
            Self::rw(self.vault()),
            Self::rw(self.authority()),
            Self::rw(self.cash()),
            Self::rw(self.waiting()),
            Self::ro(self.w.mint),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
            Self::ro(self.w.config()),
            Self::ro(maker),
        ];
        accounts.extend(terms.iter().copied().map(Self::ro));
        self.send(by, accounts, Vaults::Create(made))
    }

    pub fn ask_deposit(&mut self, who: &Keypair, amount: i64) -> Sent {
        let source = self.w.wallet(&who.pubkey());
        let accounts = vec![
            AccountMeta::new(who.pubkey(), true),
            Self::rw(self.vault()),
            Self::rw(self.holding(&who.pubkey())),
            Self::rw(source),
            Self::rw(self.waiting()),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(who, accounts, Vaults::AskDeposit { amount })
    }

    pub fn cancel_deposit(&mut self, who: &Keypair) -> Sent {
        let owner = who.pubkey();
        self.cancel_deposit_of(who, &owner)
    }

    /// CancelDeposit of the holding of `owner`, signed by `who`.
    pub fn cancel_deposit_of(&mut self, who: &Keypair, owner: &Address) -> Sent {
        let destination = self.w.wallet(&who.pubkey());
        let accounts = vec![
            AccountMeta::new_readonly(who.pubkey(), true),
            Self::rw(self.vault()),
            Self::rw(self.holding(owner)),
            Self::ro(self.authority()),
            Self::rw(self.waiting()),
            Self::rw(destination),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(who, accounts, Vaults::CancelDeposit)
    }

    pub fn ask_withdraw(&mut self, who: &Keypair, shares: i64) -> Sent {
        let owner = who.pubkey();
        self.ask_withdraw_of(who, &owner, shares)
    }

    /// AskWithdraw on the holding of `owner`, signed by `who`.
    pub fn ask_withdraw_of(&mut self, who: &Keypair, owner: &Address, shares: i64) -> Sent {
        let accounts = vec![
            AccountMeta::new_readonly(who.pubkey(), true),
            Self::rw(self.vault()),
            Self::rw(self.holding(owner)),
        ];
        self.send(who, accounts, Vaults::AskWithdraw { shares })
    }

    /// Settle, sent by the keeper: the vault's cash, and each market's terms and position.
    pub fn settle(&mut self) -> Sent {
        let legs: Vec<Address> = self
            .markets
            .clone()
            .into_iter()
            .flat_map(|id| [self.w.terms(id), self.position(id)])
            .collect();
        self.settle_with(&legs)
    }

    /// Settle with the markets' accounts exactly as given.
    pub fn settle_with(&mut self, legs: &[Address]) -> Sent {
        let mut accounts = vec![Self::rw(self.vault()), Self::ro(self.cash())];
        accounts.extend(legs.iter().copied().map(Self::ro));
        let keeper = self.w.keeper.insecure_clone();
        self.send(&keeper, accounts, Vaults::Settle)
    }

    /// Pay of one holding, sent by the keeper, into its owner's own wallet.
    pub fn pay(&mut self, owner: &Address) -> Sent {
        let destination = self.w.wallet(owner);
        self.pay_to(owner, destination)
    }

    pub fn pay_to(&mut self, owner: &Address, destination: Address) -> Sent {
        let accounts = vec![
            Self::rw(self.vault()),
            Self::rw(self.holding(owner)),
            Self::ro(self.authority()),
            Self::rw(self.cash()),
            Self::rw(self.waiting()),
            Self::rw(destination),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        let keeper = self.w.keeper.insecure_clone();
        self.send(&keeper, accounts, Vaults::Pay)
    }

    /// Collect of a token account of the authority's into the vault's cash, sent by the keeper.
    pub fn collect(&mut self, source: Address) -> Sent {
        let accounts = vec![
            Self::ro(self.vault()),
            Self::ro(self.authority()),
            Self::rw(self.cash()),
            Self::rw(source),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        let keeper = self.w.keeper.insecure_clone();
        self.send(&keeper, accounts, Vaults::Collect)
    }

    /// A token account of `owner` holding `amount` that a test puts there, as a payment from
    /// outside the vault would: the tokens are counted from then on.
    pub fn stray(&mut self, owner: &Address, amount: i64) -> Address {
        let mint = self.w.mint;
        self.tokens += amount;
        self.strays.push(self.w.make_tokens(&mint, owner, amount));
        *self.strays.last().unwrap()
    }

    /// `amount` more in a token account, put there by a test as a payment from outside the
    /// vault would be: the tokens are counted from then on.
    pub fn paid_in(&mut self, account: &Address, amount: i64) {
        let held = self.w.balance(account);
        self.w.set_balance(account, held + amount);
        self.tokens += amount;
    }

    /// Rebalance of the market at `place`, sent by the keeper.
    pub fn rebalance(&mut self, place: u8, side: Side, lots: i64) -> Sent {
        let id = self.markets.get(place as usize).copied().unwrap_or(MARKET);
        let accounts = self.rebalance_accounts(id);
        let keeper = self.w.keeper.insecure_clone();
        self.send(&keeper, accounts, Vaults::Rebalance { place, side, lots })
    }

    /// The accounts of a rebalance in one market: the vault's own, then the perps program's
    /// as its Trade takes them, with the vault's authority as the trader.
    pub fn rebalance_accounts(&self, id: Id) -> Vec<AccountMeta> {
        let (house, authority) = (self.house(), self.authority());
        vec![
            Self::rw(self.vault()),
            Self::rw(authority),
            Self::rw(self.cash()),
            Self::ro(self.w.program_id),
            Self::ro(self.w.config()),
            Self::rw(self.w.terms(id)),
            Self::rw(self.w.maker(&house)),
            Self::rw(self.w.market(&house, id)),
            Self::rw(self.position(id)),
            Self::rw(self.w.pool(&house)),
            Self::rw(self.w.margin(&house)),
            Self::rw(self.w.insurance()),
            Self::rw(self.w.treasury()),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
            Self::ro(self.w.tag(&house, &authority)),
            Self::rw(self.w.limits(&house, id)),
        ]
    }

    // ─── what the vault holds, and the check ─────────────────────────────────

    /// What the vault's position in a market holds at the market's index: its margin and
    /// what it has made there, never less than nothing.
    pub fn equity(&self, id: Id) -> i64 {
        let Some(open) = self.held(id).and_then(|position| position.held()) else {
            return 0;
        };
        let terms = self.w.terms_state(id);
        rules::equity(
            &open,
            terms.published.reference_fair,
            terms.funding_index,
            &terms.terms(),
        )
        .unwrap()
        .max(0)
    }

    /// What the vault is worth to its shares: its cash and what its positions hold at their
    /// indices, less what the last settlement set aside.
    pub fn value(&self) -> i64 {
        let equity: i64 = self.markets.iter().map(|id| self.equity(*id)).sum();
        self.w.balance(&self.cash()) + equity - self.state().owed_out
    }

    /// Every test token there is: each depositor's wallet and the house's, the vault's two
    /// accounts, and the perps program's four.
    fn all_tokens(&mut self) -> i64 {
        let house = self.house();
        let mut wallets: Vec<Address> = self.owners.clone();
        wallets.extend([house, self.w.keeper.pubkey()]);
        let mut total = 0;
        for owner in wallets {
            let wallet = self.w.wallet(&owner);
            total += self.w.balance(&wallet);
        }
        for account in [
            self.w.pool(&house),
            self.w.margin(&house),
            self.w.insurance(),
            self.w.treasury(),
        ] {
            total += self.w.balance(&account);
        }
        for account in &self.strays {
            total += self.w.balance(account);
        }
        if self.w.svm.get_account(&self.cash()).is_some() {
            total += self.w.balance(&self.cash()) + self.w.balance(&self.waiting());
        }
        total
    }

    /// What every test asserts after every step: the tokens the vault holds, with its
    /// positions in the perps program, are what its shares and its waiting requests are
    /// owed, and the vault's totals are the sums of its holdings.
    ///
    /// - The waiting account holds exactly the deposits that wait, holding by holding.
    /// - The margin vault of the perps program holds exactly the margins of the vault's
    ///   positions, the vault being the house's only trader here.
    /// - The cash and the positions at their indices, less what is set aside for the shares
    ///   the last settlement burned, are what the shares are owed: `value`, which the test
    ///   works out by hand and says.
    /// - No token was made or lost anywhere.
    pub fn check(&mut self, value: i64) {
        let vault = self.state();
        let holdings: Vec<Holding> = self
            .owners
            .iter()
            .filter_map(|owner| self.holding_state(owner))
            .collect();
        let sum = |of: fn(&Holding) -> i64| holdings.iter().map(of).sum::<i64>();
        assert_eq!(self.w.balance(&self.waiting()), vault.waiting_in);
        assert_eq!(sum(|holding| holding.waiting), vault.waiting_in);
        assert_eq!(sum(|holding| holding.shares), vault.shares);
        assert_eq!(sum(|holding| holding.asked), vault.asked_out);
        assert!(holdings
            .iter()
            .all(|holding| holding.asked <= holding.shares));
        let waiting = holdings
            .iter()
            .filter(|holding| holding.has_request())
            .count();
        let due = holdings
            .iter()
            .filter(|holding| holding.due(vault.settlements))
            .count();
        assert_eq!(vault.requests as usize, waiting);
        assert_eq!(vault.unsettled as usize, due);
        assert!(vault.owed_out >= 0);
        if due == 0 {
            assert_eq!(vault.owed_out, 0);
        }
        for holding in &holdings {
            assert_eq!(holding.round == 0, !holding.has_request());
        }

        let margins: i64 = self.markets.iter().map(|id| self.margin(*id)).sum();
        assert_eq!(self.w.balance(&self.w.margin(&self.house())), margins);
        assert_eq!(self.value(), value, "what the shares are owed");
        assert_eq!(self.all_tokens(), self.tokens, "a token was made or lost");
    }
}
