//! The program's addresses and instructions, as a service builds them. Each instruction's
//! accounts are in the order `whether_perps_collateral::processor` lists them, and its data as
//! `whether_perps_collateral::instruction` reads it.

use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::limits::{LIMITS_SEED, TAG_SEED};
use whether_perps_collateral::processor::{BPF_LOADER_UPGRADEABLE_ID, SYSTEM_PROGRAM_ID};
use whether_perps_collateral::state::{
    AttestBounds, AttestSettings, Attested, DepositorEntry, QuoterEntry, Receipt, VaultAccount,
    VaultBounds, ATTEST_SEED, BOUNDS_SEED, DEPOSITOR_SEED, KIND_ATTEST, KIND_BOUNDS,
    KIND_DEPOSITOR, KIND_QUOTER, KIND_RECEIPT, KIND_VAULT, MAKER_TIER, QUOTER_SEED, RECEIPT_SEED,
    VAULT_SEED, WAITING_SEED,
};
use whether_perps_collateral::state::{
    Config, Maker, MakerMarket, PositionAccount, Published, TermsAccount, CONFIG_SEED,
    INSURANCE_SEED, KIND_CONFIG, KIND_MARKET, KIND_POSITION, LAYOUT_VERSION, MAKER_SEED,
    MARGIN_SEED, MARKET_SEED, POOL_SEED, POSITION_SEED, TERMS_SEED, TREASURY_SEED,
};
use whether_program_core::collateral as rules;
use whether_program_core::{Entry, Side};

use crate::chain::Chain;
use crate::Res;

/// A market at a tenor, as the program names it: the market's number and the window's days.
pub type Id = (u16, u16);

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
pub struct Program {
    pub id: Address,
}

impl Program {
    fn pda(&self, seeds: &[&[u8]]) -> Address {
        Address::find_program_address(seeds, &self.id).0
    }

