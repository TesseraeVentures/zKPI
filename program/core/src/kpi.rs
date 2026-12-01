//! The rules of an index on chain and of the contracts that settle on one, in whole numbers
//! (`program/kpi`, `docs/zkpi_program.md`, part B). Like the rest of this crate it has no
//! chain in it, no I/O and no floating point: the program is the accounts, the signatures and
//! the token transfers around these rules, and adds no arithmetic of its own.
//!
//! Scales:
//!
//! - an observation, an average, an index and a level are whole millionths of the index's
//!   unit ([`VALUE_ONE`]), never below nothing;
//! - a unit of a contract pays [`PAYOUT`] of the mint's smallest unit, which is 1.00 of a
//!   token of six decimals;
//! - a price is in millionths of that payout ([`PRICE_ONE`]), above nothing and below one;
//! - a fee is in hundredths of a percent of the payout ([`BPS`]).
//!
//! **The index.** One observation for an epoch. The average takes a step for each:
//!
//! ```text
//! average' = (2 * observation + (steps - 1) * average) / (steps + 1), rounded down
//! ```
//!
//! and the first observation is the first average. The index is the average held inside the
//! collar. An epoch with no observation takes no step. `zkpi/index.py` is the same rule, and
//! the two are held to `tests/fixtures/zkpi/index_cases.json`.
//!
//! **An observation.** Attestors each post a value for an epoch. When enough have posted the
//! same value the observation is agreed: the average steps. For a window of slots after that
//! the attestors may replace it, and the average steps again from where it stood before. Once
//! the window has passed anyone makes it final, and it can be replaced no more.
//!
//! **A contract.** It names a run of epochs and one or two levels. Its value is the sum of
//! the final observations of its epochs, and its outcome is how many of its levels the value
//! reaches. Every unit is backed by exactly one payout, locked when it is opened by the two
//! sides together. After settlement the whole of it goes to the side that was right. A
//! contract that has not settled when its time runs out pays each side back what it put in.
//!
//! **A slope.** A contract of a second kind (`docs/zkpi_program.md`, part C), which is what an
//! option is made of. It has two levels, a low and a high, and two sides. It is entered,
//! counted and paid back as the other kind is. After settlement each unit's payout is split:
//!
//! ```text
//! high side = units * payout * (value held between low and high - low) / (high - low),
//!             rounded down to the mint's smallest unit
//! low side  = the rest
//! ```
//!
//! and the fee on entering one is the lower of the fee on the payout and a tenth of what the
//! taker pays. `zkpi/slope.py` is the same rule, and the two are held to
//! `tests/fixtures/zkpi/slope_cases.json`.

/// One unit of an index, as an observation, an average, an index or a level.
pub const VALUE_ONE: i64 = 1_000_000;
/// What one unit of a contract pays, in the mint's smallest unit.
pub const PAYOUT: i64 = 1_000_000;
/// One, as a price: a price is in millionths of the payout.
pub const PRICE_ONE: i64 = 1_000_000;
/// One, as a fee: a fee is in hundredths of a percent.
pub const BPS: i64 = 10_000;

