# The zk-TEE: quoting keys proved to come from an approved enclave, checked on chain

Version 0.2, 26 November 2026. The epoch proof is built and tested on a local SVM (section 8);
nothing of it is deployed. The proof per RFQ is not built (section 6). It extends the quoting key
of `docs/collateral_and_makers_spec.md`, section 21, and the TEE of `docs/desk_track.md`,
section 5.

Everything here runs on Solana devnet with test tokens that are worth nothing. There is no
TEE on the devnet test: its attestation is simulated, and every screen and file that shows
one says so.

## 1. Ben's decisions of 26 November 2026

Ben asked for the TEE to become a zk-TEE: the enclave's attestation and the risk bounds it
obeys proved in zero knowledge, and the proof checked on Solana. He chose:

- **The proving stack of the Privacy Rings.** "Yes, the rings' stack": circuits in gnark
  beside the rings' circuits (`rings/prover/circuits`), proved by our own prover, verified on
  chain by `groth16-solana`, as the ring program verifies its proofs. No zkVM.
- **A simulated attestation on devnet**, labelled as such: an attestation signed by a test key
  Ben makes, in place of Intel's or AMD's. A real TDX or SEV-SNP machine replaces it later,
  with the same chain check.
- **On chain.** "Approve, on chain": an attested quoter, registered only with a valid proof,
  with an expiry and committed risk bounds that the program also checks. This changes
  contract two of `docs/maker_stack_spec.md` by adding to it, as section 21 did. Nothing that
  is there changes.
- **An epoch proof first, then one per RFQ.** "Epoch plus per-RFQ". Section 6 says why the
  second needs an instruction the program does not have yet.

## 2. What a TEE alone gives, and what the proof adds

A TEE's attestation is a statement signed by the hardware: this measurement (the hash of the
code that booted) is running, and it holds this public key. Section 21's quoting key let a desk
keep that key inside its TEE, where it can quote and cannot move money. But the chain could not
tell a key made inside an approved enclave from any other: the desk, or the platform, read the
attestation off chain and trusted the result.

The proof moves that check onto the chain, and keeps private what need not be public:

| | A TEE alone | With the proof |
| --- | --- | --- |
| That the quoting key was made inside an approved build | read off chain, trusted | checked by the program before the key may quote |
| Which build, exactly | shown in full to whoever checks | only that it is one of the builds the platform approved |
| The attestation itself, and its certificates | handed to whoever checks | never leaves the desk |
| The risk bounds the build enforces | promised | committed in the attestation, proved within the platform's caps, and checked again by the program on each publish |
| How long the key may quote | until the maker removes it | until an expiry the proof commits to: then the key stops |

**What it does not remove.** The proof shows that an attestation is signed by the attester
the platform names. Today that attester is a test key; on real hardware it is Intel's or AMD's
root, and trusting it is trusting the vendor. A side channel that steals the enclave's key
lets a thief quote within the committed bounds until the expiry or until the maker removes the
key, and no further: the bounds and the expiry are checked by the program, not by the enclave.
The model's weights and inputs were never on chain and are not here either.

## 3. The epoch proof

One proof for each session of a desk's enclave: when it starts, and again whenever its model,
its bounds or its key change, and at least once each epoch.

**Public inputs**, each a BN254 field element (a 32-byte value is split in two):

| Input | What it is |
| --- | --- |
| `maker` | the maker the key quotes for |
| `quoter` | the session key the enclave made, which will sign its updates |
| `bounds` | the risk bounds the build enforces, which the program checks on every update the key publishes: how far one update may move a market's fair value, in thousandths of its half spread before; the least share of its half spread before that it keeps; and the longest staleness, in slots, an update may give its price |
| `caps` | the platform's caps on those bounds, from its attestation settings on chain |
| `expires_slot` | the last slot the key may quote at |
| `nonce` | the quoter account's nonce, which moves on with each registration, so a proof is used once |
| `builds_root` | the Merkle root of the builds the platform approved, from its settings |
| `attester` | the attester's public key, from the platform's settings |

**Private witness:** the attestation (its measurement, its report data and its time), the
attester's signature over it, and the measurement's path in the approved builds' tree.

**The circuit proves:**

1. The attester's signature over the attestation is valid. On devnet the simulated attester
   signs with EdDSA on BN254's twisted Edwards curve, which gnark checks natively in a few
   thousand constraints. Intel's and AMD's chains are ECDSA on P-256 and P-384, checked in
   gnark's emulated arithmetic: far more constraints, a longer proof, the same public inputs.
2. The attestation's report data is the Poseidon hash of `maker`, `quoter`, `bounds`,
   `expires_slot` and `nonce`. So the enclave itself bound its key to exactly these bounds and
   this expiry, and nothing else could be registered with its attestation.