    pub fn program_data(&self) -> Address {
        Address::find_program_address(&[self.id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0
    }
    pub fn config(&self) -> Address {
        self.pda(&[CONFIG_SEED])
    }
    pub fn insurance(&self) -> Address {
        self.pda(&[INSURANCE_SEED])
    }
    pub fn treasury(&self) -> Address {
        self.pda(&[TREASURY_SEED])
    }
    pub fn terms(&self, id: Id) -> Address {
        self.pda(&[TERMS_SEED, &id.0.to_le_bytes(), &id.1.to_le_bytes()])
    }
    pub fn maker(&self, key: &Address) -> Address {
        self.pda(&[MAKER_SEED, key.as_ref()])
    }
    pub fn pool(&self, key: &Address) -> Address {
        self.pda(&[POOL_SEED, key.as_ref()])
    }
    pub fn margin(&self, key: &Address) -> Address {
        self.pda(&[MARGIN_SEED, key.as_ref()])
    }
    pub fn market(&self, key: &Address, id: Id) -> Address {
        self.pda(&[
            MARKET_SEED,
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ])
    }
    pub fn position(&self, trader: &Address, key: &Address, id: Id) -> Address {
        self.pda(&[
            POSITION_SEED,
            trader.as_ref(),
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ])
    }

    pub fn vault(&self, key: &Address) -> Address {
        self.pda(&[VAULT_SEED, key.as_ref()])
    }
    pub fn waiting(&self, key: &Address) -> Address {
        self.pda(&[WAITING_SEED, key.as_ref()])
    }
    pub fn receipt(&self, key: &Address, depositor: &Address, tier: u8) -> Address {
        self.pda(&[RECEIPT_SEED, key.as_ref(), depositor.as_ref(), &[tier]])
    }
    pub fn depositor(&self, key: &Address, depositor: &Address) -> Address {
        self.pda(&[DEPOSITOR_SEED, key.as_ref(), depositor.as_ref()])
    }
    pub fn vault_bounds(&self) -> Address {
        self.pda(&[BOUNDS_SEED])
    }
    /// The account that names a maker's quoting key.
    pub fn quoter(&self, key: &Address) -> Address {
        self.pda(&[QUOTER_SEED, key.as_ref()])
    }
    /// A maker's tag on a trader (`whether_perps_collateral::limits`).
    pub fn tag(&self, key: &Address, trader: &Address) -> Address {
        self.pda(&[TAG_SEED, key.as_ref(), trader.as_ref()])
    }
    /// A maker's limits in one market and tenor.
    pub fn limits(&self, key: &Address, id: Id) -> Address {
        self.pda(&[
            LIMITS_SEED,
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ])
    }
    /// The platform's settings for attested quoting keys (docs/zk_tee.md).
    pub fn attestation(&self) -> Address {
        self.pda(&[ATTEST_SEED])
    }

    fn instruction(&self, accounts: Vec<AccountMeta>, data: Vec<u8>) -> Instruction {
        Instruction {
            program_id: self.id,
            accounts,
            data,
        }
    }

    // ─── the upgrade authority and the platform ──────────────────────────────

    pub fn initialize(
        &self,
        authority: &Address,
        platform: &Address,
        mint: &Address,
        token_program: &Address,
        fund_target: i64,
        fund_share: i64,
    ) -> Instruction {
        let mut data = vec![0u8];
        data.extend(platform.to_bytes());
        data.extend(fund_target.to_le_bytes());
        data.extend(fund_share.to_le_bytes());
        self.instruction(
            vec![
                payer(*authority),
                rw(self.config()),
                ro(self.program_data()),
                ro(*mint),
                rw(self.insurance()),
                rw(self.treasury()),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    pub fn list_market(
        &self,
        platform: &Address,
        id: Id,
        point_value: i64,
        floor: Option<i64>,
        cap: Option<i64>,
        bounds: (i64, i64),
    ) -> Instruction {
        let mut data = vec![1u8];
        data.extend(id.0.to_le_bytes());
        data.extend(id.1.to_le_bytes());
        data.extend(point_value.to_le_bytes());
        data.push(u8::from(floor.is_some()));
        data.extend(floor.unwrap_or(0).to_le_bytes());
        data.extend(bounds.0.to_le_bytes());
        data.extend(bounds.1.to_le_bytes());
        // a market with a cap says so in nine bytes more. One with none sends the data it
        // always has
        if let Some(cap) = cap {
            data.push(1);
            data.extend(cap.to_le_bytes());
        }
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                rw(self.terms(id)),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// `makers` is every maker in the market, as [`makers_in_order`] gives them.
    pub fn publish_terms(
        &self,
        platform: &Address,
        id: Id,
        published: &Published,
        makers: &[(Address, Address)],
    ) -> Instruction {
        let mut data = vec![2u8; 1 + Published::LEN];
        published.write(&mut data[1..]);
        let mut accounts = vec![signer(*platform), ro(self.config()), rw(self.terms(id))];
        for (market, maker) in makers {
            accounts.push(rw(*market));
            accounts.push(rw(*maker));
        }
        self.instruction(accounts, data)
    }

    pub fn admit_maker(
        &self,
        by: &Address,
        key: &Address,
        admitted: bool,
        mint: &Address,
        token_program: &Address,
    ) -> Instruction {
        let mut data = vec![3u8];
        data.extend(key.to_bytes());
        data.push(u8::from(admitted));
        self.instruction(
            vec![
                payer(*by),
                ro(self.config()),
                rw(self.maker(key)),
                rw(self.pool(key)),
                rw(self.margin(key)),
                ro(*mint),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// SetRing, by the platform: the one address that may trade for members of a ring, or none.
    pub fn set_ring(&self, platform: &Address, ring: Option<&Address>) -> Instruction {
        let mut data = vec![5u8, u8::from(ring.is_some())];
        data.extend(ring.map_or([0u8; 32], |ring| ring.to_bytes()));
        self.instruction(vec![signer(*platform), rw(self.config())], data)
    }

    /// SetFund, by the platform: the insurance fund's target, its share of the fee below the
    /// target and its share from the target up, the shares in thousandths.
    pub fn set_fund(
        &self,
        platform: &Address,
        target: i64,
        share: i64,
        share_above: i64,
    ) -> Instruction {
        let mut data = vec![24u8];
        data.extend(target.to_le_bytes());
        data.extend(share.to_le_bytes());
        data.extend(share_above.to_le_bytes());
        self.instruction(vec![signer(*platform), rw(self.config())], data)
    }

    pub fn fund_insurance(
        &self,
        payer_key: &Address,
        source: &Address,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        let mut data = vec![18u8];
        data.extend(amount.to_le_bytes());
        self.instruction(
            vec![
                signer(*payer_key),
                ro(self.config()),
                rw(self.insurance()),
                rw(*source),
                ro(*token_program),
            ],
            data,
        )
    }

    // ─── a maker ─────────────────────────────────────────────────────────────

    pub fn fund_pool(
        &self,
        payer_key: &Address,
        key: &Address,
        source: &Address,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        let mut data = vec![6u8];
        data.extend(amount.to_le_bytes());
        self.instruction(
            vec![
                signer(*payer_key),
                ro(self.config()),
                ro(self.maker(key)),
                rw(self.pool(key)),
                rw(*source),
                ro(*token_program),
            ],
            data,
        )
    }

    pub fn open_market(&self, key: &Address, id: Id, settings: &MakerSettings) -> Instruction {
        let mut data = vec![8u8];
        for value in [
            settings.convex_inventory,
            settings.slot_cap,
            settings.surge,
            settings.max_inventory,
        ] {
            data.extend(value.to_le_bytes());
        }
        self.instruction(
            vec![
                payer(*key),
                ro(self.config()),
                rw(self.terms(id)),
                rw(self.maker(key)),
                rw(self.market(key, id)),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// One update: the maker's next sequence, and an entry for each market named.
    pub fn publish_update(
        &self,
        key: &Address,
        sequence: u64,
        entries: &[(Id, Entry)],
    ) -> Instruction {
        let mut data = vec![9u8];
        data.extend(sequence.to_le_bytes());
        data.push(entries.len() as u8);
        let mut accounts = vec![signer(*key), rw(self.maker(key))];
        for (id, entry) in entries {
            data.extend(entry.fair.to_le_bytes());
            data.extend(entry.half_spread.to_le_bytes());
            data.extend(entry.slope.to_le_bytes());
            data.extend(entry.release_slot.to_le_bytes());
            data.extend(entry.release_window_slots.to_le_bytes());
            data.extend(entry.stale_after_slots.to_le_bytes());
            accounts.push(rw(self.market(key, *id)));
        }
        self.instruction(accounts, data)
    }

    pub fn set_paused(&self, key: &Address, id: Id, paused: bool) -> Instruction {
        self.instruction(
            vec![signer(*key), ro(self.maker(key)), rw(self.market(key, id))],
            vec![10u8, u8::from(paused)],
        )
    }

    /// The maker names its quoting key, or with `None` takes it away. Signed by the maker's
    /// own key, which pays for the quoter's account the first time.
    pub fn set_quoter(&self, key: &Address, quoter: Option<&Address>) -> Instruction {
        let mut data = vec![33u8];
        data.extend(quoter.map_or([0u8; 32], Address::to_bytes));
        self.instruction(
            vec![
                payer(*key),
                ro(self.maker(key)),
                rw(self.quoter(key)),
                ro(SYSTEM_PROGRAM_ID),
                // whether the platform requires attested keys, which the program reads here
                ro(self.attestation()),
            ],
            data,
        )
    }

    /// The platform sets what an attested quoting key is held to (docs/zk_tee.md).
    pub fn set_attestation(&self, platform: &Address, settings: &AttestSettings) -> Instruction {
        let mut data = vec![36u8];
        for cap in settings.caps.as_array() {
            data.extend(cap.to_le_bytes());
        }
        data.extend(settings.most_epoch_slots.to_le_bytes());
        data.push(u8::from(settings.required));
        data.extend(settings.builds_root);
        data.extend(settings.attester_x);
        data.extend(settings.attester_y);
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                rw(self.attestation()),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// A maker names a quoting key with its epoch proof: `proof` is `a`, `b` and `c` as the
    /// prover writes them, `a` negated and every point compressed.
    pub fn register_attested_quoter(
        &self,
        key: &Address,
        quoter: &Address,
        bounds: &AttestBounds,
        expires_slot: u64,
        proof: (&[u8; 32], &[u8; 64], &[u8; 32]),
    ) -> Instruction {
        let mut data = vec![37u8];
        data.extend(quoter.to_bytes());
        for bound in bounds.as_array() {
            data.extend(bound.to_le_bytes());
        }
        data.extend(expires_slot.to_le_bytes());
        data.extend(proof.0);
        data.extend(proof.1);
        data.extend(proof.2);
        self.instruction(
            vec![
                payer(*key),
                ro(self.maker(key)),
                rw(self.quoter(key)),
                ro(self.attestation()),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// One update of `maker`'s curves, signed by its quoting key.
    pub fn publish_quoted(
        &self,
        quoter: &Address,
        maker: &Address,
        sequence: u64,
        entries: &[(Id, Entry)],
    ) -> Instruction {
        let mut instruction = self.publish_update(maker, sequence, entries);
        instruction.data[0] = 34;
        // the quoter signs in the maker's place, and the quoter's account comes before the
        // maker's
        instruction.accounts[0] = signer(*quoter);
        instruction.accounts.insert(1, ro(self.quoter(maker)));
        instruction
    }

    /// A pause or a resume of one of `maker`'s markets, signed by its quoting key.
    pub fn set_paused_quoted(
        &self,
        quoter: &Address,
        maker: &Address,
        id: Id,
        paused: bool,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*quoter),
                ro(self.quoter(maker)),
                ro(self.maker(maker)),
                rw(self.market(maker, id)),
            ],
            vec![35u8, u8::from(paused)],
        )
    }

    // ─── a trader ────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn trade(
        &self,
        trader: &Address,
        tokens: &Address,
        key: &Address,
        id: Id,
        token_program: &Address,
        side: Side,
        lots: i64,
        limit: Option<i64>,
        expected: Option<u64>,
    ) -> Instruction {
        let mut data = vec![11u8, u8::from(side == Side::Sell)];
        data.extend(lots.to_le_bytes());
        data.push(u8::from(limit.is_some()));
        data.extend(limit.unwrap_or(0).to_le_bytes());
        data.push(u8::from(expected.is_some()));
        data.extend(expected.unwrap_or(0).to_le_bytes());
        self.instruction(
            vec![
                payer(*trader),
                ro(self.config()),
                rw(self.terms(id)),
                rw(self.maker(key)),
                rw(self.market(key, id)),
                rw(self.position(trader, key, id)),
                rw(*tokens),
                rw(self.pool(key)),
                rw(self.margin(key)),
                rw(self.insurance()),
                rw(self.treasury()),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
                ro(self.tag(key, trader)),
                rw(self.limits(key, id)),
            ],
            data,
        )
    }

    /// The maker tags a trader, who may then only reduce what they hold against it, or clears
    /// the tag. The maker pays for the tag's account the first time.
    pub fn set_tagged(&self, maker: &Address, trader: &Address, tagged: bool) -> Instruction {
        let mut data = vec![38u8];
        data.extend(trader.as_ref());
        data.push(u8::from(tagged));
        self.instruction(
            vec![
                payer(*maker),
                ro(self.maker(maker)),
                rw(self.tag(maker, trader)),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// The maker's limits in one of its markets: the most lots one trader may hold, in
    /// thousandths, and the most the maker may lose there in a UTC day; zero is none.
    pub fn set_limits(
        &self,
        maker: &Address,
        id: Id,
        max_position: i64,
        daily_loss_limit: i64,
    ) -> Instruction {
        let mut data = vec![39u8];
        data.extend(max_position.to_le_bytes());
        data.extend(daily_loss_limit.to_le_bytes());
        self.instruction(
            vec![
                payer(*maker),
                ro(self.maker(maker)),
                ro(self.market(maker, id)),
                rw(self.limits(maker, id)),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// More margin for a position the trader holds, from the trader's tokens.
    pub fn add_margin(
        &self,
        trader: &Address,
        tokens: &Address,
        key: &Address,
        id: Id,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        let mut data = vec![12u8];
        data.extend(amount.to_le_bytes());
        self.instruction(
            vec![
                AccountMeta::new_readonly(*trader, true),
                ro(self.config()),
                ro(self.maker(key)),
                rw(self.position(trader, key, id)),
                rw(*tokens),
                rw(self.margin(key)),
                ro(*token_program),
            ],
            data,
        )
    }

    /// Margin a position holds above its initial margin, back to the trader's tokens.
    pub fn remove_margin(
        &self,
        trader: &Address,
        tokens: &Address,
        key: &Address,
        id: Id,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        let mut data = vec![13u8];
        data.extend(amount.to_le_bytes());
        self.instruction(
            vec![
                AccountMeta::new_readonly(*trader, true),
                ro(self.config()),
                ro(self.terms(id)),
                ro(self.maker(key)),
                rw(self.position(trader, key, id)),
                rw(*tokens),
                rw(self.margin(key)),
                ro(*token_program),
            ],
            data,
        )
    }

    // ─── a keeper ────────────────────────────────────────────────────────────

    pub fn update_mark(&self, id: Id, makers: &[(Address, Address)]) -> Instruction {
        let mut accounts = vec![rw(self.terms(id))];
        for (market, maker) in makers {
            accounts.push(rw(*market));
            accounts.push(rw(*maker));
        }
        self.instruction(accounts, vec![14u8])
    }

    #[allow(clippy::too_many_arguments)]
    pub fn liquidate(
        &self,
        keeper: &Address,
        keeper_tokens: &Address,
        trader: &Address,
        trader_tokens: &Address,
        key: &Address,
        id: Id,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*keeper),
                ro(self.config()),
                rw(self.terms(id)),
                rw(self.maker(key)),
                rw(self.market(key, id)),
                rw(self.position(trader, key, id)),
                rw(*trader_tokens),
                rw(*keeper_tokens),
                rw(self.pool(key)),
                rw(self.margin(key)),
                rw(self.insurance()),
                ro(*token_program),
            ],
            vec![16u8],
        )
    }

    pub fn reduce_maker(
        &self,
        keeper: &Address,
        trader: &Address,
        trader_tokens: &Address,
        key: &Address,
        id: Id,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*keeper),
                ro(self.config()),
                rw(self.terms(id)),
                rw(self.maker(key)),
                rw(self.market(key, id)),
                rw(self.position(trader, key, id)),
                rw(*trader_tokens),
                rw(self.pool(key)),
                rw(self.margin(key)),
                rw(self.insurance()),
                ro(*token_program),
            ],
            vec![17u8],
        )
    }
}

impl Program {
    // ─── a maker's vault (section 20) ────────────────────────────────────────

    /// SetVaultBounds, by the platform: the least wait in seconds, the most of a gain a tier may
    /// leave its depositor in thousandths, the longest lockup in seconds, and whether every
    /// vault keeps a list.
    pub fn set_vault_bounds(
        &self,
        platform: &Address,
        min_wait: i64,
        max_share: i64,
        max_lockup: i64,
        list_required: bool,
    ) -> Instruction {
        let mut data = vec![25u8];
        data.extend(min_wait.to_le_bytes());
        data.extend(max_share.to_le_bytes());
        data.extend(max_lockup.to_le_bytes());
        data.push(u8::from(list_required));
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                rw(self.vault_bounds()),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// OpenVault, by the maker: the vault, its waiting account and the maker's own receipt.
    pub fn open_vault(
        &self,
        key: &Address,
        mint: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                payer(*key),
                ro(self.config()),
                rw(self.maker(key)),
                rw(self.vault(key)),
                rw(self.waiting(key)),
                rw(self.receipt(key, key, MAKER_TIER)),
                ro(self.vault_bounds()),
                ro(*mint),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            vec![26u8],
        )
    }

    /// SetTiers, by the maker: deposits open or closed, a list or none, the wait in seconds,
    /// and each tier as its cap, the depositor's share in thousandths and its lockup in seconds.
    pub fn set_tiers(
        &self,
        key: &Address,
        open: bool,
        listed: bool,
        wait: i64,
        tiers: &[(i64, i64, i64)],
    ) -> Instruction {
        let mut data = vec![27u8, u8::from(open), u8::from(listed)];
        data.extend(wait.to_le_bytes());
        data.push(tiers.len() as u8);
        for (cap, share, lockup) in tiers {
            data.extend(cap.to_le_bytes());
            data.extend(share.to_le_bytes());
            data.extend(lockup.to_le_bytes());
        }
        self.instruction(
            vec![
                signer(*key),
                ro(self.config()),
                rw(self.maker(key)),
                rw(self.vault(key)),
                ro(self.vault_bounds()),
                ro(self.pool(key)),
                rw(self.receipt(key, key, MAKER_TIER)),
            ],
            data,
        )
    }

    /// AdmitDepositor, by the platform: a depositor on a maker's list, or off it.
    pub fn admit_depositor(
        &self,
        platform: &Address,
        key: &Address,
        depositor: &Address,
        admitted: bool,
    ) -> Instruction {
        let mut data = vec![28u8];
        data.extend(depositor.to_bytes());
        data.push(u8::from(admitted));
        self.instruction(
            vec![
                payer(*platform),
                ro(self.config()),
                ro(self.maker(key)),
                rw(self.depositor(key, depositor)),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// Deposit, by a depositor: asks to buy shares in a tier with `amount` from `tokens`.
    pub fn deposit(
        &self,
        depositor: &Address,
        tokens: &Address,
        key: &Address,
        tier: u8,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        let mut data = vec![29u8, tier];
        data.extend(amount.to_le_bytes());
        self.instruction(
            vec![
                payer(*depositor),
                ro(self.config()),
                ro(self.maker(key)),
                rw(self.vault(key)),
                rw(self.receipt(key, depositor, tier)),
                ro(self.depositor(key, depositor)),
                rw(*tokens),
                rw(self.waiting(key)),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            data,
        )
    }

    /// Withdraw, by a depositor: asks to sell `shares` of their receipt in a tier back.
    pub fn withdraw(
        &self,
        depositor: &Address,
        key: &Address,
        tier: u8,
        shares: i64,
    ) -> Instruction {
        let mut data = vec![30u8];
        data.extend(shares.to_le_bytes());
        self.instruction(
            vec![
                signer(*depositor),
                ro(self.maker(key)),
                ro(self.vault(key)),
                rw(self.receipt(key, depositor, tier)),
            ],
            data,
        )
    }

    /// Claim, by anyone: carries out what waits on a receipt, paying `tokens`, which must be the
    /// receipt's own depositor's.
    pub fn claim(
        &self,
        key: &Address,
        depositor: &Address,
        tier: u8,
        tokens: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                ro(self.config()),
                ro(self.maker(key)),
                rw(self.vault(key)),
                rw(self.receipt(key, depositor, tier)),
                ro(self.depositor(key, depositor)),
                rw(self.pool(key)),
                rw(self.waiting(key)),
                rw(*tokens),
                rw(self.treasury()),
                ro(*token_program),
            ],
            vec![31u8],
        )
    }

    /// CountMarkets, by the maker: each market's account, and where positions are open in it,
    /// its terms and every position's account, which `positions` gives in the order of their
    /// addresses.
    pub fn count_markets(
        &self,
        key: &Address,
        restart: bool,
        markets: &[(Id, Vec<Address>)],
    ) -> Instruction {
        let mut data = vec![32u8, u8::from(restart), markets.len() as u8];
        let mut accounts = vec![signer(*key), rw(self.maker(key))];
        for (id, positions) in markets {
            data.push(positions.len() as u8);
            accounts.push(ro(self.market(key, *id)));
            if !positions.is_empty() {
                accounts.push(ro(self.terms(*id)));
                accounts.extend(positions.iter().map(|address| ro(*address)));
            }
        }
        self.instruction(accounts, data)
    }
}

/// What the program holds, read whole: its config, and every account of each kind.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub config: Option<Config>,
    pub terms: Vec<TermsAccount>,
    pub makers: Vec<Maker>,
    pub markets: Vec<(Address, MakerMarket)>,
    pub positions: Vec<PositionAccount>,
    /// The platform's bounds on every vault, once it has set them.
    pub bounds: Option<VaultBounds>,
    pub vaults: Vec<VaultAccount>,
    pub receipts: Vec<Receipt>,
    pub depositors: Vec<DepositorEntry>,
    /// Each maker's quoting key, where it has named one.
    pub quoters: Vec<QuoterEntry>,
    /// The attestation of each quoting key that has held one, by maker (docs/zk_tee.md).
    pub attested: Vec<([u8; 32], Attested)>,
    /// The platform's settings for attested quoting keys, once it has set them.
    pub attestation: Option<AttestSettings>,
}

/// Every account of one of the program's kinds.
pub fn accounts_of(
    chain: &mut dyn Chain,
    program: &Program,
    kind: u8,
    len: usize,
) -> Res<Vec<(Address, Vec<u8>)>> {
    chain.program_accounts(&program.id, &[kind, LAYOUT_VERSION], len)
}

impl Snapshot {
    /// The config alone. `None` before the program is initialized.
    pub fn config_of(chain: &mut dyn Chain, program: &Program) -> Res<Option<Config>> {
        Ok(chain
            .account(&program.config())?
            .filter(|account| {
                account.owner == program.id
                    && whether_perps_collateral::state::is_kind(
                        &account.data,
                        KIND_CONFIG,
                        Config::LEN,
                    )
            })
            .map(|account| Config::load(&account.data)))
    }

    /// The markets' terms and the makers' markets: what the publisher and the mark need.
    pub fn markets(chain: &mut dyn Chain, program: &Program) -> Res<Snapshot> {
        let mut snapshot = Self::whole(chain, program)?;
        snapshot.positions.clear();
        Ok(snapshot)
    }

    /// Everything, positions too: what a keeper needs. It is one request, for every account
    /// the program owns, and so one slot's state: a request for each kind would be five, and
    /// each could be answered at a slot of its own.
    pub fn whole(chain: &mut dyn Chain, program: &Program) -> Res<Snapshot> {
        let mut snapshot = Snapshot::default();
        let config = program.config();
        for (address, data) in chain.owned(&program.id)? {
            use whether_perps_collateral::state::is_kind;
            if is_kind(&data, KIND_CONFIG, Config::LEN) {
                if address == config {
                    snapshot.config = Some(Config::load(&data));
                }
            } else if whether_perps_collateral::state::is_terms(&data) {
                snapshot.terms.push(TermsAccount::load(&data));
            } else if whether_perps_collateral::state::is_maker(&data) {
                snapshot.makers.push(Maker::load(&data));
            } else if is_kind(&data, KIND_MARKET, MakerMarket::LEN) {
                snapshot.markets.push((address, MakerMarket::load(&data)));
            } else if is_kind(&data, KIND_POSITION, PositionAccount::LEN) {
                snapshot.positions.push(PositionAccount::load(&data));
            } else if is_kind(&data, KIND_VAULT, VaultAccount::LEN) {
                snapshot.vaults.push(VaultAccount::load(&data));
            } else if is_kind(&data, KIND_RECEIPT, Receipt::LEN) {
                snapshot.receipts.push(Receipt::load(&data));
            } else if is_kind(&data, KIND_DEPOSITOR, DepositorEntry::LEN) {
                snapshot.depositors.push(DepositorEntry::load(&data));
            } else if is_kind(&data, KIND_QUOTER, QuoterEntry::LEN)
                || is_kind(&data, KIND_QUOTER, Attested::GROWN)
            {
                let entry = QuoterEntry::load(&data);
                if data.len() == Attested::GROWN {
                    snapshot.attested.push((entry.maker, Attested::load(&data)));
                }
                snapshot.quoters.push(entry);
            } else if is_kind(&data, KIND_ATTEST, AttestSettings::LEN)
                && address == program.attestation()
            {
                snapshot.attestation = Some(AttestSettings::load(&data));
            } else if is_kind(&data, KIND_BOUNDS, VaultBounds::LEN)
                && address == program.vault_bounds()
            {
                snapshot.bounds = Some(VaultBounds::load(&data));
            }
        }
        // the order a chain lists accounts in is its own: the same reading is the same snapshot
        snapshot
            .terms
            .sort_by_key(|terms| (terms.market, terms.days));
        snapshot.makers.sort_by_key(|maker| maker.key);
        snapshot
            .markets
            .sort_by_key(|(address, _)| address.to_bytes());
        // A market's cap is kept in its terms and in no maker's account, and the program gives
        // it to every fill. So each maker's curve here is as a fill prices against it, and a
        // preview of a fill is the fill.
        for (_, market) in &mut snapshot.markets {
            let id = (market.market, market.days);
            if let Some(terms) = snapshot.terms.iter().find(|t| (t.market, t.days) == id) {
                market.state = market.priced(terms);
            }
        }
        snapshot.vaults.sort_by_key(|vault| vault.maker);
        snapshot
            .receipts
            .sort_by_key(|receipt| (receipt.maker, receipt.depositor, receipt.tier));
        snapshot
            .depositors
            .sort_by_key(|entry| (entry.maker, entry.depositor));
        snapshot.quoters.sort_by_key(|entry| entry.maker);
        snapshot.attested.sort_by_key(|(maker, _)| *maker);
        snapshot.positions.sort_by_key(|position| {
            (
                position.trader,
                position.maker,
                position.market,
                position.days,
            )
        });
        Ok(snapshot)
    }

    /// The maintenance margin of all open interest, in raw money: for every maker's market, the
    /// lots its traders have open, long and short added, at the maintenance margin a lot the
    /// market's terms carry. A market with no terms published has nothing open.
    pub fn open_maintenance(&self) -> Res<i64> {
        let mut total: i64 = 0;
        for (_, market) in &self.markets {
            let Some(terms) = self.terms_of((market.market, market.days)) else {
                continue;
            };
            let open = market
                .state
                .open_long
                .checked_add(market.state.open_short)
                .ok_or("a market's open interest is out of range")?;
            let held = rules::requirement(terms.published.maintenance_per_lot, open)
                .map_err(|_| "a market's maintenance margin is out of range")?;
            total = total
                .checked_add(held)
                .ok_or("the open interest's margin is out of range")?;
        }
        Ok(total)
    }

    pub fn vault_of(&self, key: &Address) -> Option<&VaultAccount> {
        self.vaults
            .iter()
            .find(|vault| vault.maker == key.to_bytes())
    }

    pub fn maker_of(&self, key: &Address) -> Option<&Maker> {
        self.makers.iter().find(|maker| maker.key == key.to_bytes())
    }

    /// What a maker still has to count to bring the markets it had into its running total:
    /// every one of its markets after the last counted, in the order of their addresses, each
    /// with the addresses of its open positions in theirs. A market whose open interest the
    /// program's positions do not account for, a ring member's among it, cannot be counted
    /// yet, and that is an error.
    pub fn counts_due(&self, program: &Program, key: &Address) -> Res<Vec<(Id, Vec<Address>)>> {
        let maker = self.maker_of(key).ok_or("the maker has no account")?;
        let tracking = maker.tracking.ok_or("the maker has not opened its vault")?;
        let mut due = Vec::new();
        for (address, market) in &self.markets {
            if market.maker != maker.key || tracking.counts(&address.to_bytes()) {
                continue;
            }
            let id = (market.market, market.days);
            let mut held: Vec<Address> = self
                .positions
                .iter()
                .filter(|position| {
                    position.maker == maker.key
                        && (position.market, position.days) == id
                        && position.lots != 0
                })
                .map(|position| {
                    program.position(&Address::new_from_array(position.trader), key, id)
                })
                .collect();
            held.sort_by_key(|address| address.to_bytes());
            let (long, short) = self
                .positions
                .iter()
                .filter(|position| {
                    position.maker == maker.key && (position.market, position.days) == id
                })
                .fold((0i64, 0i64), |(long, short), position| {
                    (long + position.lots.max(0), short + (-position.lots).max(0))
                });
            if long != market.state.open_long || short != market.state.open_short {
                return Err(format!(
                    "market {} at {} days has open interest that is not the program's positions \
                     (a ring member's): it cannot be counted until that closes",
                    id.0, id.1
                ));
            }
            due.push((id, held));
        }
        Ok(due)
    }

    pub fn terms_of(&self, id: Id) -> Option<&TermsAccount> {
        self.terms.iter().find(|t| (t.market, t.days) == id)
    }

    /// Every maker in a market, as `publish_terms` and `update_mark` take them: each one's
    /// market account and its maker account, in the order of the market accounts' addresses.
    pub fn makers_in_order(&self, program: &Program, id: Id) -> Vec<(Address, Address)> {
        let mut found: Vec<(Address, Address)> = self
            .markets
            .iter()
            .filter(|(_, market)| (market.market, market.days) == id)
            .map(|(address, market)| {
                (
                    *address,
                    program.maker(&Address::new_from_array(market.maker)),
                )
            })
            .collect();
        found.sort_by_key(|(address, _)| address.to_bytes());
        found
    }
}

/// What a token account holds, from its data.
pub fn token_balance(data: &[u8]) -> Res<i64> {
    let bytes: [u8; 8] = data
        .get(64..72)
        .and_then(|slice| slice.try_into().ok())
        .ok_or("that is not a token account")?;
    i64::try_from(u64::from_le_bytes(bytes)).map_err(|_| "a balance past what is counted".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use whether_perps_collateral::instruction::Instruction as Parsed;

    fn program() -> Program {
        Program {
            id: Address::new_from_array([7; 32]),
        }
    }

    fn key(byte: u8) -> Address {
        Address::new_from_array([byte; 32])
    }

    #[test]
    fn every_instruction_is_data_the_program_reads() {
        let p = program();
        let published = Published {
            initial_per_lot: 8,
            maintenance_per_lot: 4,
            penalty_per_lot: 1,
            min_close_share: 200,
            min_left: 100,
            mark_max_move: 6,
            roll_per_day: -3,
            skew_scale: 1_000,
            skew_cap: 0,
            reference_fair: 100,
            fee_per_lot: 2,
            issue_day: 20_000,
        };
        let entry = Entry {
            fair: 5,
            half_spread: 6,
            slope: 7,
            release_slot: 8,
            release_window_slots: 9,
            stale_after_slots: 10,
        };
        let token = key(40);
        let all = [
            p.initialize(&key(1), &key(2), &key(3), &token, 9, 200),
            p.list_market(&key(2), (5, 7), 1_000_000, Some(0), None, (20_000, 8_000)),
            p.publish_terms(&key(2), (5, 7), &published, &[(key(8), key(9))]),
            p.admit_maker(&key(2), &key(4), true, &key(3), &token),
            p.fund_insurance(&key(2), &key(5), &token, 10),
            p.fund_pool(&key(4), &key(4), &key(5), &token, 10),
            p.open_market(
                &key(4),
                (5, 7),
                &MakerSettings {
                    convex_inventory: 1,
                    slot_cap: 2,
                    surge: 3,
                    max_inventory: 4,
                },
            ),
            p.publish_update(&key(4), 3, &[((5, 7), entry), ((5, 30), entry)]),
            p.set_paused(&key(4), (5, 7), true),
            p.trade(
                &key(6),
                &key(5),
                &key(4),
                (5, 7),
                &token,
                Side::Sell,
                1_000,
                Some(9),
                None,
            ),
            p.update_mark((5, 7), &[(key(8), key(9))]),
            p.liquidate(
                &key(10),
                &key(11),
                &key(6),
                &key(5),
                &key(4),
                (5, 7),
                &token,
            ),
            p.reduce_maker(&key(10), &key(6), &key(5), &key(4), (5, 7), &token),
        ];
        for ix in &all {
            assert_eq!(ix.program_id, p.id);
            assert!(Parsed::parse(&ix.data).is_ok(), "tag {}", ix.data[0]);
        }
        // a market listed with a cap says so in nine bytes more, and one with none sends the
        // data it always has
        let collar = (Some(4_100_000), Some(7_200_000));
        let capped = p.list_market(&key(2), (6, 7), 1_000_000, collar.0, collar.1, (9, 8));
        assert_eq!((all[1].data.len(), capped.data.len()), (38, 47));
        assert_eq!(
            capped.accounts,
            all[1].accounts[..3]
                .iter()
                .cloned()
                .chain([all[1].accounts[3].clone()])
                .map(|mut meta| {
                    if meta.pubkey == p.terms((5, 7)) {
                        meta.pubkey = p.terms((6, 7));
                    }
                    meta
                })
                .collect::<Vec<_>>()
        );
        for (ix, expected) in [(&all[1], (Some(0), None)), (&capped, collar)] {
            match Parsed::parse(&ix.data) {
                Ok(Parsed::ListMarket { floor, cap, .. }) => assert_eq!((floor, cap), expected),
                _ => panic!("the listing did not come back"),
            }
        }
        // and what it reads is what was written
        match Parsed::parse(&all[2].data) {
            Ok(Parsed::PublishTerms { published: read }) => assert_eq!(read, published),
            _ => panic!("the terms did not come back"),
        }
        match Parsed::parse(&all[7].data) {
            Ok(Parsed::PublishUpdate { sequence, entries }) => {
                assert_eq!((sequence, entries.len()), (3, 2 * 48));
            }
            _ => panic!("the update did not come back"),
        }
        // an update names the maker's account and then a market for each entry, in their order
        assert_eq!(all[7].accounts.len(), 4);
        assert_eq!(all[7].accounts[2].pubkey, p.market(&key(4), (5, 7)));
        assert_eq!(all[7].accounts[3].pubkey, p.market(&key(4), (5, 30)));
        // a trade names the program's own treasury and fund
        assert!(all[9].accounts.iter().any(|a| a.pubkey == p.treasury()));
        assert!(all[9].accounts.iter().any(|a| a.pubkey == p.insurance()));
        assert!(all[9].accounts[0].is_signer && all[9].accounts[0].is_writable);
    }

    #[test]
    fn every_address_is_its_own() {
        let p = program();
        let all = [
            p.config(),
            p.insurance(),
            p.treasury(),
            p.terms((1, 7)),
            p.terms((1, 30)),
            p.terms((2, 7)),
            p.maker(&key(4)),
            p.pool(&key(4)),
            p.margin(&key(4)),
            p.market(&key(4), (1, 7)),
            p.market(&key(5), (1, 7)),
            p.position(&key(6), &key(4), (1, 7)),
            p.position(&key(6), &key(5), (1, 7)),
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn makers_are_given_in_the_order_of_their_market_accounts() {
        let p = program();
        let market = |maker: u8, id: Id| MakerMarket {
            bump: 0,
            market: id.0,
            days: id.1,
            maker: [maker; 32],
            state: whether_program_core::Market::new(whether_program_core::Settings {
                convex_inventory: 10_000,
                slot_cap: 8_000,
                surge: 3_000,
                max_inventory: 20_000,
                floor: None,
                cap: None,
            })
            .unwrap(),
            basis: 0,
            net_lots: 0,
            required_part: 0,
            floor_part: 0,
            owed_part: 0,
        };
        let snapshot = Snapshot {
            markets: vec![
                (key(90), market(4, (1, 7))),
                (key(20), market(5, (1, 7))),
                (key(50), market(6, (1, 7))),
                (key(10), market(4, (1, 30))),
            ],
            ..Snapshot::default()
        };
        let found = snapshot.makers_in_order(&p, (1, 7));
        assert_eq!(
            found,
            vec![
                (key(20), p.maker(&key(5))),
                (key(50), p.maker(&key(6))),
                (key(90), p.maker(&key(4))),
            ]
        );
        assert!(snapshot.makers_in_order(&p, (9, 9)).is_empty());
    }

    #[test]
    fn a_balance_is_read_from_a_token_account() {
        let mut data = vec![0u8; 165];
        data[64..72].copy_from_slice(&1_234_567u64.to_le_bytes());
        assert_eq!(token_balance(&data), Ok(1_234_567));
        assert!(token_balance(&[0u8; 10]).is_err());
    }
}
