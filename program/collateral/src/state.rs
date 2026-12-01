//! The program's accounts, byte for byte. Each is a program-derived address and opens with its
//! kind and layout version, so no account can stand in for another. Integers are little-endian.
//!
//! - Config, seeds ["config"]: the platform's key, the mint and its token program, whether
//!   admission is open, the insurance fund's target and share of revenue, and the ring.
//! - Terms, seeds ["terms", market (2), days (2)]: what the platform publishes for one market
//!   at one tenor, and what the program keeps for it: the mark, the funding index and the net
//!   open interest over every maker.
//! - Maker, seeds ["maker", maker (32)]: one maker, and the running totals of what its pool
//!   must hold over all its markets.
//! - Maker market, seeds ["market", maker (32), market (2), days (2)]: one maker's curve in one
//!   market and tenor, exactly the state the fill rule keeps, with its traders' net lots and
//!   basis and this market's part of the maker's totals.
//! - Position, seeds ["position", trader (32), maker (32), market (2), days (2)]: one trader's
//!   position against one maker.
//!
//! Four kinds of token account hold the money, each created by the program at an address only
//! it can sign for: a maker's pool, seeds ["pool", maker (32)], and its margin vault, seeds
//! ["margin", maker (32)], both owned by the maker's account; and the insurance fund, seeds
//! ["insurance"], and the protocol's treasury, seeds ["treasury"], both owned by the config.
//!
//! A maker that opens its pool to depositors (section 20 of the specification) has four more:
//!
//! - Vault, seeds ["vault", maker (32)]: whether deposits are open, the shares in issue, the
//!   wait between a request and its claim, and up to four tiers.
//! - Receipt, seeds ["receipt", maker (32), depositor (32), tier (1)]: one depositor's shares in
//!   one tier, what they cost, when they unlock, and a request that waits to be claimed.
//! - Depositor, seeds ["depositor", maker (32), depositor (32)]: a depositor the platform put
//!   on a vault's list, where the vault keeps one.
//! - Vault bounds, seeds ["vault_bounds"]: what the platform holds every vault to.
//!
//! and a fifth token account, seeds ["waiting", maker (32)], owned by the maker's account,
//! which holds deposits between their request and their claim. Opening a vault also grows the
//! maker's own account, from [`Maker::LEN`] to [`Maker::GROWN`] bytes: the bytes added hold what
//! its traders are up at the marks, as a running total, which is what a share's value needs.
//! A maker with no vault keeps its account as it was, and both sizes are read.

use whether_program_core::collateral::Terms;
use whether_program_core::{Market, Settings};

pub const CONFIG_SEED: &[u8] = b"config";
pub const TERMS_SEED: &[u8] = b"terms";
pub const MAKER_SEED: &[u8] = b"maker";
pub const MARKET_SEED: &[u8] = b"market";
pub const POSITION_SEED: &[u8] = b"position";
pub const POOL_SEED: &[u8] = b"pool";
pub const MARGIN_SEED: &[u8] = b"margin";
pub const INSURANCE_SEED: &[u8] = b"insurance";
pub const TREASURY_SEED: &[u8] = b"treasury";
pub const VAULT_SEED: &[u8] = b"vault";
pub const WAITING_SEED: &[u8] = b"waiting";
pub const RECEIPT_SEED: &[u8] = b"receipt";
pub const DEPOSITOR_SEED: &[u8] = b"depositor";
pub const BOUNDS_SEED: &[u8] = b"vault_bounds";
pub const QUOTER_SEED: &[u8] = b"quoter";
pub const ATTEST_SEED: &[u8] = b"attest";

pub const KIND_CONFIG: u8 = 1;
pub const KIND_TERMS: u8 = 2;
pub const KIND_MAKER: u8 = 3;
pub const KIND_MARKET: u8 = 4;
pub const KIND_POSITION: u8 = 5;
pub const KIND_VAULT: u8 = 6;
pub const KIND_RECEIPT: u8 = 7;
pub const KIND_DEPOSITOR: u8 = 8;
pub const KIND_BOUNDS: u8 = 9;
pub const KIND_QUOTER: u8 = 10;
pub const KIND_ATTEST: u8 = 11;
/// A maker's tag on a trader, and its limits in a market (`limits.rs`).
pub const KIND_TAG: u8 = 12;
pub const KIND_LIMITS: u8 = 13;
pub const LAYOUT_VERSION: u8 = 1;
/// Where every account keeps the bump of its address.
pub const BUMP: usize = 2;

pub fn is_kind(d: &[u8], kind: u8, len: usize) -> bool {
    d.len() == len && d[0] == kind && d[1] == LAYOUT_VERSION
}

