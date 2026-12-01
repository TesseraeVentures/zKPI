# Weather perps inside Helius's Privacy Rings

Version 0.3, 10 November 2026. Ben's requirement of that date: the Solana program must
work inside Helius's Privacy Rings, so that institutions can trade without showing the
market who they are or what they hold.

This describes the first ring: a minimal collateral rule of the ring's own, on plain notes,
around the first perps program's `TradeRing`. It stands as built on `claude/perps-ring` and
`claude/devnet`. On `claude/ring-collateral` it is removed since 23 November 2026, and the
ring there runs the approved collateral rules from one account note per member
(`docs/collateral_and_makers_spec.md`, sections 14 to 16, and section 15.14 for the
removal). What this says of Helius's pool, of what the chain sees and of what a ring is
holds for both. Sections 3, 4 and 6, the instructions, the measurements and the devnet
instance of section 9 are the first ring's.

This says what that means for a market where the house quotes a public curve, what is
built, what the chain sees at each step, what it cost, and what is not built. Version
0.1 had only the perps program's side. Version 0.2 added the ring program around it,
built in `rings/` and passing end to end on a localnet beside Helius's pool, indexer and
prover. Version 0.3 takes in Ben's decisions of 10 November (section 10): a member
trades at their limit, and we run our own prover.
Nothing is deployed, and nothing was sent to any cluster. The facts about the pool come
from that test and from the localnet spike of 8 November in the options repository
(`docs/zk/helius-rings.md` there, pull request 102).

## 1. What a ring is

Helius's pool (SPP, Solana Privacy Protocol) keeps shielded notes in its own trees. A
ring is a program: the pool moves a note of a ring only when that program signs as the
ring's own address (`["ring_auth"]`, which only the program can sign for). So the
program's rules are the ring's rules, and its notes sit among every other note in the
pool. A member's key signs inside the pool's proof, and someone else sends the
transaction, so the transaction carries no address and no key of the member.

## 2. What can be private here, and what cannot

The house quotes a curve in its own inventory. Every fill moves that inventory, and
anyone must be able to check the next price. So:

| | Public | Private in a ring |
| --- | --- | --- |
| That a trade happened, its market and tenor | yes | |
| Its side, its size and its price | yes: the curve moves with it | |
| The margin a position posts | yes: the size times the market's margin per lot | |
| Who traded | | yes: no address, no key, no account of theirs |
| What a member holds, and at what entry | | yes: a note in the pool |
| A member's balance, their change and what a close paid them | | yes, inside the ring; entering and leaving the pool are public amounts with a hidden owner |
| The house's inventory and the open interest | yes | |

This is a public print with no name on it, and a private book of who holds what. It is
private from the market, not from the house's records or a member's own auditor, which
is what the institutions this is for need. It is not a market with hidden sizes: that
would need the house's inventory hidden too, and then nobody could check its price.

## 3. The collateral rule

The perps program holds no money, and Ben has not decided margin for it. The ring's
circuits must bind to some rule, so on 10 November 2026 Ben approved this minimal one
for the localnet. It lives in the ring only.

- One lot pays one USDC per one unit of the market's price. Nothing in the repo set this
  before.
- A member posts a fixed margin per lot when a position opens. The house sets it per
  market (`SetTerms`). The margin is the position note's own amount. Ben set no number:
  the test's 5 USDC a lot is a starting value and nothing more.
- A position opens from flat and closes whole. No adding and no partial close.
- Close pays the margin plus the profit or less the loss, rounded down, never less than
  zero. Profit comes from USDC the house shields into the ring. A loss beyond the margin
  is the house's.
- No liquidation and no funding.

## 3a. A member trades at their limit

A trade's proof is made before the perps program fills it: the pool's proof fixes the
position note, and the price is only known when the perps program runs. So the member
signs a limit price, and the position is entered at that limit. Ben decided this on 10
November 2026, on condition that the member is told plainly before they sign.

- The ring passes `TradeRing` the member's limit and the update the quote was made on.
- The whole size fills or nothing does.
- A fill worse than the limit is refused. The perps program refuses it first.
- When the house's curve fills better than the limit, the house keeps the difference.
  The member's entry is still the limit. A close works the same way at its own limit.
- A new price from the house never becomes such a difference. The fill must be on the
  update the quote was made on, or the trade fails and is quoted again.
- The limit is in the ring's instruction and the fill is in the perps program's log, so
  anyone can see what the house kept on any trade.