3. The measurement is a leaf of `builds_root`.
4. Each bound is within its cap.

## 4. On chain

### 4.1 State

- **Attestation settings**, one account for the platform at `["attest"]`: the verifying key's
  version, `builds_root`, `attester`, the caps, the longest an epoch may run in slots, and
  whether every maker's quoting key must be attested. Set by the platform's key alone.
- **The quoter account of section 21 grows** for a maker that registers an attested key: the
  committed bounds, `expires_slot`, the build root it was proved against, and the nonce. A
  quoter account of section 21's 72 bytes is still read as it was, with no bounds and no expiry.

### 4.2 Instructions

| Name | Signed by | What it checks |
| --- | --- | --- |
| `SetAttestation` | the platform's key | the caps and the epoch limit are in range; it records the settings |
| `RegisterAttestedQuoter` (proof, bounds, expiry) | the maker's key | the proof against the verifying key with the public inputs the program puts together itself, from the settings, the maker, the account's nonce and the instruction; the expiry is after now and within the epoch limit. Then it records the key, the bounds and the expiry and moves the nonce on |
| `PublishQuoted`, `SetPausedQuoted` (section 21) | the quoting key | as now, and for an attested key: the slot is not past its expiry, and each market's settings and curve keep within the bounds |

While the platform requires attestation, `SetQuoter` without a proof is refused for every
maker. The house's own key, which is the house's and not a quoting key, is not affected.

The verifying key is compiled into the program, as the ring program compiles its own
(`rings/program/src/verifying_keys`). A new circuit is a new verifying key and an upgrade of the
program, which Ben deploys.

### 4.3 What expiry does

A key past its expiry can publish nothing. The maker's curve then ages, and past its staleness
limit the program stops it adding exposure, as for any maker that stops publishing. The enclave
registers a fresh proof before its expiry to quote on.

## 5. Off chain

| Part | What it does |
| --- | --- |
| `zk-tee` circuit | gnark, in `rings/prover/circuits/attest`, beside the rings' circuits |
| the prover | our own, as for the rings: the circuit's proving key on the host, a proof in seconds |
| `zktee` | `rings/prover/circuits/cmd/zktee`: the simulated attester's key (`keygen`), the approved builds' tree (`builds`), the simulated enclave's attestation of a build and a quoting key bound to the bounds, the expiry and the nonce (`attest`), and the circuit's witness (`witness`). Every attestation it writes says it is simulated |
| the prover | `whether-perps-attest-prove`, beside the rings' set-up: the proof for a witness, as the program takes it |
| `perps-desk attest-terms`, `attest` | the nonce and the platform's caps an attestation must keep to; then `RegisterAttestedQuoter`, signed by the maker's key |
| `perps-setup attestation` | the platform's settings, from `zktee`'s builds and attester files |
| the makers page | each maker's key: plain, or attested (simulated on devnet) with its expiry and bounds |

The proving key and the verifying key come from a set-up we run, as the rings' devnet keys do.
A set-up that one party runs is insecure for real money: anyone holding its toxic waste could
forge proofs. It is good for devnet only, and the files say so.

## 6. The proof per RFQ

Ben chose a proof per RFQ as well: for a large trade negotiated off the curve, such as a block
an energy firm or an insurer asks a price for, a proof that the exact trade keeps within what
the attested build committed to.

**What the program has today.** Every trade fills against a maker's public curve. There is no
negotiated block trade, so there is nothing yet to attach a per-trade proof to. A block-trade
instruction (a maker's attested key signs a price for a size, for one trader, valid until a
slot, and the trader takes it) is a further change to contract two, and comes to Ben for
approval when its design is written.

**What a per-RFQ proof would prove, and what the program checks itself.** The maker's
inventory, its pool and what it must hold are public on chain, so the program checks a block
trade's solvency and exposure limits itself, with no proof. What only a proof can show without
revealing it is how the price was made: that it was computed by the attested build from a
weather feed signed by its source, fresh within a limit, and lies within the band the build
committed to around its own published curve. That keeps a licensed feed's values off the chain.

## 7. Work, in order

1. The circuit and its tests, with the simulated attester (gnark, Go tests).
2. The set-up for devnet and the prover's call for this circuit.
3. The program: the settings account, the grown quoter account, the two instructions, the
   publish checks, and SVM tests that a valid proof registers a key, and that a proof replayed,
   for other bounds, for another maker, past its expiry or from an unapproved build is refused.
   Its compute cost is measured on the SVM and written here.
4. `zktee`, the prover's command, `perps-desk attest`, the relayer and the makers page.
5. Ben's steps: a simulated attester's key, the platform's settings, the program upgrade, a
   desk's first attested key.
6. The block-trade design, for Ben's approval, then the per-RFQ circuit.