/// The largest observation, average, floor or cap: a million million units.
pub const MAX_VALUE: i64 = 1_000_000_000_000 * VALUE_ONE;
/// The most steps an average may be taken over.
pub const MAX_STEPS: u16 = 1_000;
/// The most attestors an index may have.
pub const MAX_ATTESTORS: usize = 3;
/// How many final observations an index keeps. A contract counts each epoch of its window
/// while the index still holds it: within this many final observations of its own.
pub const KEPT: usize = 16;
/// The most epochs a contract may name. 28 epochs make a contract of a month.
pub const MAX_EPOCHS: usize = 32;
/// The most levels a contract may have: one for over and under, two for a range.
pub const MAX_LEVELS: usize = 2;
/// The most units one entry may name, and one stake may hold.
pub const MAX_UNITS: i64 = 1_000_000_000;
/// The largest fee on an entry: a tenth of the payout.
pub const MAX_FEE_BPS: u16 = 1_000;
/// The most observations a level may be set from.
pub const MAX_LOOKBACK: usize = 64;
/// The fee on entering a slope is no more than one part in this many of what the taker pays.
pub const SLOPE_FEE_PART: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A collar, a count of steps or a count of attestors is outside its limits.
    BadIndex,
    /// An observation is below nothing or beyond the limit.
    BadObservation,
    /// The epoch is not after the last one stepped, not the one waiting, or not the next
    /// one a contract counts.
    BadEpoch,
    /// An agreed observation is waiting to be made final: nothing else is posted until it is.
    Waiting,
    /// No agreed observation is waiting.
    NothingWaiting,
    /// The challenge window has not passed yet.
    WindowOpen,
    /// The challenge window has passed.
    WindowClosed,
    /// A contract's epochs, levels or slots are outside their limits.
    BadContract,
    /// The side is not one the contract has.
    BadSide,
    /// The units are nothing, below nothing or beyond the limit.
    BadSize,
    /// The price is not above nothing and below one.
    BadPrice,
    /// The fee is beyond the limit.
    BadFee,
    /// The contract takes no entry any more, or is not open.
    Closed,
    /// The contract has not settled.
    NotSettled,
    /// The contract's time has not run out, or it has settled.
    NotRefundable,
    /// A number left the range the program works in.
    Overflow,
}

// ─── the index ───────────────────────────────────────────────────────────────

/// The average after one more observation. The first observation is the first average.
pub fn step(average: Option<i64>, observation: i64, steps: u16) -> Result<i64, Error> {
    if !(0..=MAX_VALUE).contains(&observation) {
        return Err(Error::BadObservation);
    }
    if steps == 0 || steps > MAX_STEPS {
        return Err(Error::BadIndex);
    }
    let Some(average) = average else {
        return Ok(observation);
    };
    if !(0..=MAX_VALUE).contains(&average) {
        return Err(Error::Overflow);
    }
    let weighed = 2 * observation as i128 + (steps as i128 - 1) * average as i128;
    // a mean of two numbers within the limit, weighted and rounded down, is within it
    Ok((weighed / (steps as i128 + 1)) as i64)
}

/// A value held inside a collar.
pub fn hold(floor: i64, cap: i64, value: i64) -> i64 {
    value.max(floor).min(cap)
}

/// What one attestor says an epoch's observation is, with the hash of what it was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vote {
    pub epoch: u64,
    pub value: i64,
    pub inputs: [u8; 32],
}

/// An agreed observation inside its challenge window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Agreed {
    pub epoch: u64,
    pub value: i64,
    pub inputs: [u8; 32],
    /// The average as it stood before this observation's step: a correction steps from here.
    pub before: Option<i64>,
    /// The slot the value now standing was agreed in. The window runs from it.
    pub slot: u64,
}

/// An observation that can be replaced no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Final {
    pub epoch: u64,
    pub value: i64,
}

/// An index: its collar, the weight of a step, and where its average stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Index {
    pub floor: i64,
    pub cap: i64,
    pub steps: u16,
    /// The average after the last agreed observation. Nothing until the first.
    pub average: Option<i64>,
    /// The average held inside the collar. The floor until the first observation.
    pub index: i64,
    /// The last epoch stepped. It means nothing until there is an average.
    pub epoch: u64,
    /// What each attestor last posted for an epoch that is not agreed yet.
    pub votes: [Option<Vote>; MAX_ATTESTORS],
    /// The agreed observation inside its window, if one is.
    pub agreed: Option<Agreed>,
}

/// What a post did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Posted {
    /// Kept. Not enough attestors have posted this value yet.
    Kept,
    /// Enough have: the average has taken its step.
    Agreed,
}

