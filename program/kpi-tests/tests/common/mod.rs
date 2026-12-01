//! What the SVM tests share: the program loaded into a LiteSVM, a mint and token accounts made
//! inside the test, one helper for each instruction, and readers for the program's accounts.
//! Nothing here touches a cluster: the SVM runs in this process, and every key is made by the
//! test and never leaves it.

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
use whether_kpi::instruction::{encode, Attestors, Instruction as Kpi, Quote};
use whether_kpi::processor::{BPF_LOADER_UPGRADEABLE_ID, ED25519_PROGRAM_ID, SYSTEM_PROGRAM_ID};
use whether_kpi::state::{
    Config, ContractAccount, ContractSeeds, IndexAccount, Maker, Ring, StakeAccount, Used,
    CONFIG_SEED, ESCROW_SEED, INDEX_SEED, MAKER_SEED, POOL_SEED, RING_SEED, STAKE_SEED,
    TREASURY_SEED, USED_SEED,
};
use whether_kpi::KpiError;
use whether_kpi_tests::program_bytes;
use whether_perps_collateral::token::{ACCOUNT_LEN, MINT_LEN, TOKEN_PROGRAM_ID};
use whether_program_core::kpi::{Kind, Vote, PAYOUT};

pub type Sent = Result<litesvm::types::TransactionMetadata, (TransactionError, Vec<String>)>;

/// One unit of the test's money: a mint of six decimals, as test USDC has.
pub const USDC: i64 = PAYOUT;
/// The instructions sysvar ("Sysvar1nstructions1111111111111111111111111").
pub const INSTRUCTIONS_ID: Address = Address::new_from_array([
    0x06, 0xa7, 0xd5, 0x17, 0x18, 0x7b, 0xd1, 0x66, 0x35, 0xda, 0xd4, 0x04, 0x55, 0xfd, 0xc2, 0xc0,
    0xc1, 0x24, 0xc6, 0x8f, 0x21, 0x56, 0x75, 0xa5, 0xdb, 0xba, 0xcb, 0x5f, 0x08, 0x00, 0x00, 0x00,
]);
/// The index the tests list, its collar and the weight of its step.
pub const INDEX: u16 = 3;
pub const FLOOR: i64 = 100 * USDC;
pub const CAP: i64 = 900 * USDC;
pub const STEPS: u16 = 7;
/// The challenge window of the tests, in slots.
pub const WINDOW: u64 = 50;
/// The fee on an entry: 15 hundredths of a percent.
pub const FEE_BPS: u16 = 15;

pub fn custom(code: KpiError) -> TransactionError {
    TransactionError::InstructionError(0, InstructionError::Custom(code as u32))
}

/// The same refusal by the second instruction of a transaction: an entry, after the check of
/// its quote's signature.
pub fn second(code: KpiError) -> TransactionError {
    TransactionError::InstructionError(1, InstructionError::Custom(code as u32))
}

pub fn failed(sent: Sent) -> TransactionError {
    sent.expect_err("the instruction should have been refused")
        .0
}

pub fn ok(sent: Sent) -> litesvm::types::TransactionMetadata {
    sent.unwrap_or_else(|(error, logs)| panic!("{error:?}\n{}", logs.join("\n")))
}

pub fn vote(epoch: u64, value: i64) -> Vote {
    Vote {
        epoch,
        value,
        inputs: [epoch as u8; 32],
    }
}

/// A contract as the tests name one: its first epoch, how many epochs, its levels, its kind
/// (0 by levels, 1 a slope) and its number among the contracts of its index and last epoch.
#[derive(Debug, Clone, Copy)]
pub struct Named {
    pub first_epoch: u64,
    pub epochs: u8,
    pub levels: [i64; 2],
    pub level_count: u8,
    pub kind: u8,
    pub number: u8,
}

impl Named {
    pub fn last_epoch(&self) -> u64 {
        self.first_epoch + self.epochs as u64 - 1
    }

    /// Whether it is a contract by levels with number 0: what every contract was before
    /// there were kinds and numbers.
    pub fn plain(&self) -> bool {
        self.kind == 0 && self.number == 0
    }
}