/// A market's terms, at either of their two sizes: with no cap, as every weather market's are,
/// and eight bytes longer for a market with a cap.
pub fn is_terms(d: &[u8]) -> bool {
    is_kind(d, KIND_TERMS, TermsAccount::LEN) || is_kind(d, KIND_TERMS, TermsAccount::CAPPED)
}

/// A maker's account, at either of its two sizes: as it is made, and as it is once the maker
/// has opened its pool to depositors.
pub fn is_maker(d: &[u8]) -> bool {
    is_kind(d, KIND_MAKER, Maker::LEN) || is_kind(d, KIND_MAKER, Maker::GROWN)
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(d[at..at + 2].try_into().expect("2 bytes"))
}
fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(d[at..at + 4].try_into().expect("4 bytes"))
}
fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn i128_at(d: &[u8], at: usize) -> i128 {
    i128::from_le_bytes(d[at..at + 16].try_into().expect("16 bytes"))
}
fn key_at(d: &[u8], at: usize) -> [u8; 32] {
    d[at..at + 32].try_into().expect("32 bytes")
}
fn put(d: &mut [u8], at: usize, bytes: &[u8]) {
    d[at..at + bytes.len()].copy_from_slice(bytes);
}
fn head(d: &mut [u8], kind: u8, bump: u8) {
    d.fill(0);
    d[0] = kind;
    d[1] = LAYOUT_VERSION;
    d[BUMP] = bump;
}

/// The config account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub bump: u8,
    /// While set, anyone may register as a maker.
    pub admission_open: bool,
    /// The bump of the insurance fund's token account.
    pub insurance_bump: u8,
    /// The bump of the treasury's token account, which holds what the protocol has earned.
    pub treasury_bump: u8,
    pub platform: [u8; 32],
    pub mint: [u8; 32],
    pub token_program: [u8; 32],
    /// The address that may trade for members it does not name, if one is registered.
    pub ring: Option<[u8; 32]>,
    /// The insurance fund's target size, in raw money.
    pub fund_target: i64,
    /// The share of the protocol's revenue that goes to the fund below its target, in
    /// thousandths.
    pub fund_share: i64,
    /// The share that goes to the fund at its target and above it, in thousandths. Nothing
    /// until the platform sets one.
    pub fund_share_above: i64,
}

impl Config {
    pub const LEN: usize = 160;

    pub fn load(d: &[u8]) -> Self {
        Config {
            bump: d[BUMP],
            admission_open: d[3] == 1,
            insurance_bump: d[5],
            treasury_bump: d[6],
            platform: key_at(d, 8),
            mint: key_at(d, 40),
            token_program: key_at(d, 72),
            ring: (d[4] == 1).then(|| key_at(d, 104)),
            fund_target: i64_at(d, 136),
            fund_share: i64_at(d, 144),
            fund_share_above: i64_at(d, 152),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_CONFIG, self.bump);
        d[3] = u8::from(self.admission_open);
        d[4] = u8::from(self.ring.is_some());
        d[5] = self.insurance_bump;
        d[6] = self.treasury_bump;
        put(d, 8, &self.platform);
        put(d, 40, &self.mint);
        put(d, 72, &self.token_program);
        put(d, 104, &self.ring.unwrap_or([0u8; 32]));
        put(d, 136, &self.fund_target.to_le_bytes());
        put(d, 144, &self.fund_share.to_le_bytes());
        put(d, 152, &self.fund_share_above.to_le_bytes());
    }
}

/// What the platform publishes for a market at a tenor with each price update, beyond the
/// point value, which is set once when the market is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Published {
    pub initial_per_lot: i64,
    pub maintenance_per_lot: i64,
    pub penalty_per_lot: i64,
    /// The least share of a position one liquidation closes, in thousandths.
    pub min_close_share: i64,
    /// The least size a liquidation leaves open, in thousandths of a lot.
    pub min_left: i64,
    /// The most the mark may move in one update, as a price.
    pub mark_max_move: i64,
    /// The roll term of funding: price per lot per day, positive when longs pay.
    pub roll_per_day: i64,
    /// Net open interest at which the skew charge reaches its cap, in thousandths of a lot.
    pub skew_scale: i64,
    /// The largest skew charge per day, as a price.
    pub skew_cap: i64,
    /// The platform's own fair value, which always counts toward the mark.
    pub reference_fair: i64,
    /// The taker fee: raw money a lot pays the protocol each time it trades.
    pub fee_per_lot: i64,
    /// The issue date these terms price from, in days since 1970 UTC. When it moves on, the
    /// market's window has rolled, and the publication that says so adds the day's funding.
    pub issue_day: i64,
}

impl Published {
    pub const LEN: usize = 96;