A venue sets the limit a small allowance past its quote, so a trade does not fail when
another trade moves the curve first. The allowance is then what the member pays for
that. What a member must be shown before signing:

> You trade at your limit price of X. If the house's price at the moment of the trade is
> better than your limit, the house keeps the difference. If it is worse, the trade does
> not happen.

No venue screen exists yet. The SDK's `limit_for` says the same in its documentation.

## 4. How a trade goes

1. A member holds USDC as a note in the ring.
2. The member asks the venue for a quote. The venue prices the whole size on the market
   as it stands, by the perps program's own fill rule, and offers a limit a small
   allowance past it.
3. The member builds the pool transaction for that limit: their USDC note in, a position
   note entered at the limit and their change out. They sign it on their device. The
   signature is checked inside the pool's proof, not on chain.
4. A relayer (the venue) sends the ring program's `Trade` with the pool's proof and the
   ring's own proof.
5. The ring program calls the perps program's `TradeRing`, signing as the ring's
   authority. It asks for the whole size at the member's limit or better, against the
   update the quote was made on, for a member who held nothing before.
6. The perps program fills by its usual rule (the curve, the slot surge, the slot cap,
   pauses, staleness), moves the market's inventory and open interest, and hands the
   fill back as return data. It opens no account and logs no key. The fill is logged as
   `ring_fill` with the market, the side, the size and the price.
7. The ring program refuses anything but the whole size at the limit or better. It then
   checks its own proof: the position note names this market, side and size and the
   limit as its entry, holds exactly the margin the terms ask, belongs to the authority,
   and pays only the member whose USDC went in.
8. The ring program hands the transaction to the pool, signing as the ring and as the
   authority. The pool's proof conserves USDC.

A close runs the same way with the trade reversed. The position note and a note of the
house pool go in, and the member's payout and the rest of the pool come out. The ring
program tells `TradeRing` what the position was, so the open interest falls by it.

## 5. What is built

**In the perps program** (`program/solana`, unchanged by this work, tested on a local
SVM in `program/tests`):

- **`SetRing`.** The house registers the one address that may trade for members it does
  not name: the ring program's authority. It can take it away again.
- **`TradeRing`.** `Trade` without a trader. The registered ring signs. The program
  opens no position account, takes the member's prior position from the ring, and
  returns the fill. It is held to every rule a public trade is. Inside a ring trade it
  costs about 9,000 compute units.