impl Index {
    /// An index with no observation yet. `average` is the average so far, where the index
    /// is listed with a history, and `epoch` the last epoch of it.
    pub fn new(
        floor: i64,
        cap: i64,
        steps: u16,
        average: Option<i64>,
        epoch: u64,
    ) -> Result<Self, Error> {
        if floor < 0 || cap < floor || cap > MAX_VALUE || steps == 0 || steps > MAX_STEPS {
            return Err(Error::BadIndex);
        }
        if average.is_some_and(|average| !(0..=MAX_VALUE).contains(&average)) {
            return Err(Error::BadObservation);
        }
        Ok(Index {
            floor,
            cap,
            steps,
            average,
            index: hold(floor, cap, average.unwrap_or(floor)),
            epoch: if average.is_some() { epoch } else { 0 },
            votes: [None; MAX_ATTESTORS],
            agreed: None,
        })
    }

    fn take(&mut self, before: Option<i64>, value: i64) -> Result<(), Error> {
        let average = step(before, value, self.steps)?;
        self.average = Some(average);
        self.index = hold(self.floor, self.cap, average);
        Ok(())
    }

    /// Attestor number `attestor` posts `vote`. It is agreed once `needed` attestors have
    /// posted the same epoch, value and hash, and the average then takes its step.
    ///
    /// The epoch is after the last one stepped. While an agreed observation is inside its
    /// window nothing is posted: it is replaced or made final first.
    pub fn post(
        &mut self,
        attestor: usize,
        vote: Vote,
        needed: usize,
        slot: u64,
    ) -> Result<Posted, Error> {
        if attestor >= MAX_ATTESTORS || needed == 0 || needed > MAX_ATTESTORS {
            return Err(Error::BadIndex);
        }
        if !(0..=MAX_VALUE).contains(&vote.value) {
            return Err(Error::BadObservation);
        }
        if self.agreed.is_some() {
            return Err(Error::Waiting);
        }
        if self.average.is_some() && vote.epoch <= self.epoch {
            return Err(Error::BadEpoch);
        }
        self.votes[attestor] = Some(vote);
        let same = self
            .votes
            .iter()
            .filter(|held| **held == Some(vote))
            .count();
        if same < needed {
            return Ok(Posted::Kept);
        }
        let before = self.average;
        self.take(before, vote.value)?;
        self.epoch = vote.epoch;
        self.votes = [None; MAX_ATTESTORS];
        self.agreed = Some(Agreed {
            epoch: vote.epoch,
            value: vote.value,
            inputs: vote.inputs,
            before,
            slot,
        });
        Ok(Posted::Agreed)
    }

    /// The attestors replace the agreed observation inside its window. The caller has held
    /// the replacement to as many attestors as an agreement takes. The average steps again
    /// from where it stood before, and the window runs again from this slot.
    pub fn replace(&mut self, vote: Vote, slot: u64, window: u64) -> Result<(), Error> {
        let agreed = self.agreed.ok_or(Error::NothingWaiting)?;
        if vote.epoch != agreed.epoch {
            return Err(Error::BadEpoch);
        }
        if !(0..=MAX_VALUE).contains(&vote.value) {
            return Err(Error::BadObservation);
        }
        if passed(agreed.slot, window, slot) {
            return Err(Error::WindowClosed);
        }
        self.take(agreed.before, vote.value)?;
        self.agreed = Some(Agreed {
            value: vote.value,
            inputs: vote.inputs,
            slot,
            ..agreed
        });
        Ok(())
    }

    /// Once the window has passed, the agreed observation is final.
    pub fn finalize(&mut self, slot: u64, window: u64) -> Result<Final, Error> {
        let agreed = self.agreed.ok_or(Error::NothingWaiting)?;
        if !passed(agreed.slot, window, slot) {
            return Err(Error::WindowOpen);
        }
        self.agreed = None;
        Ok(Final {
            epoch: agreed.epoch,
            value: agreed.value,
        })
    }
}

/// Whether a window of `window` slots that began at `from` has passed at `slot`: that many
/// slots have gone by since. A window too long to end never passes.
pub fn passed(from: u64, window: u64, slot: u64) -> bool {
    slot.checked_sub(from)
        .is_some_and(|waited| waited >= window)
}