    pub fn parse(d: &[u8]) -> Self {
        Published {
            initial_per_lot: i64_at(d, 0),
            maintenance_per_lot: i64_at(d, 8),
            penalty_per_lot: i64_at(d, 16),
            min_close_share: i64_at(d, 24),
            min_left: i64_at(d, 32),
            mark_max_move: i64_at(d, 40),
            roll_per_day: i64_at(d, 48),
            skew_scale: i64_at(d, 56),
            skew_cap: i64_at(d, 64),
            reference_fair: i64_at(d, 72),
            fee_per_lot: i64_at(d, 80),
            issue_day: i64_at(d, 88),
        }
    }

    pub fn write(&self, d: &mut [u8]) {
        let values = [
            self.initial_per_lot,
            self.maintenance_per_lot,
            self.penalty_per_lot,
            self.min_close_share,
            self.min_left,
            self.mark_max_move,
            self.roll_per_day,
            self.skew_scale,
            self.skew_cap,
            self.reference_fair,
            self.fee_per_lot,
            self.issue_day,
        ];
        for (chunk, value) in d.as_chunks_mut::<8>().0.iter_mut().zip(values) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
    }
}

/// A market at a tenor: its terms, its mark, its funding index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermsAccount {
    pub bump: u8,
    pub market: u16,
    pub days: u16,
    /// A sale is never priced below this. Every maker's curve in the market carries it.
    pub floor: Option<i64>,
    /// A buy is never priced above this: the most the market's index can be. Set at listing
    /// and never changed. It is kept here alone: no maker's market account holds it, and
    /// every fill takes it from here, so no maker can set a cap of its own or leave one out.
    /// An account with a cap is [`TermsAccount::CAPPED`] bytes, and one with none
    /// [`TermsAccount::LEN`], as every account made before there were caps is.
    pub cap: Option<i64>,
    /// Raw money one lot pays per one unit of price. Set at listing and never changed.
    pub point_value: i64,
    /// The most inventory, and the most new exposure in a slot, a maker may set for itself.
    pub bound_max_inventory: i64,
    pub bound_slot_cap: i64,
    /// What the platform last published. All zero until it has.
    pub published: Published,
    /// The slot the terms were last published in. Zero until they have been.
    pub terms_slot: u64,
    /// The mark, once the terms have been published.
    pub mark: Option<i64>,
    pub mark_slot: u64,
    pub funding_index: i64,
    /// The issue day funding was last added at: the last roll of the market's window.
    pub funding_day: u64,
    /// Open longs less open shorts over every maker, in thousandths of a lot.
    pub net_open: i64,
    /// How many makers have opened this market.
    pub makers: u32,
}

impl TermsAccount {
    pub const LEN: usize = 200;
    /// The size of a market's terms with a cap: the cap is the eight bytes added.
    pub const CAPPED: usize = 208;

    /// The size of the account for a market with this cap, or with none.
    pub fn len_for(cap: Option<i64>) -> usize {
        if cap.is_some() {
            Self::CAPPED
        } else {
            Self::LEN
        }
    }

    pub fn load(d: &[u8]) -> Self {
        TermsAccount {
            bump: d[BUMP],
            market: u16_at(d, 4),
            days: u16_at(d, 6),
            floor: (d[3] == 1).then(|| i64_at(d, 24)),
            cap: (d.len() == Self::CAPPED).then(|| i64_at(d, Self::LEN)),
            point_value: i64_at(d, 16),
            bound_max_inventory: i64_at(d, 32),
            bound_slot_cap: i64_at(d, 40),
            published: Published::parse(&d[48..48 + Published::LEN]),
            terms_slot: u64_at(d, 144),
            mark: (d[8] == 1).then(|| i64_at(d, 152)),
            mark_slot: u64_at(d, 160),
            funding_index: i64_at(d, 168),
            funding_day: u64_at(d, 176),
            net_open: i64_at(d, 184),
            makers: u32_at(d, 192),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_TERMS, self.bump);
        d[3] = u8::from(self.floor.is_some());
        put(d, 4, &self.market.to_le_bytes());
        put(d, 6, &self.days.to_le_bytes());
        d[8] = u8::from(self.mark.is_some());
        put(d, 16, &self.point_value.to_le_bytes());
        put(d, 24, &self.floor.unwrap_or(0).to_le_bytes());
        put(d, 32, &self.bound_max_inventory.to_le_bytes());
        put(d, 40, &self.bound_slot_cap.to_le_bytes());
        self.published.write(&mut d[48..48 + Published::LEN]);
        put(d, 144, &self.terms_slot.to_le_bytes());
        put(d, 152, &self.mark.unwrap_or(0).to_le_bytes());
        put(d, 160, &self.mark_slot.to_le_bytes());
        put(d, 168, &self.funding_index.to_le_bytes());
        put(d, 176, &self.funding_day.to_le_bytes());
        put(d, 184, &self.net_open.to_le_bytes());
        put(d, 192, &self.makers.to_le_bytes());
        // an account is made at the size its cap asks for (`len_for`), and never changes it
        if let (Some(cap), Self::CAPPED) = (self.cap, d.len()) {
            put(d, Self::LEN, &cap.to_le_bytes());
        }
    }

