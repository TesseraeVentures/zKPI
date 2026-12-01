# The house maker

Events in, a deterministic state machine, actions out, every step logged and
replayable. The contracts and the work packages are in `docs/maker_stack_spec.md`, and
what was built against them in `docs/maker_build_notes.md`.

Nothing here sends anything on any chain, and there is no key here. The chain is stubbed
inside `maker run`, or, with a link, reached through a separate process that holds the
house's key.

## Crates

| Crate | What it is |
| --- | --- |
| `maker-log` | the event log: canonical JSON Lines, replay, digest. The Rust side of `wat/events.py` |
| `whether-fill` | the house fill rule of `wat/impact.py`, shared with `aomi-app` |
| `maker-state` | folds events into what the maker knows |
| `maker-pricing` | from the state, the curve the house wants on chain |
| `maker-reconcile` | wanted against published: publish, resend, pause, resume. Also `Maker`, the three as one machine |
| `maker-run` | adapters and the run loop: timer, inbox, the chain stubbed or linked, HTTP for simulated trades |
| `maker-sim` | the maker rerun over a capture with seeded traders, and with the collateral rules when asked |
| `maker-cli` | the `maker` binary: `run`, `replay`, `sim`, `tune`, `margins` and `guard` |

A machine crate depends on `maker-log` and `whether-fill` and nothing that does I/O.
Outside crates are `serde`, `serde_json`, `sha2` and `libm`.

## Run it

```sh
cd maker
cargo test --locked                    # every crate
cargo build --release -p maker-cli     # target/release/maker
```

The live loop needs the pricing step's log folder (`python -m wat publish --log DIR`):

```sh
WHETHER_TRADER_SALT=<16 or more characters> target/release/maker run \
  --dir state/maker --inbox state/events --public state/public \
  --site ../site --listen 127.0.0.1:8765
```

`--site` serves the page itself, so the whole demo runs from one process with no web
server: open http://127.0.0.1:8765.

```sh
target/release/maker replay --dir state/maker --inbox state/events
target/release/maker sim --synthetic state/public/fair_values.json --days 7 --leads 0,60,300,900
```

`replay` exits 0 when what the machines decide over the log is what the log holds.

With a real chain in place of the stub, the maker still sends nothing itself:

```sh
target/release/maker run --dir state/maker --inbox state/events --public state/public \
  --chain-outbox state/outbox --chain-inbox state/chain --network solana-devnet
```

It leaves each update and each pause as a numbered file in the outbox, in the order it
decided them. A separate process holds the house's key: `perps-link` in `program/services`,
for the perps program with collateral. It
sends them, and writes the chain's slots, its answers and its fills into a log in the
chain inbox, as `chain.slot`, `chain.update_landed`, `chain.update_failed` and
`chain.fill`. The maker relays that log into its own as it relays the pricing step's, so a
replay sees what the live run saw. The stub stays as the maker's picture of the chain for
`venue.json`, and the simulated trade calls are closed. `maker-run/src/link.rs` has the
outbox's format. The test instance for Solana devnet runs this way (`docs/perps_devnet.md`).
The first ring had a link of its own, `whether-chain-link`, which is on `claude/devnet` with
the rest of that ring.

`tune` is the simulator at every point of a grid of settings, with the traders held the
same, on every core:

```sh
target/release/maker tune --synthetic state/public/fair_values.json \
  --grid 'guard_secs=0,900;guard_widen=4;min_half_spread_moves=0.25,0.4' \
  --leads 0,300 --seeds 3 --out state/tune
```

A name in the grid is a quoting setting of the price file or one of the maker's settings
below. `docs/maker_tuning.md` has what the first sweeps found.

`sim --collateral on` holds every simulated position to the collateral rules of
`docs/collateral_and_makers_spec.md`: margin, the mark, funding, liquidation, the house's
pool, the insurance fund and the taker fee. It calls the rules in `program/core`, the same
ones the Solana program calls. `margins` is that at every point of a grid of their
numbers, over a captured log or a synthetic capture:

```sh
target/release/maker margins --dir state/maker --inbox state/events \
  --collateral k_init=8,k_maint=4 --grid 'funding_with_roll=0,1;fee=0,0.02' \
  --seeds 2 --out state/margins
```

`maker help` lists the numbers a grid may name. Section 13 of that document has what the
first grids found.

`guard` reads the arrivals the watcher has logged (`forecast_runs.json`, kept by
`python -m wat runs`) and makes a guard window for each forecast run: from a margin before
the shortest wait seen to a margin after the longest. It prints the windows and the
settings file that turns them on. With a price file it also reruns the simulator with runs
arriving at the times seen, and sets the forms of the guard side by side:

```sh
target/release/maker guard --runs state/events/forecast_runs.json
target/release/maker guard --runs state/events/forecast_runs.json \
  --synthetic state/public/fair_values.json --seeds 8 --out state/guard
```

## Settings

`settings.json` beside the log, or `--settings FILE`. A name it does not know is
refused. A replay must use the settings the run used.

| Setting | Default | Meaning |
| --- | --- | --- |
| `publish_threshold` | 0 | publish when fair has moved more than this, in thousandths of a half spread |
| `publish_every_secs` | 21600 | publish a newer file this long after the last update landed anyway |
| `pending_timeout_secs` | 60 | resend an update with no answer |
| `retry_after_secs` | 5 | wait after a failed update |
| `max_failures` | 2 | failed updates in a row before a market is paused |
| `probe_after_secs` | 600 | how long a market paused for failures is left out of updates |
| `pause_after_secs` | 64800 | pause every market with no price file for this long |
| `tip_lamports` | 10000 | the tip when an update goes as a bundle |
| `loss_limit` | 100000 | daily loss that pauses a market, in thousandths of a lot times one daily move. `null` is off |
| `release_minutes_utc` | 0, 360, 720, 1080 | scheduled forecast releases |
| `release_window_secs` | 1800 | how long the spread stays widened after a release |
| `stale_after_secs` | 28800 | how long a published price stays fresh |
| `guard_secs` | 0 | how long before a scheduled release the house widens its own half spread. 0 is off |
| `guard_widen` | 1 | the guard's factor on the half spread. 1 turns every form of the guard off |
| `guard_windows` | none | the forecast runs the house expects: for each, `model`, `run_hour` (UTC), and `opens_after_mins` and `closes_after_mins`, counted from the run's start. Inside a window the half spread is wide until the feed says that run is in. `maker guard` writes them |
| `hedges` | none | rules for hedging in a listed market |

All are starting values.

## The HTTP calls

Prices and sizes are decimal strings, never floats.

- `POST /api/trade` with `client`, `market`, `tenor`, `side`, `lots`, and optionally
  `limit_price` and `expected_sequence`. A simulated trade, logged as `paper.fill`.
- `GET /api/quote?market=&tenor=&side=&lots=`. What a size would pay now.
- `GET /api/account?client=`. That id's positions.
- `GET /api/health`.

`client` is a random id the caller makes. The log holds only the first 16 hex characters
of SHA-256 over the salt and that id.