## 8. What is built, and what it measured

On `claude/zk-tee`, 26 November 2026:

| Part | Where | Tests |
| --- | --- | --- |
| The epoch circuit | `rings/prover/circuits/attest` | a valid attestation proves; another maker, a bound past its cap, an unapproved build, a wrong path, another nonce and another expiry are each refused |
| `zktee` | `rings/prover/circuits/cmd/zktee` | its four commands make a witness the circuit accepts, and refuse an unapproved build |
| The prover | `rings/prover/src/bin/attest.rs` | the fixture's two proofs, `program/collateral-tests/tests/fixtures/make-attest.sh` |
| The program | `program/collateral/src/attest.rs`, instructions 36 and 37 | on the SVM with the real proofs: registration, a replay, a proof for other bounds or another key, a key's bounds on each update, its expiry, pausing past it, registering again, a plain key refused while attestation is required, and the deployed build refusing every proof for want of a key |
| The client and the tools | `program/services`: `Program::set_attestation`, `register_attested_quoter`, `perps-desk attest-terms` and `attest`, `perps-setup attestation` | what they send is what the program reads |
| The makers page | `site/perps/makers` | an attested key is shown with its expiry and said to be simulated |

**Measured.** The circuit has 16,696 constraints and one public input, and carries no commitment.
A proof takes about 0.3 seconds on the Mac mini. `RegisterAttestedQuoter` used 111,462 compute
units on the SVM, under a transaction's default 200,000, so it needs no compute budget of its own.
The deployed program grows from 302 KB to 322 KB with the verifier.

**Three builds of the program.** With no key it refuses every proof: that is what the services run
and what devnet runs until Ben's set-up has made a key. With `devnet-attest`, the key of that
set-up, which `build-sbf.sh` uses once `program/collateral/src/verifying_keys/attest_devnet.rs`
is there. With `insecure-test-setup`, the key from a fixed public seed, which anyone can forge
proofs for: `build-sbf.sh` builds it apart into `target/deploy/test` for the SVM tests alone, and
it is never the program that is deployed.

## 9. What Ben does

Each step is one command, run from the `ring-collateral` worktree on the Mac
(`/Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/ring-collateral`) unless it says
otherwise, and given again when it is run. `zktee` is `rings/prover/circuits/zktee.sh`, which
builds and runs it with the gnark bridge in a modfile of its own.

1. The rings' prover and its set-up command, once:
   `cd rings && cargo build --release -p whether-perps-ring-prover`
2. The simulated attester's key, kept with the other devnet keys, and its public key beside it:
   `rings/prover/circuits/zktee.sh keygen --out ~/whether-perps-devnet/attester.key`
3. The approved builds. On devnet the measurement of a build is its commit, since no hardware
   measures it: `rings/prover/circuits/zktee.sh builds --out ~/whether-perps-devnet/builds.json
   $(git rev-parse HEAD)`
4. The circuit's set-up for devnet, without `--insecure-test-keys`. It writes the proving key into
   `~/whether-perps-devnet/attest-keys` and the verifying key into the program:
   `rings/target/release/whether-perps-ring-prover-setup attest ~/whether-perps-devnet/attest-keys
   --rust-vk program/collateral/src/verifying_keys/attest_devnet.rs`
   The verifying key is public and is committed. The proving key stays on the Mac.
5. The commit of that file, then the perps deploy, which builds the program with that key
   (`build-sbf.sh` takes `devnet-attest` once the file is there) and tests it.
6. The program's account grown, since the build is about 15 KB larger than the program on
   devnet (306,856 bytes on 26 November), and the program upgraded as in
   `docs/perps_devnet.md`, section 13.3, with a new buffer key:
   `solana program extend GN3YKk9sNYd1syzAoV56oEioDB2kPxgeQDdLDB8W5b1L 20480 --keypair
   ~/whether-perps-devnet/deployer.json --url devnet`
7. The platform's settings, signed by the platform's key: caps of two half spreads a jump, half
   a spread kept, eight hours' staleness, and an epoch of a day at most (216,000 slots):
   `perps-setup attestation --builds ~/whether-perps-devnet/builds.json --attester
   ~/whether-perps-devnet/attester.key.pub.json --caps 2000,500,72000 --epoch-slots 216000`
8. For a desk: `perps-desk attest-terms --maker MAKER` for its nonce, then the simulated
   enclave's `zktee attest` and `zktee witness`, `whether-perps-attest-prove` with
   `WHETHER_RING_KEYS=~/whether-perps-devnet/attest-keys`, and `perps-desk attest`, signed by the
   maker's key.

A set-up that one party runs is fit for devnet only: whoever ran it could forge proofs. A real
deployment needs a multi-party ceremony, which is not built.