pub struct World {
    pub svm: LiteSVM,
    pub program_id: Address,
    pub mint: Address,
    pub authority: Keypair,
    pub platform: Keypair,
    pub attestors: [Keypair; 3],
    pub house: Keypair,
    /// The key the house's quotes are signed with.
    pub quoter: Keypair,
    pub taker: Keypair,
    pub other: Keypair,
    /// Each key's token account, made when first asked for.
    wallets: HashMap<Address, Address>,
}

impl World {
    /// The program loaded, a mint made, and nothing initialized.
    pub fn new() -> Self {
        let mut svm = LiteSVM::new();
        // the SVM's clock starts at a slot of mainnet's size: the tests count from the first
        svm.warp_to_slot(1);
        let program_id = Keypair::new().pubkey();
        svm.add_program(program_id, &program_bytes())
            .expect("the program loads");
        let keys: Vec<Keypair> = (0..9).map(|_| Keypair::new()).collect();
        for key in &keys {
            svm.airdrop(&key.pubkey(), 100_000_000_000)
                .expect("an airdrop");
        }
        let Ok([authority, platform, a, b, c, house, quoter, taker, other]) =
            <[Keypair; 9]>::try_from(keys)
        else {
            panic!("nine keys");
        };
        let mut w = World {
            svm,
            program_id,
            mint: Keypair::new().pubkey(),
            authority,
            platform,
            attestors: [a, b, c],
            house,
            quoter,
            taker,
            other,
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

    /// Initialized with one attestor, the index listed with no observation yet, and the house
    /// admitted with a pool of 10,000 and its quoting key named.
    pub fn live() -> Self {
        let mut w = World::new();
        let (authority, platform, house) = (
            w.authority.insecure_clone(),
            w.platform.insecure_clone(),
            w.house.insecure_clone(),
        );
        ok(w.initialize(&authority, 1, 1));
        ok(w.list_index(&platform, INDEX, None, 0));
        ok(w.admit(&platform, &house.pubkey(), true));
        ok(w.fund_pool(&house, &house.pubkey(), 10_000 * USDC));
        let quoter = w.quoter.pubkey();
        ok(w.set_quoter(&house, &quoter));
        w
    }

    // ─── addresses ───────────────────────────────────────────────────────────

    fn pda(&self, seeds: &[&[u8]]) -> Address {
        Address::find_program_address(seeds, &self.program_id).0
    }
    pub fn program_data(&self) -> Address {
        Address::find_program_address(&[self.program_id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0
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
    /// A contract's address. By levels with number 0 it is made from the four seeds it always
    /// was, written out here so that a change to them fails the tests. Any other has its
    /// kind and its number after them.
    pub fn contract(&self, named: &Named) -> Address {
        let (index, last) = (INDEX.to_le_bytes(), named.last_epoch().to_le_bytes());
        let four: [&[u8]; 4] = [b"contract", &index, &last, &[named.level_count]];
        if named.plain() {
            return self.pda(&four);
        }
        let kind = Kind::of(named.kind).expect("a kind there is");
        let held = ContractSeeds::of(
            INDEX,
            named.last_epoch(),
            named.level_count,
            kind,
            named.number,
        );
        let (seeds, count) = held.seeds();
        assert_eq!((&seeds[..4], count), (&four[..], 6));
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
    pub fn stake(&self, contract: &Address, taker: &Address, key: &Address, side: u8) -> Address {
        self.pda(&[
            STAKE_SEED,
            contract.as_ref(),
            taker.as_ref(),
            key.as_ref(),
            &[side],
        ])
    }
    pub fn used(&self, key: &Address, quote_id: u64) -> Address {
        self.pda(&[USED_SEED, key.as_ref(), &quote_id.to_le_bytes()])
    }

    // ─── tokens ──────────────────────────────────────────────────────────────

    /// Writes a mint account of `len` bytes under `token_program`, initialized, six decimals.
    pub fn make_mint(&mut self, address: Address, token_program: Address, len: usize) {
        let mut data = vec![0u8; len];
        data[44] = 6;
        data[45] = 1;
        let lamports = self.svm.minimum_balance_for_rent_exemption(len);
        let account = Account {
            lamports,
            data,
            owner: token_program,
            executable: false,
            rent_epoch: 0,
        };
        self.svm.set_account(address, account).unwrap();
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
        let account = Account {
            lamports,
            data,
            owner: TOKEN_PROGRAM_ID,
            executable: false,
            rent_epoch: 0,
        };
        self.svm.set_account(address, account).unwrap();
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

    pub fn lamports(&self, address: &Address) -> u64 {
        self.svm.get_account(address).map_or(0, |a| a.lamports)
    }

    /// Whether an account is there with data in it.
    pub fn exists(&self, address: &Address) -> bool {
        self.svm
            .get_account(address)
            .is_some_and(|account| !account.data.is_empty())
    }

    // ─── sending ─────────────────────────────────────────────────────────────

    pub fn ix(&self, accounts: Vec<AccountMeta>, instruction: &Kpi) -> Instruction {
        Instruction {
            program_id: self.program_id,
            accounts,
            data: encode::data(instruction),
        }
    }

    /// One transaction of these instructions, paid for by the first signer.
    pub fn send_all(&mut self, signers: &[&Keypair], instructions: &[Instruction]) -> Sent {
        let message = Message::new(instructions, Some(&signers[0].pubkey()));
        let tx = Transaction::new(signers, message, self.svm.latest_blockhash());
        let sent = self
            .svm
            .send_transaction(tx)
            .map_err(|e| (e.err, e.meta.logs));
        self.svm.expire_blockhash();
        sent
    }

    pub fn send(&mut self, signer: &Keypair, accounts: Vec<AccountMeta>, what: &Kpi) -> Sent {
        let ix = self.ix(accounts, what);
        self.send_all(&[signer], &[ix])
    }

    /// The same with data of the test's own.
    pub fn send_raw(
        &mut self,
        signer: &Keypair,
        accounts: Vec<AccountMeta>,
        data: Vec<u8>,
    ) -> Sent {
        let ix = Instruction {
            program_id: self.program_id,
            accounts,
            data,
        };
        self.send_all(&[signer], &[ix])
    }

    pub fn ro(address: Address) -> AccountMeta {
        AccountMeta::new_readonly(address, false)
    }
    pub fn rw(address: Address) -> AccountMeta {
        AccountMeta::new(address, false)
    }
    pub fn payer(key: &Keypair) -> AccountMeta {
        AccountMeta::new(key.pubkey(), true)
    }
    pub fn signs(key: &Keypair) -> AccountMeta {
        AccountMeta::new_readonly(key.pubkey(), true)
    }

    pub fn slot(&self) -> u64 {
        self.svm.get_sysvar::<solana_clock::Clock>().slot
    }

    /// Move the clock on by `slots`.
    pub fn wait(&mut self, slots: u64) {
        let now = self.slot();
        self.svm.warp_to_slot(now + slots);
    }

    // ─── the platform ────────────────────────────────────────────────────────

    /// The first `count` of the world's attestors, `needed` of whom must agree.
    pub fn attestors(&self, count: u8, needed: u8) -> Attestors {
        let mut keys = [[0u8; 32]; 3];
        for (at, key) in self.attestors.iter().take(count as usize).enumerate() {
            keys[at] = key.pubkey().to_bytes();
        }
        Attestors {
            count,
            needed,
            keys,
        }
    }

    pub fn initialize(&mut self, authority: &Keypair, count: u8, needed: u8) -> Sent {
        let attestors = self.attestors(count, needed);
        let platform = self.platform.pubkey().to_bytes();
        self.initialize_with(authority, platform, attestors, FEE_BPS)
    }

    pub fn initialize_with(
        &mut self,
        authority: &Keypair,
        platform: [u8; 32],
        attestors: Attestors,
        fee_bps: u16,
    ) -> Sent {
        let accounts = vec![
            Self::payer(authority),
            Self::rw(self.config()),
            Self::ro(self.program_data()),
            Self::ro(self.mint),
            Self::rw(self.treasury()),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        let what = Kpi::Initialize {
            platform,
            attestors,
            window: WINDOW,
            fee_bps,
        };
        self.send(authority, accounts, &what)
    }

    pub fn set_attestors(&mut self, by: &Keypair, attestors: Attestors) -> Sent {
        let accounts = vec![Self::signs(by), Self::rw(self.config())];
        self.send(by, accounts, &Kpi::SetAttestors { attestors })
    }

    pub fn set_paused(&mut self, by: &Keypair, paused: bool) -> Sent {
        let accounts = vec![Self::signs(by), Self::rw(self.config())];
        self.send(by, accounts, &Kpi::SetPaused { paused })
    }

    pub fn list_index(&mut self, by: &Keypair, id: u16, average: Option<i64>, epoch: u64) -> Sent {
        self.list_index_with(by, id, (FLOOR, CAP, STEPS), average, epoch)
    }

    pub fn list_index_with(
        &mut self,
        by: &Keypair,
        id: u16,
        (floor, cap, steps): (i64, i64, u16),
        average: Option<i64>,
        epoch: u64,
    ) -> Sent {
        let accounts = vec![
            Self::payer(by),
            Self::ro(self.config()),
            Self::rw(self.index(id)),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        let what = Kpi::ListIndex {
            id,
            card: [8; 32],
            floor,
            cap,
            steps,
            average,
            epoch,
        };
        self.send(by, accounts, &what)
    }

    /// What a listing of `named` takes, with the contract at `contract`.
    pub fn listing_accounts(&self, by: &Keypair, contract: Address) -> Vec<AccountMeta> {
        vec![
            Self::payer(by),
            Self::ro(self.config()),
            Self::ro(self.index(INDEX)),
            Self::rw(contract),
            Self::rw(self.escrow(&contract)),
            Self::ro(self.mint),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ]
    }

    /// The listing with a kind and a number: two bytes more than the listing there always
    /// was.
    pub fn listing_as(named: &Named, close: u64, timeout: u64) -> Kpi {
        Kpi::ListContractAs {
            first_epoch: named.first_epoch,
            epochs: named.epochs,
            level_count: named.level_count,
            levels: named.levels,
            close_slot: close,
            timeout_slot: timeout,
            kind: named.kind,
            number: named.number,
        }
    }

    /// Lists a contract: by levels with number 0 with the listing there always was, and any
    /// other with the one that names its kind and its number.
    pub fn list_contract(&mut self, by: &Keypair, named: &Named, close: u64, timeout: u64) -> Sent {
        let accounts = self.listing_accounts(by, self.contract(named));
        let what = if named.plain() {
            Kpi::ListContract {
                first_epoch: named.first_epoch,
                epochs: named.epochs,
                level_count: named.level_count,
                levels: named.levels,
                close_slot: close,
                timeout_slot: timeout,
            }
        } else {
            Self::listing_as(named, close, timeout)
        };
        self.send(by, accounts, &what)
    }

    pub fn admit(&mut self, by: &Keypair, key: &Address, admitted: bool) -> Sent {
        let accounts = vec![
            Self::payer(by),
            Self::ro(self.config()),
            Self::rw(self.maker(key)),
            Self::rw(self.pool(key)),
            Self::ro(self.mint),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        let what = Kpi::AdmitMaker {
            maker: key.to_bytes(),
            admitted,
        };
        self.send(by, accounts, &what)
    }

    pub fn withdraw_treasury(&mut self, by: &Keypair, amount: i64) -> Sent {
        let destination = self.wallet(&by.pubkey());
        let accounts = vec![
            Self::signs(by),
            Self::ro(self.config()),
            Self::rw(self.treasury()),
            Self::rw(destination),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(by, accounts, &Kpi::WithdrawTreasury { amount })
    }

    // ─── the attestors, and anyone ───────────────────────────────────────────

    pub fn post(&mut self, attestor: &Keypair, vote: Vote) -> Sent {
        let accounts = vec![
            Self::signs(attestor),
            Self::ro(self.config()),
            Self::rw(self.index(INDEX)),
        ];
        self.send(attestor, accounts, &Kpi::PostObservation { vote })
    }

    /// `by` replace the agreed observation. The other keeps the fee.
    pub fn replace(&mut self, by: &[&Keypair], vote: Vote) -> Sent {
        let other = self.other.insecure_clone();
        let mut accounts = vec![Self::ro(self.config()), Self::rw(self.index(INDEX))];
        accounts.extend(by.iter().map(|key| Self::signs(key)));
        let ix = self.ix(accounts, &Kpi::ReplaceObservation { vote });
        // each key signs once, however often it is named
        let mut signers = vec![&other];
        for key in by {
            if signers.iter().all(|held| held.pubkey() != key.pubkey()) {
                signers.push(key);
            }
        }
        self.send_all(&signers, &[ix])
    }

    pub fn finalize(&mut self) -> Sent {
        let other = self.other.insecure_clone();
        let accounts = vec![Self::ro(self.config()), Self::rw(self.index(INDEX))];
        self.send(&other, accounts, &Kpi::FinalizeObservation)
    }

    /// One attestor posts an epoch's observation, and it is made final once its window has
    /// passed.
    pub fn observe(&mut self, epoch: u64, value: i64) {
        let attestor = self.attestors[0].insecure_clone();
        ok(self.post(&attestor, vote(epoch, value)));
        self.wait(WINDOW);
        ok(self.finalize());
    }

    pub fn settle(&mut self, named: &Named) -> Sent {
        let other = self.other.insecure_clone();
        let accounts = vec![Self::ro(self.index(INDEX)), Self::rw(self.contract(named))];
        self.send(&other, accounts, &Kpi::Settle)
    }

    // ─── a maker ─────────────────────────────────────────────────────────────

    pub fn set_quoter(&mut self, maker: &Keypair, quoter: &Address) -> Sent {
        let accounts = vec![Self::signs(maker), Self::rw(self.maker(&maker.pubkey()))];
        let what = Kpi::SetQuoter {
            quoter: quoter.to_bytes(),
        };
        self.send(maker, accounts, &what)
    }

    pub fn fund_pool(&mut self, payer: &Keypair, key: &Address, amount: i64) -> Sent {
        let source = self.wallet(&payer.pubkey());
        let accounts = vec![
            Self::signs(payer),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.pool(key)),
            Self::rw(source),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(payer, accounts, &Kpi::FundPool { amount })
    }

    pub fn withdraw_pool(&mut self, by: &Keypair, key: &Address, amount: i64) -> Sent {
        let destination = self.wallet(&by.pubkey());
        let accounts = vec![
            Self::signs(by),
            Self::ro(self.config()),
            Self::ro(self.maker(key)),
            Self::rw(self.pool(key)),
            Self::rw(destination),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(by, accounts, &Kpi::WithdrawPool { amount })
    }

    // ─── a taker ─────────────────────────────────────────────────────────────

    /// The bytes of a quote by the house for `taker` on `contract`.
    pub fn quote_bytes(&self, quote: &Quote, taker: &Address, contract: &Address) -> Vec<u8> {
        quote
            .bytes(
                &self.program_id.to_bytes(),
                &self.house.pubkey().to_bytes(),
                &taker.to_bytes(),
                &contract.to_bytes(),
            )
            .to_vec()
    }

    /// The Ed25519 program's check of `signer`'s signature over `message`, as a wallet makes
    /// it: the key, the signature and the message inside the instruction itself.
    pub fn signed(signer: &Keypair, message: &[u8]) -> Instruction {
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

    /// Enter, by `taker` against the house on `side` of the quote, paying their own rent.
    pub fn enter_ix(
        &mut self,
        taker: &Address,
        contract: &Address,
        units: i64,
        quote: &Quote,
    ) -> Instruction {
        self.enter_paid_by(taker, taker, contract, units, quote)
    }

    /// Enter, with `payer` paying the rent of the taker's accounts, as a relayer does.
    pub fn enter_paid_by(
        &mut self,
        taker: &Address,
        payer: &Address,
        contract: &Address,
        units: i64,
        quote: &Quote,
    ) -> Instruction {
        let house = self.house.pubkey();
        let tokens = self.wallet(taker);
        let accounts = vec![
            AccountMeta::new_readonly(*taker, true),
            AccountMeta::new(*payer, true),
            Self::ro(self.config()),
            Self::rw(*contract),
            Self::rw(self.escrow(contract)),
            Self::ro(self.maker(&house)),
            Self::rw(self.pool(&house)),
            Self::rw(self.stake(contract, taker, &house, quote.side)),
            Self::rw(self.used(&house, quote.id)),
            Self::rw(tokens),
            Self::rw(self.treasury()),
            Self::ro(INSTRUCTIONS_ID),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.ix(
            accounts,
            &Kpi::Enter {
                units,
                quote: *quote,
            },
        )
    }

    /// The taker takes `units` of a quote the house's quoting key signs for it.
    pub fn enter(&mut self, taker: &Keypair, named: &Named, units: i64, quote: &Quote) -> Sent {
        let contract = self.contract(named);
        let message = self.quote_bytes(quote, &taker.pubkey(), &contract);
        let check = Self::signed(&self.quoter, &message);
        let entry = self.enter_ix(&taker.pubkey(), &contract, units, quote);
        self.send_all(&[taker], &[check, entry])
    }

    fn pay_accounts(&mut self, named: &Named, taker: &Address, side: u8) -> Vec<AccountMeta> {
        let (contract, house) = (self.contract(named), self.house.pubkey());
        let tokens = self.wallet(taker);
        let stake = self.stake(&contract, taker, &house, side);
        // whoever paid the stake's rent is given it back
        let payer = self
            .svm
            .get_account(&stake)
            .filter(|account| account.data.len() == StakeAccount::LEN)
            .map_or(*taker, |account| {
                Address::new_from_array(StakeAccount::load(&account.data).payer)
            });
        vec![
            Self::ro(self.config()),
            Self::rw(contract),
            Self::rw(self.escrow(&contract)),
            Self::rw(stake),
            Self::rw(payer),
            Self::rw(tokens),
            Self::ro(self.maker(&house)),
            Self::rw(self.pool(&house)),
            Self::ro(TOKEN_PROGRAM_ID),
        ]
    }

    /// Anyone claims a taker's stake.
    pub fn claim(&mut self, named: &Named, taker: &Address, side: u8) -> Sent {
        let other = self.other.insecure_clone();
        let accounts = self.pay_accounts(named, taker, side);
        self.send(&other, accounts, &Kpi::Claim)
    }

    /// Anyone refunds a taker's stake.
    pub fn refund(&mut self, named: &Named, taker: &Address, side: u8) -> Sent {
        let other = self.other.insecure_clone();
        let accounts = self.pay_accounts(named, taker, side);
        self.send(&other, accounts, &Kpi::Refund)
    }

    pub fn close_used(&mut self, quote_id: u64, payer: &Address) -> Sent {
        let other = self.other.insecure_clone();
        let accounts = vec![
            Self::rw(self.used(&self.house.pubkey(), quote_id)),
            Self::rw(*payer),
        ];
        self.send(&other, accounts, &Kpi::CloseUsed)
    }

    // ─── the privacy ring ────────────────────────────────────────────────────

    pub fn ring_pda(&self) -> Address {
        Address::find_program_address(&[RING_SEED], &self.program_id).0
    }

    pub fn ring_state(&self) -> Ring {
        Ring::load(&self.data(&self.ring_pda()))
    }

    pub fn set_ring(&mut self, by: &Keypair, authority: Option<&Address>) -> Sent {
        let accounts = vec![
            Self::payer(by),
            Self::ro(self.config()),
            Self::rw(self.ring_pda()),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        self.send(
            by,
            accounts,
            &Kpi::SetRing {
                ring: authority.map(Address::to_bytes),
            },
        )
    }

    pub fn enter_ring(
        &mut self,
        ring: &Keypair,
        payer: &Keypair,
        named: &Named,
        units: i64,
        quote: &Quote,
    ) -> Sent {
        let contract = self.contract(named);
        let house = self.house.pubkey();
        let till = self.wallet(&ring.pubkey());
        let message = self.quote_bytes(quote, &ring.pubkey(), &contract);
        let check = Self::signed(&self.quoter, &message);
        let accounts = vec![
            Self::signs(ring),
            Self::payer(payer),
            Self::ro(self.config()),
            Self::ro(self.ring_pda()),
            Self::rw(contract),
            Self::rw(self.escrow(&contract)),
            Self::ro(self.maker(&house)),
            Self::rw(self.pool(&house)),
            Self::rw(self.used(&house, quote.id)),
            Self::rw(till),
            Self::rw(self.treasury()),
            Self::ro(INSTRUCTIONS_ID),
            Self::ro(TOKEN_PROGRAM_ID),
            Self::ro(SYSTEM_PROGRAM_ID),
        ];
        let entry = self.ix(
            accounts,
            &Kpi::EnterRing {
                units,
                quote: *quote,
            },
        );
        self.send_all(&[payer, ring], &[check, entry])
    }

    pub fn claim_ring(
        &mut self,
        ring: &Keypair,
        named: &Named,
        side: u8,
        units: i64,
        taker_paid: i64,
    ) -> Sent {
        let contract = self.contract(named);
        let house = self.house.pubkey();
        let till = self.wallet(&ring.pubkey());
        let accounts = vec![
            Self::signs(ring),
            Self::ro(self.config()),
            Self::ro(self.ring_pda()),
            Self::rw(contract),
            Self::rw(self.escrow(&contract)),
            Self::rw(till),
            Self::ro(self.maker(&house)),
            Self::rw(self.pool(&house)),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(
            ring,
            accounts,
            &Kpi::ClaimRing {
                side,
                units,
                taker_paid,
            },
        )
    }

    pub fn refund_ring(
        &mut self,
        ring: &Keypair,
        named: &Named,
        side: u8,
        units: i64,
        taker_paid: i64,
    ) -> Sent {
        let contract = self.contract(named);
        let house = self.house.pubkey();
        let till = self.wallet(&ring.pubkey());
        let accounts = vec![
            Self::signs(ring),
            Self::ro(self.config()),
            Self::ro(self.ring_pda()),
            Self::rw(contract),
            Self::rw(self.escrow(&contract)),
            Self::rw(till),
            Self::ro(self.maker(&house)),
            Self::rw(self.pool(&house)),
            Self::ro(TOKEN_PROGRAM_ID),
        ];
        self.send(
            ring,
            accounts,
            &Kpi::RefundRing {
                side,
                units,
                taker_paid,
            },
        )
    }

    // ─── reading ─────────────────────────────────────────────────────────────

    pub fn data(&self, address: &Address) -> Vec<u8> {
        self.svm
            .get_account(address)
            .unwrap_or_else(|| panic!("no account at {address}"))
            .data
    }
    pub fn config_state(&self) -> Config {
        Config::load(&self.data(&self.config()))
    }
    pub fn index_state(&self) -> IndexAccount {
        IndexAccount::load(&self.data(&self.index(INDEX)))
    }
    pub fn contract_state(&self, named: &Named) -> ContractAccount {
        ContractAccount::load(&self.data(&self.contract(named)))
    }
    pub fn maker_state(&self, key: &Address) -> Maker {
        Maker::load(&self.data(&self.maker(key)))
    }
    pub fn stake_state(&self, named: &Named, taker: &Address, side: u8) -> StakeAccount {
        let contract = self.contract(named);
        StakeAccount::load(&self.data(&self.stake(&contract, taker, &self.house.pubkey(), side)))
    }
    pub fn used_state(&self, quote_id: u64) -> Used {
        Used::load(&self.data(&self.used(&self.house.pubkey(), quote_id)))
    }

    /// The escrow of a contract holds exactly one payout for every open unit.
    pub fn escrow_is_whole(&self, named: &Named) {
        let contract = self.contract(named);
        assert_eq!(
            self.balance(&self.escrow(&contract)),
            self.contract_state(named).state.open_units * PAYOUT
        );
    }
}