    /// A price held inside the market's collar, for a market with a cap. A market with no cap
    /// holds a price nowhere, as it always has.
    pub fn held(&self, price: i64) -> i64 {
        match self.cap {
            None => price,
            Some(cap) => self.floor.map_or(price, |floor| price.max(floor)).min(cap),
        }
    }

    /// Whether the market may be priced at `fair`: for a market with a cap, inside its collar.
    pub fn holds(&self, fair: i64) -> bool {
        self.held(fair) == fair
    }

    /// The terms as the collateral rules take them.
    pub fn terms(&self) -> Terms {
        Terms {
            point_value: self.point_value,
            initial_per_lot: self.published.initial_per_lot,
            maintenance_per_lot: self.published.maintenance_per_lot,
            penalty_per_lot: self.published.penalty_per_lot,
            min_close_share: self.published.min_close_share,
            min_left: self.published.min_left,
        }
    }
}

/// What a maker's account holds once the maker has opened its pool to depositors: the running
/// total a share's value is worked out from, and how far the one-off count of the markets the
/// maker already had has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tracking {
    /// What the maker's traders are up at the marks, funding they have not settled included,
    /// summed over every position in every market the count has reached. Exact: it is raw money
    /// times `VALUE_ONE`, before any rounding, and negative when traders are down.
    pub ahead: i128,
    /// The address of the last maker market counted. A market at or before it is in `ahead` and
    /// moves it. One after it is not in yet. All ones once every market is counted.
    pub cursor: [u8; 32],
    /// How many of the maker's markets are in `ahead`.
    pub counted: u32,
    /// The pool has shares in issue: the maker no longer takes money out of it as its own.
    pub shared: bool,
}

impl Tracking {
    /// The cursor of a maker whose every market is counted.
    pub const ALL: [u8; 32] = [0xff; 32];

    /// Whether the maker market at this address is in the running total.
    pub fn counts(&self, market: &[u8; 32]) -> bool {
        market <= &self.cursor
    }
}

/// One maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Maker {
    pub bump: u8,
    pub admitted: bool,
    /// The platform took its admission away. Only the platform admits it again.
    pub barred: bool,
    /// The bumps of its pool and its margin vault.
    pub pool_bump: u8,
    pub margin_bump: u8,
    pub key: [u8; 32],
    /// The sequence of its last update. Zero until the first one.
    pub sequence: u64,
    /// How many markets it has opened.
    pub markets: u32,
    /// What its pool must hold for a trade to add to its exposure, and for it to take money
    /// out: the sum of its markets' parts.
    pub required_total: i64,
    /// Below this its markets only reduce and its winning traders may be closed against it.
    pub floor_total: i64,
    /// What its open positions would be paid above their margins at the marks.
    pub owed_total: i64,
    /// Nothing until the maker opens its pool to depositors, which grows its account.
    pub tracking: Option<Tracking>,
}

impl Maker {
    pub const LEN: usize = 80;
    /// The account's size once the maker has opened its pool to depositors.
    pub const GROWN: usize = 136;

    /// Whether every market the maker has opened is in its running total.
    pub fn counted(&self) -> bool {
        self.tracking
            .is_some_and(|tracking| tracking.counted == self.markets)
    }

    pub fn load(d: &[u8]) -> Self {
        Maker {
            tracking: (d.len() == Self::GROWN).then(|| Tracking {
                ahead: i128_at(d, 80),
                cursor: key_at(d, 96),
                counted: u32_at(d, 128),
                shared: d[132] == 1,
            }),
            bump: d[BUMP],
            admitted: d[3] == 1,
            pool_bump: d[4],
            margin_bump: d[5],
            barred: d[6] == 1,
            key: key_at(d, 8),
            sequence: u64_at(d, 40),
            markets: u32_at(d, 48),
            required_total: i64_at(d, 56),
            floor_total: i64_at(d, 64),
            owed_total: i64_at(d, 72),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_MAKER, self.bump);
        d[3] = u8::from(self.admitted);
        d[4] = self.pool_bump;
        d[5] = self.margin_bump;
        d[6] = u8::from(self.barred);
        put(d, 8, &self.key);
        put(d, 40, &self.sequence.to_le_bytes());
        put(d, 48, &self.markets.to_le_bytes());
        put(d, 56, &self.required_total.to_le_bytes());
        put(d, 64, &self.floor_total.to_le_bytes());
        put(d, 72, &self.owed_total.to_le_bytes());
        if let Some(tracking) = self.tracking.filter(|_| d.len() == Self::GROWN) {
            put(d, 80, &tracking.ahead.to_le_bytes());
            put(d, 96, &tracking.cursor);
            put(d, 128, &tracking.counted.to_le_bytes());
            d[132] = u8::from(tracking.shared);
        }
    }
}