/// The last final observations of an index, the oldest written over first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    pub epochs: [u64; KEPT],
    pub values: [i64; KEPT],
    /// How many are held, up to [`KEPT`].
    pub count: u8,
    /// Where the next is written.
    pub next: u8,
}

impl Kept {
    pub const EMPTY: Kept = Kept {
        epochs: [0; KEPT],
        values: [0; KEPT],
        count: 0,
        next: 0,
    };

    pub fn push(&mut self, made: Final) {
        let at = self.next as usize % KEPT;
        self.epochs[at] = made.epoch;
        self.values[at] = made.value;
        self.next = ((at + 1) % KEPT) as u8;
        self.count = (self.count as usize + 1).min(KEPT) as u8;
    }

    /// The final observation of `epoch`, if it is still held.
    pub fn of(&self, epoch: u64) -> Option<i64> {
        (0..(self.count as usize).min(KEPT))
            .find(|at| self.epochs[*at] == epoch)
            .map(|at| self.values[at])
    }

    /// The latest epoch held.
    pub fn latest(&self) -> Option<u64> {
        (0..(self.count as usize).min(KEPT))
            .map(|at| self.epochs[at])
            .max()
    }
}

// ─── a contract ──────────────────────────────────────────────────────────────

/// What a contract pays by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Over and under with one level, or a range with two: a unit's whole payout goes to the
    /// one side the value falls on.
    Levels,
    /// Two levels and two sides: a unit's payout is split between them by where the value
    /// falls from the low level to the high one.
    Slope,
}

impl Kind {
    /// The kind as an account and an instruction keep it. Zero is a contract by levels, so an
    /// account written before there were kinds reads as one.
    pub fn byte(self) -> u8 {
        match self {
            Kind::Levels => 0,
            Kind::Slope => 1,
        }
    }

    pub fn of(byte: u8) -> Option<Kind> {
        match byte {
            0 => Some(Kind::Levels),
            1 => Some(Kind::Slope),
            _ => None,
        }
    }
}

/// A contract on an index: over and under with one level, a range with two, or a slope
/// between two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contract {
    pub kind: Kind,
    /// The first epoch of the window, and how many epochs it has.
    pub first_epoch: u64,
    pub epochs: u8,
    /// The levels, rising. Only the first `level_count` count.
    pub levels: [i64; MAX_LEVELS],
    pub level_count: u8,
    /// No entry is taken at or after this slot.
    pub close_slot: u64,
    /// At or after this slot a contract that has not settled pays each side back.
    pub timeout_slot: u64,
    /// How many of the window's epochs have been counted, and their sum so far.
    pub counted: u8,
    pub sum: i64,
    /// Whether every epoch has been counted: the sum is then the value.
    pub settled: bool,
    /// How many of the levels the value reaches. It means nothing until the contract settles.
    pub outcome: u8,
    /// Units open: each has one payout in the escrow.
    pub open_units: i64,
}

impl Contract {
    /// A contract by levels: over and under with one, a range with two.
    pub fn new(
        first_epoch: u64,
        epochs: u8,
        levels: &[i64],
        close_slot: u64,
        timeout_slot: u64,
    ) -> Result<Self, Error> {
        Contract::of(
            Kind::Levels,
            first_epoch,
            epochs,
            levels,
            close_slot,
            timeout_slot,
        )
    }

    /// A contract of `kind`. Its levels rise, none is below nothing, and a slope has exactly
    /// two: its low and its high.
    pub fn of(
        kind: Kind,
        first_epoch: u64,
        epochs: u8,
        levels: &[i64],
        close_slot: u64,
        timeout_slot: u64,
    ) -> Result<Self, Error> {
        if epochs == 0
            || epochs as usize > MAX_EPOCHS
            || first_epoch.checked_add(epochs as u64).is_none()
            || levels.is_empty()
            || levels.len() > MAX_LEVELS
            || (kind == Kind::Slope && levels.len() != 2)
            || levels.iter().any(|level| *level < 0)
            || levels.windows(2).any(|pair| pair[0] >= pair[1])
            || close_slot >= timeout_slot
        {
            return Err(Error::BadContract);
        }
        let mut held = [0; MAX_LEVELS];
        for (at, level) in levels.iter().enumerate() {
            held[at] = *level;
        }
        Ok(Contract {
            kind,
            first_epoch,
            epochs,
            levels: held,
            level_count: levels.len() as u8,
            close_slot,
            timeout_slot,
            counted: 0,
            sum: 0,
            settled: false,
            outcome: 0,
            open_units: 0,
        })
    }

