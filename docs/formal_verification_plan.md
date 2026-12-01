# Formally verifying whether.market: a plan

Written on 27 November 2026, at Ben's request, after reading
[lean-Solana-client](https://github.com/MidTermDev/lean-Solana-client). The effort figures are
judgements, not measurements. Stage 1 has begun: what it has proved and what it has found
are in [formal_verification.md](formal_verification.md). Stages 2 to 5 are not started.

## 1. What there is to verify

| Part | Size | What it holds |
| --- | --- | --- |
| `program/core` (`whether-program-core`) | 3,710 lines | Every rule that moves money: the fill rule and curves, collateral and margin, the mark, liquidation, funding, the insurance fund, the vault's shares, the tranche fund's split. `no_std`, `forbid(unsafe_code)`, no dependencies, no generics, whole numbers only. |
| `program/collateral` (`whether-perps-collateral`) | 13,437 lines | The program on devnet (`GN3YKk9…`): instruction decoding, account checks, program addresses, token transfers. Pinocchio, three uses of `unsafe`. It calls the core for every rule. |
| `program/tranches` | 2,992 lines | The tranche fund (`2FpzBuq…`), calling the core and the vault. |
| `program/solana` | 1,984 lines | The first program, before collateral. |

The off-chain services (the relayer, the maker, the pricing) are tested and not in scope:
what they get wrong, the program refuses or the chain records.

The tests already state the most important properties, as fuzz tests over the core
(`program/core/tests/fuzz.rs`, 200,000 cases on each of three seeds): every fill keeps its
books, every change to a position balances its money, and a tranche deal never moves value
from the holders who stay. A proof turns "held on 600,000 random cases" into "holds on every
case".

## 2. What lean-Solana-client gives, and what it does not

It is a Solana node written in Lean 4 and compiled by its own compiler for a subset of
Lean. Its relevant piece is an **sBPF virtual machine in Lean** (`lib/Solana/Sbpf.lean`):
the loader, the interpreter, a translator to machine code, the memory map, the system calls,
the compute-unit meter, and the runtime's rules for accounts and for calls between programs.
It runs sBPF versions 0 to 3, programs built with Anchor, and programs that call the SPL
token programs, and it applies whole signed transactions.

- **No proofs.** Its README says so: the assurance is differential testing, each test held to
  what official Lean and Agave's runtime print, and to Agave's compute units. The code is
  ordinary Lean that the official toolchain type-checks, so proofs could be added beside it.
- **Young.** About 18,200 lines of Lean and its tests, three stars, MIT licence, x86-64 Linux
  only. Its sBPF machine is checked against Agave, not proved equal to it.
- **Its sibling proves programs, not ours.**
  [lean-svm](https://github.com/aeyakovenko/lean-svm) compiles programs written in Lean to
  sBPF, with proofs about them. Ours are Rust, and rewriting them in Lean is not proposed. It
  was two days old when read on 27 November 2026, from its README and file list only, and
  calls itself educational and unaudited. It does not verify Rust, so it does nothing for
  stage 1. It is a reference for three later things: how to state our theorems in Lean in
  stage 2 (its lending example proves that a healthy position cannot be liquidated, its
  vault that a transfer conserves, and its arithmetic file proves a multiply-then-divide and
  a whole-number square root); a model of accounts and of calls to the token programs with
  proofs about them, which is the hard part of stages 4 and 5; and a list of the usual
  account-check mistakes to hold the collateral program to.

So it can serve the plan in two ways: as an independent second runtime for our compiled
programs (stage 3), and, much later, as the formal meaning of sBPF that a proof about the
compiled bytecode would be stated against (stage 5).

### 2.1 Could the ring program be rewritten in Lean? (30 November 2026)

Ben asked on 30 November 2026 whether the Privacy Rings system could be refactored into
lean-svm. Both repositories were read again that day, from their files and commits, and
nothing of theirs was run.

Only one part of the ring is a program a Lean compiler could take: the ring program,
`rings/program`, 4,215 lines of Rust on Pinocchio. Helius's pool program is theirs. The ten
circuits are gnark and are not programs on the chain. The wallet, the service and the client
code run off chain and in a browser.

What lean-svm was that day:

- Five days old, 27 commits by one author, and its own first line says it is for education
  and research and is not audited for production use.
- It compiles a subset of Lean: whole numbers of fixed width, flat structures, enumerations
  and tail recursion. There is no heap and no array or byte-string value. Buffers are on the
  stack at a size fixed when compiled.
- It gives a program nine system calls: three for logging, three for memory, SHA-256, the
  clock, and a signed call into another program. It has no pairing call, no Poseidon call,
  no call that derives a program address, and no return data. I searched its code for the
  pairing call's name and for the address call's name and found neither.
- It writes sBPF version 3 only. Whether devnet, a local validator and Helius's tooling load
  a version 3 program was not checked.
- Its proofs are about single instructions and single compiler passes. There is no proof
  that the compiler keeps a program's meaning, and a theorem a user proves is about a model
  written by hand and not about the bytes that run. Four miscompiles were found and fixed
  in its first five days, two of them on 30 November.

So the ring program cannot be compiled by it today. It verifies Groth16 proofs through the
pairing call and hashes with Poseidon, and lean-svm exposes neither. Adding the two calls is
small work in its compiler, perhaps ten lines each and a model beside them. The larger
costs are these:

- Ten verifying keys have nowhere to live: the compiler keeps only text in read-only data.
- The ring's instructions for Helius's pool come from Helius's Rust crates, and would be
  written out again by hand and kept in step with theirs.
- A program address would be checked by hashing with a stored bump, with no search for one.
- The compute units would be about the same, since the pairing dominates.

What a rewrite would buy is theorems about the ring program's own logic in the language it
is written in, held against a model that is not proved to be what runs. What it would cost
is Pinocchio, Helius's crates, the heap, a settled toolchain and any basis for an audit.

lean-Solana-client is the more useful of the two for the ring as it is. Its machine has the
pairing and Poseidon calls, both ways of calling another program and every sysvar, and says
it replays mainnet. It still states no theorem. It could run the compiled ring program as a
second runtime, which is stage 3 of this plan.

The plan stands: keep the Rust, prove the core through Kani and then Aeneas, and run the
bytecode on a second runtime. A small trial would settle what reading cannot: add the two
calls to lean-svm, verify one Groth16 proof in a Lean program on a local SVM, measure its
compute units against the Rust, and find out whether devnet loads the result.

That trial was run the same day, in a session of its own, and is on the branch
`claude/kind-goldberg-1dc123` under `experiments/lean-svm`, not committed and not on this
branch. By its own write-up: with 226 lines added to the compiler, a Groth16 check written
in Lean accepted a real proof of the ring's `open` circuit under the ring's own key and
refused ten invalid ones, at 92,708 compute units against the Rust's 93,358 and 3,584
bytes against 12,952. Devnet has had the feature for version 3 programs on since slot
461,808,000, and no program was deployed to try it. Its judgement of the whole ring program
is six to ten weeks, ending on an unaudited compiler, and that this plan stands.

## 3. The properties, in the order of the money they protect

- **P1. Conservation.** Each instruction moves test USDC only among the accounts it names,
  and the sum over pools, margin vaults, the insurance fund, the treasury and the traders'
  token accounts is unchanged, apart from what is paid in or out of the program.
- **P2. Books.** A fill changes the maker's inventory and the trader's position by equal and
  opposite lots; its price worsens with its size; it respects the trader's limit, the slot
  cap and the inventory limit.
- **P3. Rounding against whoever acts.** A vault deposit or withdrawal, and a tranche
  subscription or redemption, never moves value from the holders who stay.
- **P4. Liquidation.** Only below the maintenance margin; it closes the least size that
  brings the rest back to its initial margin, and never leaves a remainder below the least
  size.
- **P5. Funding.** Within its caps, and the longs and shorts of a market pay each other
  what each receives, with the fund's share apart.
- **P6. Authority.** Only the named signer moves its money; a quoting key can only publish
  and pause; only the platform admits, bars and bounds; every program address is the one
  its seeds give.
- **P7. No panic.** No input to a rule or an instruction makes the program abort: every
  overflow and every bad account is a refusal.
- **P8. Limits.** The position and daily loss limits of each market hold.

P2 to P5 and P7 are properties of the core alone. P1 needs the core and the token transfers
the program makes. P6 and P8 live in the program's account checks.

## 4. The stages

### Stage 1: bounded proofs of the core in Rust, with Kani (about two weeks)

[Kani](https://github.com/model-checking/kani) checks a Rust function over every input in a
range, not a sample of them. The three fuzz properties become Kani harnesses over the core,
with P7 checked on every rule. It runs on the code as written, in continuous integration,
and needs no new language. Its limit is that a proof holds within the bounds given, such as
positions and prices up to a size; the bounds would be set at the program's own maxima where
the solver can carry them, and stated where it cannot.

### Stage 2: unbounded proofs of the core in Lean, through Aeneas (about four to eight weeks)

[Aeneas](https://github.com/AeneasVerif/aeneas), with its front end Charon, translates safe
Rust into pure Lean 4 functions that follow the Rust code. The core is the shape it suits:
no `unsafe`, no traits of its own, no dependencies. P1 to P5 would be stated over that
translation and proved in Lean with Mathlib, for every input. The first week runs Charon on
the core to find which Rust it does not yet take (the 128-bit arithmetic and the loops are
the ones to check), and a small change to the core may be needed where it does not. This
needs someone fluent in Lean proofs; it is the stage where outside help pays most.

### Stage 3: our bytecode on a second runtime (about two to three weeks, beside stage 2)

The compiled programs, not the Rust, are what runs. lean-Solana-client's virtual machine
would run the three `.so` files on the same sequences of instructions our SVM tests send
(`program/collateral-tests`, `program/services/tests`), and the two runtimes would be held to
the same accounts after each and the same compute units. It finds what a proof about the
Rust cannot: a fault in how Pinocchio reads accounts, in alignment, or in the rules for
calls between programs, where our programs lean on the runtime. It needs a Linux x86-64
runner in continuous integration, not the host, and perhaps small additions upstream where
our programs use a system call the machine lacks.

### Stage 4: the account checks, made provable (about four to six weeks)

P6 and P8 are in the program's account checks, which read raw account memory through
Pinocchio, which is hard to prove as it is. The robust route is to move each instruction's
checks into a pure function of the core over what the accounts say (their keys, owners,
signer and writable flags, and the program addresses), which stages 1 and 2 then prove, and to
leave each handler a thin shell that reads the accounts and calls it. The instructions and
their accounts would not change, but the program would, so it is a change for Ben's
approval, with an upgrade on devnet.

### Stage 5: proofs about the bytecode itself (research, months)

A proof that the compiled bytecode of a rule refines its Lean model from stage 2, stated
against a formal meaning of sBPF such as lean-Solana-client's machine. It would close the
gap between the Rust that is proved and the bytecode that runs, but it needs that machine to
be trusted first, and tools for reasoning about bytecode that do not exist yet. It is worth
doing only for the few functions that move the most money, and only after stages 1 to 4.

## 5. What it leaves out

- The off-chain services, the models and the prices: tested, not proved. A price can be
  wrong without the venue being unsound.
- Solana's runtime and validators, the Rust compiler and the sBPF toolchain, Aeneas and the
  Lean kernel: these are what the proofs trust. Stage 3 checks the compiled bytecode against a
  second runtime, which narrows the first of them.
- Keys, deploys and the host: the operational side, which the incident playbook covers.
- An audit. Formal verification proves what was stated; an audit asks whether the right
  things were stated. They go together.

## 6. What Ben decides

1. Whether to start stage 1 now. It is the cheapest and finds the most for its cost.
2. Who writes the Lean proofs of stage 2: a session can set up the translation and state
   the theorems, and proofs at this scale go faster with someone who has done them before.
3. A Linux runner for stage 3, in continuous integration and not on the host.
4. Whether to restructure the account checks for stage 4, a change to the program.
5. An outside audit beside it, before anything but test tokens is near the program.