/// One maker's curve in one market and tenor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MakerMarket {
    pub bump: u8,
    pub market: u16,
    pub days: u16,
    pub maker: [u8; 32],
    /// The state the fill rule keeps.
    pub state: Market,
    /// The sum of `side × lots × entry` over the open positions of its traders: those this
    /// program holds, and the ring's members at the entries the ring names.
    pub basis: i128,
    /// Those traders' net lots.
    pub net_lots: i64,
    /// This market's part of the maker's totals, as last computed.
    pub required_part: i64,
    pub floor_part: i64,
    pub owed_part: i64,
}

impl MakerMarket {
    pub const LEN: usize = 248;

    /// The maker's curve as a fill prices against it: with the cap of the market's terms. This
    /// account holds no cap, so every fill, on chain and previewed off it, takes the cap from
    /// the terms through here.
    pub fn priced(&self, terms: &TermsAccount) -> Market {
        let mut state = self.state;
        state.settings.cap = terms.cap;
        state
    }

    pub fn load(d: &[u8]) -> Self {
        MakerMarket {
            bump: d[BUMP],
            market: u16_at(d, 4),
            days: u16_at(d, 6),
            maker: key_at(d, 168),
            state: Market {
                settings: Settings {
                    convex_inventory: i64_at(d, 8),
                    slot_cap: i64_at(d, 16),
                    surge: i64_at(d, 24),
                    max_inventory: i64_at(d, 32),
                    floor: (d[40] == 1).then(|| i64_at(d, 48)),
                    cap: None,
                },
                fair: i64_at(d, 56),
                half_spread: i64_at(d, 64),
                slope: i64_at(d, 72),
                sequence: u64_at(d, 80),
                updated_slot: u64_at(d, 88),
                release_slot: u64_at(d, 96),
                release_window_slots: u64_at(d, 104),
                stale_after_slots: u64_at(d, 112),
                inventory: i64_at(d, 120),
                slot: u64_at(d, 128),
                slot_flow: i64_at(d, 136),
                slot_exposure: i64_at(d, 144),
                open_long: i64_at(d, 152),
                open_short: i64_at(d, 160),
                paused: d[3] == 1,
            },
            basis: i128_at(d, 200),
            net_lots: i64_at(d, 216),
            required_part: i64_at(d, 224),
            floor_part: i64_at(d, 232),
            owed_part: i64_at(d, 240),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        let m = &self.state;
        head(d, KIND_MARKET, self.bump);
        d[3] = u8::from(m.paused);
        put(d, 4, &self.market.to_le_bytes());
        put(d, 6, &self.days.to_le_bytes());
        put(d, 8, &m.settings.convex_inventory.to_le_bytes());
        put(d, 16, &m.settings.slot_cap.to_le_bytes());
        put(d, 24, &m.settings.surge.to_le_bytes());
        put(d, 32, &m.settings.max_inventory.to_le_bytes());
        d[40] = u8::from(m.settings.floor.is_some());
        put(d, 48, &m.settings.floor.unwrap_or(0).to_le_bytes());
        put(d, 56, &m.fair.to_le_bytes());
        put(d, 64, &m.half_spread.to_le_bytes());
        put(d, 72, &m.slope.to_le_bytes());
        put(d, 80, &m.sequence.to_le_bytes());
        put(d, 88, &m.updated_slot.to_le_bytes());
        put(d, 96, &m.release_slot.to_le_bytes());
        put(d, 104, &m.release_window_slots.to_le_bytes());
        put(d, 112, &m.stale_after_slots.to_le_bytes());
        put(d, 120, &m.inventory.to_le_bytes());
        put(d, 128, &m.slot.to_le_bytes());
        put(d, 136, &m.slot_flow.to_le_bytes());
        put(d, 144, &m.slot_exposure.to_le_bytes());
        put(d, 152, &m.open_long.to_le_bytes());
        put(d, 160, &m.open_short.to_le_bytes());
        put(d, 168, &self.maker);
        put(d, 200, &self.basis.to_le_bytes());
        put(d, 216, &self.net_lots.to_le_bytes());
        put(d, 224, &self.required_part.to_le_bytes());
        put(d, 232, &self.floor_part.to_le_bytes());
        put(d, 240, &self.owed_part.to_le_bytes());
    }
}

/// One trader's position against one maker in one market and tenor. `lots` is zero when the
/// trader holds nothing: the account stays, so the next trade need not pay for it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionAccount {
    pub bump: u8,
    pub market: u16,
    pub days: u16,
    pub trader: [u8; 32],
    pub maker: [u8; 32],
    /// Signed from the trader's side.
    pub lots: i64,
    pub entry: i64,
    pub margin: i64,
    pub funding_entry: i64,
    /// The maker's update the trader's last fill was against.
    pub last_sequence: u64,
}