    /// The last epoch of the window.
    pub fn last_epoch(&self) -> u64 {
        self.first_epoch + self.epochs as u64 - 1
    }

    /// How many sides the contract has: by levels one more than its levels, and a slope two,
    /// 0 its low side and 1 its high side.
    pub fn sides(&self) -> u8 {
        match self.kind {
            Kind::Levels => self.level_count + 1,
            Kind::Slope => 2,
        }
    }

    /// The next epoch the contract has to count, if it has not counted them all.
    pub fn next_epoch(&self) -> Option<u64> {
        (!self.settled).then(|| self.first_epoch + self.counted as u64)
    }

    /// Whether the contract's time has run out with its value not made.
    pub fn refundable(&self, slot: u64) -> bool {
        !self.settled && slot >= self.timeout_slot
    }

    /// Count the final observation of the next epoch of the window. With the last one the
    /// contract settles: its value is the sum, and its outcome how many levels that reaches.
    /// Nothing is counted once the contract's time has run out: it pays back instead.
    pub fn count(&mut self, made: Final, slot: u64) -> Result<(), Error> {
        if self.settled || slot >= self.timeout_slot {
            return Err(Error::Closed);
        }
        if Some(made.epoch) != self.next_epoch() {
            return Err(Error::BadEpoch);
        }
        if made.value < 0 {
            return Err(Error::BadObservation);
        }
        self.sum = self.sum.checked_add(made.value).ok_or(Error::Overflow)?;
        self.counted += 1;
        if self.counted == self.epochs {
            self.settled = true;
            self.outcome = outcome(self.sum, &self.levels[..self.level_count as usize]);
        }
        Ok(())
    }
}

/// Which side a value pays: how many of the rising levels it is at or above. With one level,
/// 1 is YES and 0 is NO. With two, 0 is below the first, 1 between them and 2 at or above the
/// second.
pub fn outcome(value: i64, levels: &[i64]) -> u8 {
    levels.iter().filter(|level| value >= **level).count() as u8
}

/// What one entry moves: what the taker pays into the escrow, what the maker's pool locks
/// there beside it, and the fee the taker pays on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub taker: i64,
    pub maker: i64,
    pub fee: i64,
}

/// The money of an entry of `units` at `price` into a contract by levels. The taker pays the
/// price of a unit, rounded up to the mint's smallest unit, for each unit, and the maker locks
/// the rest, so the two always make exactly one payout a unit. The fee is a share of the
/// payout, rounded up.
pub fn enter(units: i64, price: i64, fee_bps: u16) -> Result<Entry, Error> {
    enter_as(Kind::Levels, units, price, fee_bps)
}

