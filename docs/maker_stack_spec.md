# The house maker stack: contracts and work packages

Version 1.0, 10 November 2026. Approved by Ben on that date.
v0.2: the maker is written in Rust (Ben's decision), with the log checked across
both languages by shared fixture files. v0.3: pricing between oracle updates,
an `obs.hour` event, and packages for the nowcast and the model tournament.

This turns the house maker from a batch job that writes a price file into a
system that runs: events in, a deterministic state machine, actions out, every
step logged and replayable. The shape is the one in the trading-stack article
Ben shared on 10 November. What differs is that the house quotes a curve, not
an order book, so its race is forecast release to on-chain update, not
microseconds.

The two contracts in sections 2 and 3 are what let the packages in section 5 be
built in parallel. A package may not change a contract. If one needs changing,
stop and ask Ben, because every other package depends on it.

## 1. What exists and what does not

| Exists, tested | Does not exist |
| --- | --- |
| Fair values per market and tenor (`wat/fair.py`) | Anything that runs continuously |
| What a trade pays by size, surge, slot cap (`wat/impact.py`) | A Solana program |
| Funding: roll, premium, skew (`wat/funding.py`) | A record of what the maker saw and did |
| The event log and replay, Python reference (`wat/events.py`) with cross-language fixtures | A simulator with informed flow |
| A Rust port of the fill rule, uncompiled (`aomi-app/src/fill.rs`) | Any compiled Rust, and any hedge in a listed market |

## 2. Contract one: the event log

The reference is `wat/events.py`, tested in `tests/test_events.py`. It is the
authority on the envelope. This section is the authority on the bodies.

The maker's machines are written in Rust. The model, and so the pricing step and
the demo, stay in Python. Both sides read and write the same log, so the Rust
log crate (package 0) must agree with the reference byte for byte. The files in
`tests/fixtures/events/` are the test: `good.jsonl` must be read and written
back unchanged, `torn_tail.jsonl` must read as its first twelve events, each
`bad_*.jsonl` must be refused, and the digest of the decisions in
`expected.json` must come out as the value given there.

### Rules

1. **One append-only file per session,** JSON Lines, canonical form. `seq`
   counts from zero with no gaps. `ts` is nanoseconds since 1970 UTC and never
   goes backwards.
2. **Log first.** An incoming event is written when it is seen. An action is
   written before it is carried out.
3. **A machine reads only events.** No system clock, no network, no file other
   than one an event names by path and hash, no random source without a seed
   carried in an event.
4. **Replay must match.** Running a machine over a session's log returns the
   same actions the live run logged, compared with `digest`. A package is not
   done until this holds for its machine.
5. **No wallet addresses.** A trader is an opaque id: the first 16 hex
   characters of SHA-256 over a secret salt and the address. The salt is kept
   out of the repo and the log.
6. **No floating point in a body, at any depth.** A count is an integer. A
   price or a size is a decimal string in the market's own unit or in lots. Two
   languages print a float differently, and the bytes must match. Both
   implementations refuse a number that is not a whole number.
7. **Canonical form:** keys sorted by code point, no spaces, text outside ASCII
   written as it is and not escaped, no control characters inside text.

### Bodies

| Type | Source | Body |
| --- | --- | --- |
| `clock.tick` | `timer` | `{}`. Once a second while live. |
| `forecast.run` | `feed` | `model`, `run` (the run's nominal time, ISO 8601), `path`, `sha256`: where the fetched run was saved |
| `obs.hour` | `feed` | `market`, `hour` (the hour it covers, ISO 8601), `path`, `sha256`: an hour of observed weather at a cell |
| `record.day` | `feed` | `record` (`fast`, `era5` or `station`), `market`, `date`, `path`, `sha256` |
| `price.file` | `pricing` | `issue`, `rows`, `path`, `sha256`: a new `fair_values.json` |
| `chain.slot` | `chain` | `slot`, `bundles` (true if this slot's leader takes Jito bundles) |
| `chain.fill` | `chain` | `market`, `tenor`, `side` (`buy` or `sell`, the trader's), `lots`, `price`, `trader`, `slot`, `sequence` (the price update it filled against), `priority` (true if it rode a house bundle) |
| `chain.update_landed` | `chain` | `sequence`, `slot` |
| `chain.update_failed` | `chain` | `sequence`, `market`, `reason` |
| `paper.fill` | `demo` | as `chain.fill` without `slot` and `priority`: a simulated trade from the hosted demo |
| `action.publish_update` | `maker` | `sequence`, `issue`, `markets` (a list, or `all`), `bundle` (true to send as a Jito bundle), `tip_lamports` |
| `action.hedge` | `maker` | `venue`, `contract`, `side`, `size`, `reason` |
| `action.pause_market` | `maker` | `market`, `reason` |
| `action.resume_market` | `maker` | `market` |

A new event type is a contract change. Add it to `EVENT_TYPES` and this table
in the same commit, with Ben's approval.

## 3. Contract two: the program interface

The Solana program does not exist. This is what the off-chain packages may
assume about it, and what the program package must provide.

`docs/collateral_and_makers_spec.md`, approved by Ben on 11 November 2026, adds
to this contract: collateral, margin, liquidation, a funding index, an
insurance fund and makers other than the house. Its section 5 lists the state
and the instructions it changes. Until its packages are built, the tables
below are what exists.

### State, per market and tenor

| Field | Meaning |
| --- | --- |
| `fair`, `half_spread`, `slope` | published by the house; the program computes none of them |
| `convex_inventory`, `slot_cap`, `surge`, `max_inventory`, `floor` | the fill rule's settings |
| `sequence`, `updated_slot` | which update is in force and when it landed |
| `release_slot`, `release_window_slots`, `stale_after_slots` | when the next forecast release is due, and when a price is stale |
| `inventory` | the house's position, in lots, signed from the house's side |
| `slot`, `slot_flow`, `slot_exposure` | the slot accumulators, reset when the slot changes |
| `open_long`, `open_short` | open interest, for the skew term of funding |
| `paused` | no trade that adds to the house's exposure fills |

### Instructions

| Instruction | Who | What it does |
| --- | --- | --- |
| `publish_update(sequence, entries)` | the house key | sets `fair`, `half_spread`, `slope` and the release fields for each entry. `sequence` must be exactly one more than the last. |
| `trade(market, tenor, side, lots, limit_price, expected_sequence)` | anyone | fills by the rule in `wat/impact.py`, up to the limits. Fails if the average price is worse than `limit_price`, or if `expected_sequence` is given and is not the sequence in force. Emits a fill. |
| `apply_funding(market, tenor)` | anyone, once a day | pays the roll, premium and skew terms between longs, shorts and the house |
| `set_paused(market, paused)` | the house key | |

### Arithmetic

- **Fixed point.** Prices are signed 64-bit integers in millionths of the
  market's unit. Lots are in thousandths. No floating point on chain.
- **The fill rule needs only add, multiply, divide and a cube.** The square
  root and logarithm in the quoting rule stay off chain, inside `half_spread`
  and `slope`.
- **A market with a floor holds its curve at the floor** (changed on 27
  November 2026, with Ben's approval; `docs/formal_verification.md`, section
  2.1). The reservation price is the larger of the floor and the fair value
  less the shade, and a fill pays the mean of that, so no fill is below the
  floor. `wat/impact.py` finds where the curve meets the floor with a square
  root. The program finds the last thousandth of a lot above the floor by
  halving the stretch, at most 24 times, and takes no square root.
- **Conformance.** `python -m wat snapshot` writes `fill_cases.json`: trades of
  several sizes, sides and inventories with the price `wat/impact.py` gives.
  The program must match every case to within two millionths of the unit, and
  must match `filled` and `refused` exactly.
- **Release and staleness widening** multiply `half_spread` as
  `release_widening` and `staleness_widening` in `wat/quoting.py` define them,
  with time measured in slots.

### What a trade outside a house bundle sees

Defined in `docs/execution_design.md`, section 4. The program enforces it. The
maker's job is only to publish on time.

## 4. Determinism: where the edges are

Everything that is not deterministic sits in an adapter that turns the outside
world into events, or events into outside actions. Adapters hold no logic.

| Adapter | Reads | Writes |
| --- | --- | --- |
| Feed | Open-Meteo, NCEI, NOAA | `forecast.run`, `record.day` |
| Pricing | the `wat fair --live` step | `price.file` |
| Chain reader | an RPC node | `chain.slot`, `chain.fill`, `chain.update_landed`, `chain.update_failed` |
| Timer | the system clock | `clock.tick` |
| Executor | `action.*` events | transactions and bundles. Never runs in replay. |
| Demo | the hosted page | `paper.fill` |

Inside the edges are three machines, as the article has them:

1. **State.** Folds events into the picture: the latest price file, inventory
   and open interest by market, the slot, which update is in force, which is
   pending.
2. **Pricing.** From the state, the curve the house wants on chain. This wraps
   existing code and adds nothing new.
3. **Reconciler.** Compares the wanted curve with what is on chain, counting
   updates sent and not yet landed, and returns actions.

## 4a. Pricing between oracle updates

The house's own fair value should move whenever it learns something, not only
when it publishes. Three things arrive between scheduled updates:

- **A new run from any model.** Four models, each two to eight times a day, at
  different hours. That is a fresh input roughly every hour or two, not four
  times a day.
- **An hour of observed weather** (`obs.hour`). For the 24 hour and 3 day
  tenors this matters most: once twelve hours of a day are observed, half of
  that day's value is known, and the range should narrow by the hour.
- **A settlement day being published** (`record.day`).

So the pricing step runs on every one of these, and the maker holds two
numbers per market and tenor: its **internal fair value**, always current, and
the **published fair value** on chain.

What the gap between them is, and is not:

- **On the house's own venue it is exposure, not profit.** The house is the one
  quoting the published price. If its internal value has moved and the chain
  has not, anyone who sees the same input can trade against the stale quote.
  The reconciler therefore publishes when the gap passes a threshold (a share
  of the half spread), and widens or pauses when it cannot publish in time.
- **It is an edge wherever the house is a taker.** In a listed market such as
  CME or ICE wind, or any venue where someone else is quoting, a fair value
  that is fresher than theirs is worth trading on. That is the hedge and the
  proprietary side of the house, and it is where the continuous model earns.
- **A model produces nothing new between inputs.** Running it more often than
  its inputs change gives the same answer. The work is in taking each input
  the minute it arrives.

The reconciler's publish rule is a setting, tuned in the simulator (package 5):
publish when `|internal - published|` exceeds `publish_threshold` half spreads,
or every `publish_every` seconds, whichever comes first.

## 5. Work packages

One session, one branch, one pull request per package. A package touches only
its own files. Shared files (`wat/events.py`, `configs/markets.yaml`,
`wat/cli.py`, `maker/Cargo.toml`, `README.md`, `CLAUDE.md`) are changed only by
package 0 and by the integration session in package 9, which merges one pull
request at a time.

### Layout

The maker is one Cargo workspace in `maker/`, with one crate per package, on the
toolchain `aomi-app/` already pins (1.93.0). One thread, no async. Outside
crates only for what carries no logic of ours: `serde`, `serde_json`, `sha2`,
and for the network adapters a TLS and a websocket framing crate. A machine
crate depends on `maker-log` and `whether-fill` and nothing that does I/O.

The Python side keeps the model (`wat fair`), writes `price.file` events with
`wat/events.py`, and does offline analysis of logs.

| # | Package | Branch | Owns | Done when |
| --- | --- | --- | --- | --- |
| 0 | Workspace, log crate and fill crate | `claude/maker-log` | `maker/Cargo.toml`, `maker/maker-log/`, `maker/whether-fill/` | the workspace builds; `maker-log` passes every check in `tests/fixtures/events/`; `whether-fill` is `aomi-app/src/fill.rs` moved into a crate that `aomi-app` then depends on, passing `fill_cases.json`; `aomi-app` compiles and its tests pass |
| 1 | State machine | `claude/maker-state` | `maker/maker-state/` | replays a fixed log to the same state digest; handles every event type; a pending update that fails is no longer pending |
| 2 | Pricing machine | `claude/maker-pricing` | `maker/maker-pricing/` | from a state and a price file, returns `half_spread` and `slope` per row equal to what `wat/impact.py` gives, checked on cases written by `python -m wat snapshot` |
| 3 | Reconciler | `claude/maker-reconcile` | `maker/maker-reconcile/` | publishes once per new price file; does not resend while an update is pending; resends after a failure; pauses a market after repeated failures; replay matches the logged actions |
| 4 | Adapters and the run loop | `claude/maker-run` | `maker/maker-run/` | one thread, no async; a live session with the chain adapter stubbed writes a log that replays to the same digest; survives a feed outage |
| 5 | Simulator | `claude/maker-sim` | `maker/maker-sim/` | takes a log and a seed; adds traders who are uninformed, or informed by a forecast release some minutes early; same seed and log give the same result; reports house profit by market |
| 6 | Markout report | `claude/maker-markout` | `wat/markout.py`, its tests (Python: offline analysis) | for each fill, fair value 1, 6 and 24 hours later against the fill price, split by time to the next release; works on `paper.fill` and `chain.fill` |
| 7 | Skew shape | `claude/skew-shape` | `wat/skew.py`, its tests (Python: offline analysis) | compares the current shade (linear, convex, hard stop) with the article's `spread * x / (1 - x)` in the swarm table; a recommendation with numbers, no change to `wat/impact.py` |
| 8 | Solana program | `claude/program` | `program/` | builds; passes every case in `fill_cases.json`; slot accumulators reset; sequence check holds; runs on a local validator only |
| 9 | Integration | `claude/maker-integrate` | the shared files | merges 1 to 7 in order, wires `maker run` and `maker replay`, both test suites pass |

| 10 | Nowcast | `claude/nowcast` | `wat/nowcast.py`, its tests (Python, in the model) | for the 1D and 3D tenors, updates the distribution as hours are observed: with h hours of a day in, the day's value is the observed part plus a forecast of the rest; the range narrows monotonically in a test on history; skill against the morning forecast is reported by hour of day |
| 11 | Model tournament | `claude/tournament` | `wat/tournament.py`, its tests (Python) | every pair of model versions meets over a past period: one quotes as the house, the other trades against it when its own fair value is outside the quote, and trades settle on the real record. Reports profit for each pair both ways round, with an interval from a block bootstrap, on the held-out period only |

**Package 0 goes first and alone.** It is the first Rust in this repository to
meet a compiler: `aomi-app/` was written without one. Expect it to find and fix
compile errors there. Until it is merged, no other Rust package has a workspace
to build in.

After package 0: packages 1, 2, 5 and 8 can start at once. Packages 6, 7, 10
and 11 are Python and need nothing but the model, so they can start today. Package 3 needs 1 and 2. Package 4 needs 1 to 3.

The hosted demo is the M4 session's job under `docs/HOSTING_PLAN.md`. One
addition for it: write a `price.file` event for every price file it serves and
a `paper.fill` event for every simulated trade, to one log per day, using
`wat/events.py`. That log is the first capture.

## 6. Rules for every package

- **Nothing is sent on any chain.** Package 8 runs on a local validator. The
  executor adapter in package 4 is built against a stub and has no key.
- **No secrets in the repo, a log or a chat.** The trader-id salt and any key
  come from the environment and are never printed.
- **Production code only,** each change with a test. `python -m pytest -q` and
  `cargo test --locked` in `maker/` both pass before a commit. Commit as Ben.
  Push only when asked.
- **A Rust package is not done on a machine without a compiler.** Say so if the
  session cannot build, and do not hand it over as finished.
- **No new data source and no paid plan** without Ben's approval.
- **Each pull request says** what it adds, which contract sections it relies
  on, and anything it found that the contract does not cover.

## 7. What code cannot speed up

- **Captures.** A week of replayable history takes a week to collect. The
  model tournament (package 11) is the exception: it runs on the forecast
  archive already on disk, so the model versions can be ranked against each
  other before there is any live flow.
- **Reconciling the simulator with real flow.** There is no real flow until
  there are users, or at least a testnet with other traders on it.
- **Tuning.** The quoting settings are tuned against a simulator that has been
  reconciled, so they wait on the two points above.
- **Real money.** That needs an audit of the program and an answer on
  licensing.

## 8. Decisions

All made by Ben on 10 November 2026. Nothing is open, and the work packages may
start, package 0 first.

- **The machines are written in Rust,** from the start.
- **Sections 2 and 3 are approved:** the event log and the program interface.
  A change to either still needs Ben's approval.
- **Fixed point:** prices in millionths of the market's unit, lots in
  thousandths.
- **The demo records visitors' simulated trades** as `paper.fill` events, and
  says so on the page.