impl PositionAccount {
    pub const LEN: usize = 112;

    pub fn load(d: &[u8]) -> Self {
        PositionAccount {
            bump: d[BUMP],
            market: u16_at(d, 4),
            days: u16_at(d, 6),
            trader: key_at(d, 8),
            maker: key_at(d, 40),
            lots: i64_at(d, 72),
            entry: i64_at(d, 80),
            margin: i64_at(d, 88),
            funding_entry: i64_at(d, 96),
            last_sequence: u64_at(d, 104),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_POSITION, self.bump);
        put(d, 4, &self.market.to_le_bytes());
        put(d, 6, &self.days.to_le_bytes());
        put(d, 8, &self.trader);
        put(d, 40, &self.maker);
        put(d, 72, &self.lots.to_le_bytes());
        put(d, 80, &self.entry.to_le_bytes());
        put(d, 88, &self.margin.to_le_bytes());
        put(d, 96, &self.funding_entry.to_le_bytes());
        put(d, 104, &self.last_sequence.to_le_bytes());
    }

    /// The position as the collateral rules take it, or nothing when it is flat.
    pub fn held(&self) -> Option<whether_program_core::collateral::Position> {
        (self.lots != 0).then_some(whether_program_core::collateral::Position {
            lots: self.lots,
            entry: self.entry,
            margin: self.margin,
            funding_entry: self.funding_entry,
        })
    }

    pub fn set(&mut self, held: Option<&whether_program_core::collateral::Position>) {
        match held {
            Some(p) => {
                self.lots = p.lots;
                self.entry = p.entry;
                self.margin = p.margin;
                self.funding_entry = p.funding_entry;
            }
            None => {
                self.lots = 0;
                self.entry = 0;
                self.margin = 0;
                self.funding_entry = 0;
            }
        }
    }
}

// ─── a maker's pool opened to depositors ─────────────────────────────────────

/// The most tiers a vault has.
pub const MAX_TIERS: usize = 4;
/// The tier of the maker's own shares: no cap, no lockup, and the whole of a gain.
pub const MAKER_TIER: u8 = 255;

/// One tier of a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tier {
    /// The most it takes in deposits, in raw money.
    pub cap: i64,
    /// The depositor's share of a gain, in thousandths. The rest is the protocol's.
    pub share: i64,
    /// How long shares bought into it are locked, in seconds.
    pub lockup: i64,
    /// What it holds: what its receipts' shares cost, in raw money.
    pub held: i64,
    /// Deposits that have asked to come in and wait to be claimed.
    pub waiting: i64,
}

impl Tier {
    pub const LEN: usize = 40;

    /// Whether anything is in it or on its way in: its share and lockup are then fixed.
    pub fn in_use(&self) -> bool {
        self.held != 0 || self.waiting != 0
    }
}

/// A maker's vault: its pool, opened to depositors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultAccount {
    pub bump: u8,
    /// Whether deposits are taken now.
    pub open: bool,
    /// Whether a depositor must be on the platform's list for this vault.
    pub listed: bool,
    /// Whether the pool has been turned into shares: it is, the first time deposits open.
    pub started: bool,
    /// The bump of the token account that holds deposits waiting to be claimed.
    pub waiting_bump: u8,
    pub maker: [u8; 32],
    /// The shares in issue, the maker's own among them.
    pub total_shares: i64,
    /// How long a request waits before it may be claimed, in seconds.
    pub wait: i64,
    /// How many of `tiers` are in use.
    pub count: u8,
    pub tiers: [Tier; MAX_TIERS],
}

impl VaultAccount {
    pub const LEN: usize = 240;