/// The money of an entry into a contract of `kind`. What the two sides put in is the same for
/// every kind. The fee on a slope is the lower of the share of the payout and one part in
/// [`SLOPE_FEE_PART`] of what the taker pays, each rounded up: an option far from its strike
/// costs little, and its fee is never most of its price.
pub fn enter_as(kind: Kind, units: i64, price: i64, fee_bps: u16) -> Result<Entry, Error> {
    if units <= 0 || units > MAX_UNITS {
        return Err(Error::BadSize);
    }
    if price <= 0 || price >= PRICE_ONE {
        return Err(Error::BadPrice);
    }
    if fee_bps > MAX_FEE_BPS {
        return Err(Error::BadFee);
    }
    // every number here is above nothing, and the largest is a thousand million payouts times
    // the largest fee, which 64 bits hold eight times over
    let total = units as u64 * PAYOUT as u64;
    let a_unit = up(price as u64 * PAYOUT as u64, PRICE_ONE as u64);
    let taker = (units as u64).checked_mul(a_unit).ok_or(Error::Overflow)?;
    let of_payout = up(total * fee_bps as u64, BPS as u64);
    let fee = match kind {
        Kind::Levels => of_payout,
        Kind::Slope => of_payout.min(taker.div_ceil(SLOPE_FEE_PART as u64)),
    };
    // Each side puts something in and the fee is within its limit, for every size, price and
    // fee an entry may have (`proofs/kpi.smt2`). It is held here all the same, whatever the
    // arithmetic above has done.
    if taker == 0 || taker >= total || fee > total / (BPS as u64 / MAX_FEE_BPS as u64) {
        return Err(Error::Overflow);
    }
    Ok(Entry {
        taker: taker as i64,
        maker: (total - taker) as i64,
        fee: fee as i64,
    })
}

/// `a / b` rounded up, for a divisor above nothing.
fn up(a: u64, b: u64) -> u64 {
    a.div_ceil(b)
}

/// What one taker holds on one side of a contract against one maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stake {
    pub side: u8,
    pub units: i64,
    /// What the taker has paid into the escrow for these units, and the maker locked there.
    pub taker_paid: i64,
    pub maker_locked: i64,
}

impl Stake {
    pub fn empty(side: u8) -> Self {
        Stake {
            side,
            units: 0,
            taker_paid: 0,
            maker_locked: 0,
        }
    }
}

/// Who a stake's escrow goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paid {
    pub to_taker: i64,
    pub to_maker: i64,
}

/// How the escrow of some units of a slope is split between its two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub high: i64,
    pub low: i64,
}

/// The split of `units` of a slope from `low` to `high` at `value`. The high side is paid
///
/// ```text
/// units * payout * (value held between low and high - low) / (high - low)
/// ```
///
/// rounded down to the mint's smallest unit, and the low side the rest, so the two always
/// make exactly one payout a unit. At or below the low level the high side is paid nothing,
/// and at or above the high level all of it, with no division.
pub fn slope(units: i64, value: i64, low: i64, high: i64) -> Result<Split, Error> {
    if units <= 0 || units > MAX_UNITS {
        return Err(Error::BadSize);
    }
    if low < 0 || low >= high {
        return Err(Error::BadContract);
    }
    if value < 0 {
        return Err(Error::BadObservation);
    }
    // every number here is above nothing and within 64 bits: a thousand million payouts, and
    // two differences of levels that are not below nothing
    let total = units as u64 * PAYOUT as u64;
    let above = (hold(low, high, value) - low) as u64;
    let width = (high - low) as u64;
    let to_high = if above == 0 {
        0
    } else if above == width {
        total as u128
    } else {
        share(total, above, width)
    };
    // A share of the escrow is never more than the escrow, for every size, value and pair of
    // levels (`proofs/kpi.smt2`). It is held here all the same, whatever the division has done.
    if to_high > total as u128 {
        return Err(Error::Overflow);
    }
    Ok(Split {
        high: to_high as i64,
        low: (total as u128 - to_high) as i64,
    })
}

/// `total * above / width` rounded down, for a width above nothing. Two numbers of 64 bits
/// multiply within 128.
fn share(total: u64, above: u64, width: u64) -> u128 {
    total as u128 * above as u128 / width as u128
}