**The ring program** (`rings/program`, pinocchio, as the options spike's):

| Instruction | Who | What it does |
| --- | --- | --- |
| `Initialize` | the upgrade authority | Stores the perps program and the USDC mint, and registers the ring with the pool. |
| `SetTerms` | the house, as the perps program's config names it | Sets a market's margin per lot. |
| `Shield` | anyone | Forwards a public deposit into the ring, its owner hidden. The house funds its pool this way. |
| `Transfer` | anyone sends it | Forwards a member's own ring transaction: entering from the pool's default ring, paying, leaving. The program signs as the ring and never as the authority. |
| `Trade` | anyone sends it | Opens a position, as section 4 says. |
| `Close` | anyone sends it, only the member can prove it | Closes a position and pays it. |

**Two circuits** (`rings/prover/circuits`, gnark on Helius's gadgets, as the spike's buy
and claim):

- **Trade** binds the output notes to the trade. The position note is USDC owned by the
  authority. Its amount is the margin. Its data names the market, the tenor, the side,
  the size, the entry price (the member's limit), the member's owner hash and the
  member's close key. The change goes back to the member. Every note stays in the ring.
- **Close** opens the position's data and its close key, computes what closing at the
  member's limit owes, and sends exactly that to the member the position names. The
  rest stays in the house pool.

The market, the size and the update in both proofs' public values are checked against
the perps program's return data. The limit is the sender's, and the fill is held to it.
A proof made for one trade verifies for no other.

**The localnet test** (`rings/test/tests/perps_ring.rs`, run by `rings/run-tests.sh`)
runs the real perps program beside Helius's pool, Photon indexer and prover server:

1. The house lists a market, publishes a price of 18.5, registers the ring and sets a
   margin of 5 USDC a lot. It shields 1,000 USDC into the ring as its pool.
2. A member shields 500 USDC into the pool and enters the ring.
3. The member goes long three lots through an anonymous trade at a limit of 18.691622, a
   hundredth above the quote. The curve fills at 18.681622. The position is entered at
   the limit and posts 15 USDC.
4. The house publishes a new price of 19.7.
5. The member closes at a limit of 19.571200, a hundredth below the quote. The curve
   fills at 19.581200. The ring pays 17.638734 USDC: the margin and a profit of
   2.638734. The house pool holds 997.361266.
6. The member takes 10 USDC out to a fresh account.

Over the two trades the house kept 0.06 USDC: a hundredth on three lots, twice.

The test reads the bytes of the trade, the close and the withdrawal and finds the
member's key in none of them. It checks that the perps program owns its config and the
one market and nothing else, and that no position account exists for the member. It also
checks what is refused: terms set by anyone but the house, a forged proof, a trade or a
close sent with another limit than the member signed, a limit the curve cannot meet, a
trade on another update, a trade sent twice, a close on the wrong proof, and a trade
past its deadline.

`rings/test/tests/circuits.rs` tests the circuits with no chain. It proves a long, a
short, a price below zero, a loss, a loss of exactly the margin and a loss beyond it. It
checks that each circuit refuses a position below its margin, a position that pays
someone else, a payout one raw USDC too high, a payout from a wiped position, and a
close without the member's secret.

## 6. What the chain sees at each step

| Step | Public | Private |
| --- | --- | --- |
| The house sets a market's terms | the market, the margin per lot | |
| The house funds its pool (`Shield`) | the house's account, how much USDC, the ring | |
| A member shields USDC into the pool's default ring | the member, how much | |
| A member enters the ring (`Transfer`) | the member (their default-ring note was theirs), the ring, the relayer | how much |
| **Trade** | the relayer, the ring, the market and tenor, the side, the size, the member's limit, the fill, the update, the slot, and so the margin and what the house kept | the member, their balance, their change |
| The house publishes a price | as for any update | |
| **Close** | the relayer, the ring, the market and tenor, the position's side and size, the member's limit, the fill | the member, the entry price, the payout |
| A member takes money out (`Transfer`) | the ring, the receiving account, how much, the relayer | the member |

Three limits on that privacy:

- **The ring is the anonymity set.** Every ring transaction names the ring. With one
  member, every trade is theirs. Unlinking an entry from the trades after it needs other
  members.
- **A close can often be matched to its open.** A close shows a market, a side and a
  size. If one open position fits, its entry is known, and so is the payout. Who holds
  it stays hidden.
- **The venue sees more than the chain.** A prover server sees the witness of the
  member's pool proof for an entry, a trade and a withdrawal. Whoever builds a close's
  pool transaction sees the member's shielded address, because the payout note is made
  out to it. The member can build and prove the close themselves.

## 7. Numbers

Apple M4 Pro, 24 GB. Localnet: surfpool 1.6.0 (Light's build), Photon and Helius's
prover server from its `cli-v0.10.0` release, the shielded-pool v1.0.0 program. The keys
are insecure test keys.

**On chain** (one transaction each, Solana's v1 format):

| | Pool rail | Compute units | Bytes | Names the member |
| --- | --- | --- | --- | --- |
| `SetTerms` | | 6,363 | 328 | |
| `Shield` (no proof) | | 47,286 | 575 | |
| Enter the ring | anonymous, 1 in, 2 out | 204,223 | 966 | yes |
| **Trade** | anonymous, 1 in, 2 out | 327,307 | 1,510 | no |
| **Close** | confidential ring, 2 in, 4 out | 270,683 | 1,443 | no |
| Take 10 USDC out | anonymous, 1 in, 2 out | 207,600 | 1,141 | no |

A trade's compute moved by about 1% between runs (327,307 to 330,895): the proofs'
points and the addresses' bump searches differ. For scale, a public `Trade` is 12,000 to
25,000 units. A trade and a close are over the 1,232 bytes of a legacy transaction.

**The ring's circuits:**

| | Constraints | Proving key | Verifying key | Proof, key loaded | Proof, first use |
| --- | --- | --- | --- | --- | --- |
| Trade | 4,005 | 0.74 MB | 716 bytes | 19 ms | 80 to 120 ms |
| Close | 5,410 | 1.08 MB | 716 bytes | 26 ms | 110 to 140 ms |

Both are proven natively, by gnark through Helius's bridge. The options spike's circuits
(7,075 and 6,053 constraints) proved in a browser in 160 to 190 ms on one thread. These
two were not run in a browser.

**The pool's proofs**, by Helius's prover server (its own solve and prove times, then
the test's wall time):

| | Pool's circuit | Constraints | Pool's proof | Test's wall time |
| --- | --- | --- | --- | --- |
| Enter | anonymous, 1 in, 2 out | 82,661 | 340 ms | 850 to 1,030 ms, with the key's first load |
| Trade | anonymous, 1 in, 2 out | 82,661 | 340 ms | 360 to 410 ms |
| Close | confidential ring, 2 in, 4 out | 57,684 | 156 ms | 360 to 450 ms |
| Take out | anonymous, 1 in, 2 out | 82,661 | 345 ms | 350 to 420 ms |

The ring program is 121 KB.

## 8. What the build found

- **The pool lets a note carry data only if a signer of the transaction owns it.** This
  is a rule of the pool's own circuits. It has two consequences. `Trade` must sign as
  the authority, because the position is the authority's. And nobody can write a
  position by hand: a note that claims any size at any entry would be paid from the
  house pool at close, but writing one needs the authority's signature, and only `Trade`
  and `Close` give it. The test tries it through `Transfer` and the pool refuses it
  (errors 7009 and 7008). The house pool's safety rests on this rule of Helius's.
- **The proof comes before the fill.** The pool's proof fixes the output notes, and the
  price is only known when the perps program runs. The first version demanded the exact
  quoted fill and failed on any move. Ben chose the other way: the member trades at
  their limit (section 3a). A quote holds from slot to slot while the price is fresh, no
  release widening is running and no other trade lands in the same slot, so the
  allowance past the quote only has to cover those.
- **A close needs a key of its own.** The authority owns the position note, so the pool
  asks for no signature of the member's to spend it. The position's data therefore
  carries a close key, the hash of a secret the member chose. Only a proof that opens it
  closes the position. The house cannot close a member's position, and the member needs
  no prover server to close it. A member who loses the secret cannot close.
- **Opens do not touch the house pool. Closes do.** Each close spends one note of the
  house pool, so two closes at once on the same note conflict. The pool should be split
  into several notes.
- **The house can read every position note.** Position notes are encrypted to the
  venue's viewing key, so the house holds their openings, as a keeper would need. The
  member's identity is not in them.

From the options spike, still binding:

- **Helius must activate the ring** on its devnet and on mainnet. On a localnet rings
  activate themselves. Nothing can be shown on a public cluster before that.
- **A member cannot prove the anonymous rail on their own device.** Its circuit checks
  an Ed25519 signature that Helius's browser and phone prover does not handle. The
  member's key signs on the device, and the proof comes from a prover server.
- **Tags.** Helius's own builder tags ring notes with the owner's raw key, which names
  them. Notes here take view tags only the owner's wallet derives.
- **Plain SPL collateral enters the pool.** The pool refuses Token-2022 mints with
  extensions outside its list. USDC is fine.

## 9. What is not built

Since 13 November 2026 a test instance on Solana devnet is prepared (`docs/devnet.md` on
`claude/devnet`):
a devnet build of the program, the set-up tool, the maker's link to the chain, the ring
service and a member's wallet, all passing on a localnet. That changes four entries
below, each marked. Nothing was sent to devnet.

- **Devnet.** Prepared and not deployed. Devnet's pool has let a ring activate itself
  since 10 November 2026, so nothing is asked of Helius there. Mainnet still needs them.
- **The member's pool proof on their device.** It needs a prover server. Ben decided on
  10 November that we run our own. The ring service now does: it is sent the member's
  signed request and makes the pool's proof on Helius's prover server, run by us. The
  host's unit for that server is written and was not run on a host.
- **A ceremony for the two circuits.** The localnet's keys come from a fixed public
  seed, so anyone can forge proofs they accept. The devnet build takes keys from one
  setup Ben runs instead. That is still not a ceremony: Ben could forge a proof.
- **Real collateral rules.** No liquidation, no funding, no adding to a position, no
  partial close. A position under water stays open until its member closes it, and the
  house bears what the margin does not cover.
- **The venue's side.** Built for the test instance, in `rings/venue`: the quote, the
  relayer, the faucet and the house pool's notes. On a close the service is sent the
  position's closing secret, because it makes the proof, so the member trusts it to
  close at the limit they were shown. A member proving a close on their own device would
  end that, and is not built.
- **Proofs of chosen facts.** Ben decided against an auditor's view key, which opens
  everything a member does. A member, or the house, should instead prove a chosen fact
  and nothing more. No such proof is built, and which facts are needed is not decided
  (section 10).
- **The venue's screen.** Nothing yet shows a member the limit rule of section 3a before
  they sign. The ring service gives the page the wording, and the page is not built.
- **Wallets.** A member needs none: their wallet is a seed in the browser, and the
  relayer signs and pays for each transaction (`rings/wallet`).
- **The program's own id.** The localnet's is an id that no one holds a key for. The
  devnet build takes its id from the address of a key Ben makes.

## 10. Ben's decisions, and what is still open

**Decided on 10 November 2026.**

- **The ring may use the minimal collateral rule of section 3** on a localnet.
- **A member trades at their limit** and the house keeps any better fill, as long as the
  member is told before they sign (section 3a). Built.
- **We run our own prover** for the members' pool proofs, and do not rely on Helius's
  enclave. Not built beyond the localnet's local process.
- **No auditor's view key.** Chosen facts are proven instead, both ways: a member proves
  facts about their own positions to their auditor, and a maker proves facts to members,
  such as its pool covering what it owes. Not built.
- **Other actors than the house must be able to make markets.** Nothing may be built
  that rules it out. Section 11 says what assumes one house today.
- **The direction for real collateral and margin**, agreed in principle and not yet
  specified: isolated margin per position; an initial margin that is a multiple of the
  market's daily move per lot, with a maintenance margin at half; liquidation at
  maintenance, with a penalty; funding folded into a position at its next trade from a
  running index. Two parts of that direction assumed one house and change with other
  makers (section 11): what a position is marked to, and who stands behind a loss.
- **Ben asks Helius to activate the ring on devnet.** Helius will need the ring
  program's id. The id in `rings/program` is a localnet id that no one holds a key for,
  so a devnet deployment needs a program id from a key Ben holds, and the authority's
  owner hash derived again for it. Ben runs that deploy.

**Decided on 11 November 2026.** Ben approved `docs/collateral_and_makers_spec.md`. For
the ring it means:

- Makers are admitted by the platform at first. Each has its own pool, and a position
  names its maker.
- **A maker's pool is a public account,** not notes in the ring. The ring's shielded
  house pool goes. A close then shows the profit or loss it paid, and can always be
  matched to its open. Who holds the position stays hidden.
- **Liquidation is partial,** and a keeper sees nothing of the member. What a
  liquidation leaves goes into a note only the position's close secret can claim.
- An insurance fund takes half of each liquidation penalty and a share of the
  protocol's revenue. Ben finds its first capital.
- Every fact is to be proven in the end: one position, one trade, and all of a member's
  positions.

**Still open.**

1. **The numbers.** The margin multiples, the penalty and the rest are proposed in the
   specification's section 8, and are set once the simulator reports on them.
2. **Each market's point value,** when it is listed.
3. **The allowance past the quote.** The test uses a hundredth of the market's unit. It
   is the venue's to set per market, and it is what a member pays for a trade that does
   not fail.

## 11. What assumes one house today

Ben's requirement of 10 November 2026 is that other actors can make markets. Nothing
built rules that out, and nothing built provides it. These are the places that assume
one house:

- **The perps program has one house key.** It lists every market, publishes every
  update, pauses, and registers the ring. A market's account is found by its number and
  tenor alone, so there is one curve and one inventory per market.
- **The ring has one pool.** Every pool note belongs to the ring's authority, and any
  pool note pays any position. A position's data does not say whose curve it traded on.
- **The house sets the margin.** `SetTerms` takes the house's signature.
- **The mark would be the house's own fair value.** That is acceptable only while the
  house is the one counterparty and its rule is public.
- **The house pool is the only backstop.** With one counterparty there is no one else to
  share a loss with. A second maker cannot be assumed to pay, so each maker needs
  collateral of its own, and a rule for when it runs out.

What other makers need, in outline:

- A maker is an identity the program knows. A market's account is found by maker, market
  and tenor, and each maker publishes and pauses only its own.
- Listing a market and setting its margin belong to the platform, not to a maker.
- Each maker has its own pool in the ring, and a position names the maker it traded
  with. A close is paid from that maker's pool.
- A maker posts margin on its own inventory, and takes money out of its pool only with a
  proof that what stays covers what it owes. That proof is also the fact a maker proves
  to members.
- A position is marked to a price no one maker sets.
- When a maker's pool cannot pay, a shared insurance fund pays first, and that maker's
  winning positions are reduced after it.