    pub fn load(d: &[u8]) -> Self {
        let mut tiers = [Tier::default(); MAX_TIERS];
        for (index, tier) in tiers.iter_mut().enumerate() {
            let at = 56 + index * Tier::LEN;
            *tier = Tier {
                cap: i64_at(d, at),
                share: i64_at(d, at + 8),
                lockup: i64_at(d, at + 16),
                held: i64_at(d, at + 24),
                waiting: i64_at(d, at + 32),
            };
        }
        VaultAccount {
            bump: d[BUMP],
            open: d[3] == 1,
            listed: d[4] == 1,
            started: d[5] == 1,
            waiting_bump: d[6],
            count: d[7],
            maker: key_at(d, 8),
            total_shares: i64_at(d, 40),
            wait: i64_at(d, 48),
            tiers,
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_VAULT, self.bump);
        d[3] = u8::from(self.open);
        d[4] = u8::from(self.listed);
        d[5] = u8::from(self.started);
        d[6] = self.waiting_bump;
        d[7] = self.count;
        put(d, 8, &self.maker);
        put(d, 40, &self.total_shares.to_le_bytes());
        put(d, 48, &self.wait.to_le_bytes());
        for (index, tier) in self.tiers.iter().enumerate() {
            let at = 56 + index * Tier::LEN;
            put(d, at, &tier.cap.to_le_bytes());
            put(d, at + 8, &tier.share.to_le_bytes());
            put(d, at + 16, &tier.lockup.to_le_bytes());
            put(d, at + 24, &tier.held.to_le_bytes());
            put(d, at + 32, &tier.waiting.to_le_bytes());
        }
    }

    /// The tier a receipt names, if the vault has it. The maker's own tier is not one of these.
    pub fn tier(&self, index: u8) -> Option<&Tier> {
        self.tiers[..self.count as usize].get(index as usize)
    }
}

/// What waits on a receipt to be claimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Nothing,
    /// Money paid in, waiting to buy shares.
    Deposit,
    /// Shares waiting to be sold back.
    Withdrawal,
}

/// One depositor's shares in one tier of one maker's vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub bump: u8,
    /// The tier, or [`MAKER_TIER`] for the maker's own shares.
    pub tier: u8,
    pub pending: Pending,
    pub maker: [u8; 32],
    pub depositor: [u8; 32],
    pub shares: i64,
    /// What the shares held cost when they were bought, in raw money: their value then.
    pub cost: i64,
    /// When the shares may be sold back, in seconds since 1970.
    pub unlock: i64,
    /// The money of a deposit that waits, or the shares of a withdrawal that does.
    pub pending_amount: i64,
    /// When what waits may be claimed, in seconds since 1970.
    pub ready_at: i64,
}

impl Receipt {
    pub const LEN: usize = 128;

    pub fn load(d: &[u8]) -> Self {
        Receipt {
            bump: d[BUMP],
            tier: d[3],
            pending: match d[4] {
                1 => Pending::Deposit,
                2 => Pending::Withdrawal,
                _ => Pending::Nothing,
            },
            maker: key_at(d, 8),
            depositor: key_at(d, 40),
            shares: i64_at(d, 72),
            cost: i64_at(d, 80),
            unlock: i64_at(d, 88),
            pending_amount: i64_at(d, 96),
            ready_at: i64_at(d, 104),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_RECEIPT, self.bump);
        d[3] = self.tier;
        d[4] = match self.pending {
            Pending::Nothing => 0,
            Pending::Deposit => 1,
            Pending::Withdrawal => 2,
        };
        put(d, 8, &self.maker);
        put(d, 40, &self.depositor);
        put(d, 72, &self.shares.to_le_bytes());
        put(d, 80, &self.cost.to_le_bytes());
        put(d, 88, &self.unlock.to_le_bytes());
        put(d, 96, &self.pending_amount.to_le_bytes());
        put(d, 104, &self.ready_at.to_le_bytes());
    }
}

/// A depositor on a vault's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepositorEntry {
    pub bump: u8,
    pub admitted: bool,
    pub maker: [u8; 32],
    pub depositor: [u8; 32],
}

impl DepositorEntry {
    pub const LEN: usize = 72;

    pub fn load(d: &[u8]) -> Self {
        DepositorEntry {
            bump: d[BUMP],
            admitted: d[3] == 1,
            maker: key_at(d, 8),
            depositor: key_at(d, 40),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_DEPOSITOR, self.bump);
        d[3] = u8::from(self.admitted);
        put(d, 8, &self.maker);
        put(d, 40, &self.depositor);
    }
}

/// The key a maker lets publish its curves and pause its markets, and do nothing else: a key
/// that can live in a desk's trusted execution environment while the maker's own key, which
/// alone moves its money, stays in its custody. All zeros is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuoterEntry {
    pub bump: u8,
    pub maker: [u8; 32],
    pub quoter: [u8; 32],
}

impl QuoterEntry {
    pub const LEN: usize = 72;

    pub fn load(d: &[u8]) -> Self {
        QuoterEntry {
            bump: d[BUMP],
            maker: key_at(d, 8),
            quoter: key_at(d, 40),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_QUOTER, self.bump);
        put(d, 8, &self.maker);
        put(d, 40, &self.quoter);
    }
}