impl Contract {
    /// A taker enters `units` on `side` at `price`, at `slot`. The contract's open units and
    /// the stake both grow by them. Returns the money that moves.
    pub fn enter(
        &mut self,
        stake: &mut Stake,
        units: i64,
        price: i64,
        fee_bps: u16,
        slot: u64,
    ) -> Result<Entry, Error> {
        if self.settled || slot >= self.close_slot {
            return Err(Error::Closed);
        }
        if stake.side >= self.sides() {
            return Err(Error::BadSide);
        }
        let entry = enter_as(self.kind, units, price, fee_bps)?;
        let held = stake.units.checked_add(units).ok_or(Error::Overflow)?;
        if held > MAX_UNITS {
            return Err(Error::BadSize);
        }
        let open = self.open_units.checked_add(units).ok_or(Error::Overflow)?;
        let paid = stake
            .taker_paid
            .checked_add(entry.taker)
            .ok_or(Error::Overflow)?;
        let locked = stake
            .maker_locked
            .checked_add(entry.maker)
            .ok_or(Error::Overflow)?;
        (stake.units, stake.taker_paid, stake.maker_locked) = (held, paid, locked);
        self.open_units = open;
        Ok(entry)
    }

    /// After settlement. By levels, the whole of a stake's escrow goes to the taker if their
    /// side is the outcome, and to the maker if it is not. On a slope the escrow is split at
    /// the contract's value: the taker is paid their side's part and the maker the other. The
    /// stake is closed.
    pub fn claim(&mut self, stake: &Stake) -> Result<Paid, Error> {
        if !self.settled {
            return Err(Error::NotSettled);
        }
        let total = self.held(stake)?;
        let to_taker = match self.kind {
            Kind::Levels if stake.side == self.outcome => total,
            Kind::Levels => 0,
            Kind::Slope => {
                let split = slope(stake.units, self.sum, self.levels[0], self.levels[1])?;
                match stake.side {
                    0 => split.low,
                    1 => split.high,
                    _ => return Err(Error::BadSide),
                }
            }
        };
        // a part of the escrow is never more than the escrow, nor below nothing
        if !(0..=total).contains(&to_taker) {
            return Err(Error::Overflow);
        }
        self.open_units -= stake.units;
        Ok(Paid {
            to_taker,
            to_maker: total - to_taker,
        })
    }

    /// After the time-out with the contract unsettled: each side takes back exactly what it
    /// put in. The stake is closed.
    pub fn refund(&mut self, stake: &Stake, slot: u64) -> Result<Paid, Error> {
        if !self.refundable(slot) {
            return Err(Error::NotRefundable);
        }
        self.held(stake)?;
        self.open_units -= stake.units;
        Ok(Paid {
            to_taker: stake.taker_paid,
            to_maker: stake.maker_locked,
        })
    }

    /// What the escrow holds for a stake that is open in the contract: one payout a unit,
    /// which is what the two sides put in together. Whoever pays it out takes the stake's
    /// units out of the contract.
    fn held(&self, stake: &Stake) -> Result<i64, Error> {
        if stake.units <= 0 || stake.units > self.open_units {
            return Err(Error::BadSize);
        }
        let total = stake
            .taker_paid
            .checked_add(stake.maker_locked)
            .ok_or(Error::Overflow)?;
        if total as i128 != stake.units as i128 * PAYOUT as i128 {
            return Err(Error::Overflow);
        }
        Ok(total)
    }
}

// ─── a level ─────────────────────────────────────────────────────────────────

/// The level a contract of `epochs` epochs is listed with, from the observations of the
/// epochs before its window, oldest first: the median of the sums of every `epochs` of them
/// in a row. With an even count of sums it is the mean of the two middle ones, rounded down.
pub fn level(observations: &[i64], epochs: usize) -> Result<i64, Error> {
    let count = observations.len();
    if epochs == 0
        || epochs > count
        || count > MAX_LOOKBACK
        || observations
            .iter()
            .any(|seen| !(0..=MAX_VALUE).contains(seen))
    {
        return Err(Error::BadContract);
    }
    let sums = count - epochs + 1;
    let mut sorted = [0i128; MAX_LOOKBACK];
    for (start, slot) in sorted.iter_mut().enumerate().take(sums) {
        *slot = observations[start..start + epochs]
            .iter()
            .map(|seen| *seen as i128)
            .sum();
    }
    sorted[..sums].sort_unstable();
    let middle = sums / 2;
    let median = if sums % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2
    };
    i64::try_from(median).map_err(|_| Error::Overflow)
}