/// The zk-TEE's risk bounds (docs/zk_tee.md, section 3), in the circuit's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AttestBounds {
    /// How far one update may move a market's fair value, in thousandths of its half spread
    /// before the update.
    pub most_jump: u64,
    /// The least share of its half spread before the update that a market's half spread keeps,
    /// in thousandths.
    pub least_spread: u64,
    /// The longest staleness an update may give a market's price, in slots.
    pub most_stale: u64,
}

impl AttestBounds {
    pub fn load(d: &[u8], at: usize) -> Self {
        AttestBounds {
            most_jump: u64_at(d, at),
            least_spread: u64_at(d, at + 8),
            most_stale: u64_at(d, at + 16),
        }
    }

    pub fn store(&self, d: &mut [u8], at: usize) {
        put(d, at, &self.most_jump.to_le_bytes());
        put(d, at + 8, &self.least_spread.to_le_bytes());
        put(d, at + 16, &self.most_stale.to_le_bytes());
    }

    pub fn as_array(&self) -> [u64; 3] {
        [self.most_jump, self.least_spread, self.most_stale]
    }
}

/// What a quoter account holds beyond its 72 bytes once a key is attested: whether the key now
/// named is the attested one, the bounds the enclave bound it to, the last slot it may quote at,
/// the builds' root it was proved against, and the nonce the next registration must prove. A
/// quoter account of 72 bytes holds none of it, with a nonce of 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Attested {
    pub live: bool,
    pub bounds: AttestBounds,
    pub expires_slot: u64,
    pub nonce: u64,
    pub builds_root: [u8; 32],
}

impl Attested {
    /// A quoter account's size once it has held an attestation.
    pub const GROWN: usize = 152;

    pub fn load(d: &[u8]) -> Self {
        if d.len() < Self::GROWN {
            return Attested::default();
        }
        Attested {
            live: d[72] == 1,
            bounds: AttestBounds::load(d, 80),
            expires_slot: u64_at(d, 104),
            nonce: u64_at(d, 112),
            builds_root: key_at(d, 120),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        d[72] = u8::from(self.live);
        self.bounds.store(d, 80);
        put(d, 104, &self.expires_slot.to_le_bytes());
        put(d, 112, &self.nonce.to_le_bytes());
        put(d, 120, &self.builds_root);
    }
}

/// The platform's settings for attested quoting keys, seeds ["attest"]: the caps on the bounds,
/// the longest an epoch may run, whether every quoting key must be attested, the approved
/// builds' root and the attester's public key (two field elements, big-endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttestSettings {
    pub bump: u8,
    pub required: bool,
    pub caps: AttestBounds,
    pub most_epoch_slots: u64,
    pub builds_root: [u8; 32],
    pub attester_x: [u8; 32],
    pub attester_y: [u8; 32],
}

impl AttestSettings {
    pub const LEN: usize = 136;

    pub fn load(d: &[u8]) -> Self {
        AttestSettings {
            bump: d[BUMP],
            required: d[3] == 1,
            caps: AttestBounds::load(d, 8),
            most_epoch_slots: u64_at(d, 32),
            builds_root: key_at(d, 40),
            attester_x: key_at(d, 72),
            attester_y: key_at(d, 104),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_ATTEST, self.bump);
        d[3] = u8::from(self.required);
        self.caps.store(d, 8);
        put(d, 32, &self.most_epoch_slots.to_le_bytes());
        put(d, 40, &self.builds_root);
        put(d, 72, &self.attester_x);
        put(d, 104, &self.attester_y);
    }
}

/// What the platform holds every vault to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultBounds {
    pub bump: u8,
    /// Every vault keeps a list of depositors.
    pub list_required: bool,
    /// The least a request waits before its claim, in seconds.
    pub min_wait: i64,
    /// The most of a gain a tier may leave its depositor, in thousandths.
    pub max_share: i64,
    /// The longest lockup a tier may set, in seconds.
    pub max_lockup: i64,
}

impl VaultBounds {
    pub const LEN: usize = 48;

    pub fn load(d: &[u8]) -> Self {
        VaultBounds {
            bump: d[BUMP],
            list_required: d[3] == 1,
            min_wait: i64_at(d, 8),
            max_share: i64_at(d, 16),
            max_lockup: i64_at(d, 24),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_BOUNDS, self.bump);
        d[3] = u8::from(self.list_required);
        put(d, 8, &self.min_wait.to_le_bytes());
        put(d, 16, &self.max_share.to_le_bytes());
        put(d, 24, &self.max_lockup.to_le_bytes());
    }
}
