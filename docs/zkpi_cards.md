# The zKPI methodology cards

Written from `configs/zkpi/cards.yaml` by `python -m zkpi cards`. Do not edit it by
hand: change the file and write it again. A test fails when the two disagree.

Every market here is a test on Solana devnet with test tokens that are worth nothing.
The inputs are read from Solana mainnet by a program that holds no key and sends
nothing.

## What the cards share

- The chain read is Solana mainnet, genesis `5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d`.
- An epoch is 432,000 slots. Every index takes one step an epoch.
- The average weighs a new value at 2 / (7 + 1). The first value seeds it.
- Every value is a whole number of millionths, rounded down.
- A collar marked proposed is not yet approved.

## Where the reader looks

- **supply** (`getSupply`): Total supply falls by every lamport that is burned. Two readings inside one epoch, both taken after the epoch's rewards are paid out, differ by exactly what was burned between them.
- **clock** (`SysvarC1ock11111111111111111111111111111111`): The time the epoch began, as the chain itself keeps it.
- **epoch_rewards** (`SysvarEpochRewards1111111111111111111111111`): The inflation paid for the epoch that has just ended (`total_rewards`). It is read in the next epoch.
- **stake_history** (`SysvarStakeHistory1111111111111111111111111`): The stake in effect in each recent epoch (`effective`).
- **tips** (`4R3gSG8BpU4t19KYj8CfnbtRpnT8gtk4dvTHxVRwc2r7`): Jito's tip distribution program holds one account for each validator and epoch. Once the epoch's root is posted, each account states the tips it holds for that epoch (`max_total_claim`).

## SOL-REV-PERP: Solana fee burn

Version 1. Unit: SOL an epoch. Card hash `c08e5d7dd1341f6af917a74dcee73977f9bfe70860c6f0766509ce45f68ff954`.

The SOL that Solana destroys in an epoch. The burned half of every transaction's base fee is in it, which is 2,500 lamports for each signature, and so is anything else the chain destroys inside the epoch.

- **Formula.** Take the first and the last supply reading inside the epoch, both at slot index 4,000 or later and at least 216,000 slots apart. The observation is the fall in total supply between them, times 432,000, divided by the slots between them, in SOL to six decimals rounded down. The index is the 7-step average of the observations, held inside the collar.
- **Includes.** Every lamport destroyed inside the epoch: the burned half of base fees and anything sent to the incinerator.
- **Excludes.** What happens in an epoch's first 4,000 slots, where the epoch's rewards are minted and the validators' admission fee is burned.
- **A missing reading.** An epoch with no two readings far enough apart has no observation. The index keeps its value and the page says the epoch is missing.
- **Replay.** Supply can be read only at the present slot, so a reading cannot be taken again. Every raw answer is kept with its hash. Counting the signatures in the epoch's blocks and multiplying by 2,500 lamports gives the fee part alone, which is a lower bound on the observation and not a replay of it.
- **Collar.** 0 to 2400 SOL an epoch, approved.

## JITO-MEV-PERP: Jito tips

Version 1. Unit: SOL an epoch. Card hash `5605efb435c3642b502f635beb9db46109f791583c63fbfec773bacd7c205652`.

The tips paid to validators through Jito in an epoch, before they are shared between validators and stakers.

- **Formula.** Sum `max_total_claim` over every account of the tip distribution program made for the epoch. The observation is that sum in SOL to six decimals rounded down. It is taken once no account of the epoch is still without a root and at least one has one. The index is the 7-step average of the observations, held inside the collar.
- **Includes.** Tips received by every validator that runs Jito's client, whole.
- **Excludes.** Priority fees, which are not tips, and the block engine's own share.
- **A missing reading.** The accounts of an epoch are closed some epochs after it. An epoch whose total was not read in time has no observation, and the index keeps its value.
- **Replay.** Ask the same program for the same epoch's accounts while they are open. After that, the kept raw answer and its hash are what remain.
- **Collar.** 0 to 11000 SOL an epoch, approved.

## SOL-APY-PERP: Solana staking return

Version 1. Unit: percent a year. Card hash `b3ed24b0f9240104f8ef8aad9e224d20e00f50b3d232a8c7e4e2049e7acfc2a8`.

What staked SOL earned in an epoch, from inflation and from Jito tips, as a simple rate a year. It is before any validator's commission and is not compounded.

- **Formula.** Add the epoch's inflation (`total_rewards` of the epoch rewards sysvar, read in the next epoch) and its tips (the observation of JITO-MEV-PERP). Divide by the stake in effect in the epoch (stake history). Multiply by the seconds in a year of 365 days and divide by the seconds the epoch lasted, which is the difference of the clock sysvar's `epoch_start_timestamp` in the next epoch and in this one. The observation is that rate in percent to six decimals rounded down. The index is the 7-step average of the observations, held inside the collar.
- **Includes.** Inflation paid to validators and stakers together, and all Jito tips.
- **Excludes.** Priority fees and base fees kept by validators.
- **A missing reading.** An epoch with any of its four inputs missing has no observation, and the index keeps its value.
- **Replay.** The two stake sysvars and the clock can be read by anyone during the next epoch. After that, the kept raw answers and their hashes are what remain. A program on mainnet could read all three itself.
- **Collar.** 4.1 to 7.2 percent a year, approved.

## SOL-BURN-7E: Solana fee burn over seven epochs

Version 1. Unit: SOL. Card hash `dfcd399a72a22fb0f987b808b07d462c12293cd360e4e40b340fafe62f81b53b`.

Pays 1.00 test USDC a contract to the side that is right about whether the SOL burned over seven named epochs reaches a level.

- **Formula.** The value is the sum of the seven epochs' observations of SOL-REV-PERP. YES is paid if the value is at or above the level, and NO otherwise. Each pair of one YES and one NO is backed by exactly 1.00 test USDC, locked when it is opened.
- **Window.** The seven epochs are named when the contract is listed. The last is the latest epoch whose observation is expected before Friday 16:00 UTC, so a contract settles on a Friday or within a day of it. The epochs are the term, and the Friday is not.
- **Level.** Set when the contract is listed: over the 28 epochs before the window, form the 22 sums of seven epochs in a row, and take their median, the mean of the two middle ones, rounded down to six decimals.
- **A missing reading.** If any of the seven epochs has no observation when the contract's time runs out, each side takes back what it locked.
- **Replay.** As SOL-REV-PERP, for each of the seven epochs.
- **On chain.** Approved: its contracts may be listed and quoted.

## JITO-TIPS-7E: Jito tips over seven epochs

Version 1. Unit: SOL. Card hash `a9f8da6011a2e1cac6aebd3180755b285f2568424f1e2389ac0494498f37531d`.

Pays 1.00 test USDC a contract to the side that is right about whether the tips paid through Jito over seven named epochs reach a level.

- **Formula.** The value is the sum of the seven epochs' observations of JITO-MEV-PERP. YES is paid if the value is at or above the level, and NO otherwise. Each pair of one YES and one NO is backed by exactly 1.00 test USDC, locked when it is opened.
- **Window.** The seven epochs are named when the contract is listed. The last is the latest epoch whose observation is expected before Friday 16:00 UTC. An epoch's tips are final some hours into the next epoch, later than its burn, so this window may end an epoch before the window of SOL-BURN-7E for the same Friday. The epochs are the term, and the Friday is not.
- **Level.** Set when the contract is listed: over the 28 epochs before the window, form the 22 sums of seven epochs in a row, and take their median, the mean of the two middle ones, rounded down to six decimals.
- **A missing reading.** If any of the seven epochs has no observation when the contract's time runs out, each side takes back what it locked.
- **Replay.** As JITO-MEV-PERP, for each of the seven epochs.
- **On chain.** Proposed: it is priced and measured on history, and no contract of it is listed or quoted until it is approved.

## SOL-APY-7E: Solana staking return over seven epochs

Version 1. Unit: percent a year, summed over seven epochs. Card hash `db84bfe3c1682ed8e8e92d74d07146ba4b3689ba623a54c6feb8fdf8ca4d3458`.

Pays 1.00 test USDC a contract to the side that is right about whether the staking return of seven named epochs, added up, reaches a level.

- **Formula.** The value is the sum of the seven epochs' observations of SOL-APY-PERP, each a rate in percent a year. So the value is a sum of seven percentages and is not itself a rate: a value of 42 is a mean return of 6 percent a year over the seven epochs. The level is a sum of the same kind. YES is paid if the value is at or above the level, and NO otherwise. Each pair of one YES and one NO is backed by exactly 1.00 test USDC, locked when it is opened.
- **Window.** The seven epochs are named when the contract is listed. The last is the latest epoch whose observation is expected before Friday 16:00 UTC. An epoch's return needs its tips, which are final some hours into the next epoch, so this window may end an epoch before the window of SOL-BURN-7E for the same Friday. The epochs are the term, and the Friday is not.
- **Level.** Set when the contract is listed: over the 28 epochs before the window, form the 22 sums of seven epochs in a row, and take their median, the mean of the two middle ones, rounded down to six decimals. It is a sum of seven percentages, as the value is.
- **A missing reading.** If any of the seven epochs has no observation when the contract's time runs out, each side takes back what it locked.
- **Replay.** As SOL-APY-PERP, for each of the seven epochs.
- **On chain.** Proposed: it is priced and measured on history, and no contract of it is listed or quoted until it is approved.

## SOL-BURN-RANGE-7E: Solana fee burn over seven epochs, a range of three

Version 1. Unit: SOL. Card hash `69910a44fc8c476491e34c6a14c784de6a1b9736f9e15848b71c5b13e7d9b388`.

Pays 1.00 test USDC a contract to the one side of three that is right about where the SOL burned over seven named epochs falls: below a lower level, between two levels, or at or above an upper level.

- **Formula.** The value is the sum of the seven epochs' observations of SOL-REV-PERP. LOW is paid if the value is below the lower level. MID is paid if it is at or above the lower level and below the upper. HIGH is paid if it is at or above the upper level. Each contract is backed by exactly 1.00 test USDC, locked when it is opened by the taker and the maker whose quote the taker took, and the whole of it goes to the taker if their side is paid and to the maker if not.
- **Window.** The seven epochs are named when the contract is listed, by the rule of SOL-BURN-7E, so the range and the over and under of one Friday are on the same seven epochs. The epochs are the term, and the Friday is not.
- **Level.** Two levels, set when the contract is listed from the sums SOL-BURN-7E's level is set from: over the 28 epochs before the window, form the 22 sums of seven epochs in a row and put them in rising order. The lower level is the mean of the 7th and the 8th, and the upper level the mean of the 15th and the 16th, each rounded down to six decimals. So about a third of those sums fall on each side. If the two levels come out equal, no contract is listed.
- **A missing reading.** If any of the seven epochs has no observation when the contract's time runs out, the taker and the maker each take back what they locked.
- **Replay.** As SOL-REV-PERP, for each of the seven epochs.
- **On chain.** Proposed: it is priced and measured on history, and no contract of it is listed or quoted until it is approved.

## JITO-TIPS-OPT-7E: Options on Jito tips over seven epochs

Version 1. Unit: SOL. Card hash `02ef345725b6c0aadf61ee5191daf11bf11cad9425b0a91f85500615e816d2e2`.

Capped calls and floored puts on the tips paid through Jito over seven named epochs. Each unit holds exactly 1.00 test USDC, locked by the buyer and the writer together when it is opened, and nobody is ever owed more than that.

- **Formula.** The value is the sum of the seven epochs' observations of JITO-MEV-PERP. A strike, a cap and a floor are sums of the same kind, and the page writes each as a mean an epoch, which is the sum divided by seven. A call struck at K and capped at C pays nothing if the value is at or below K, the whole 1.00 if it is at or above C, and in between the share (value - K) / (C - K) of it, rounded down to the token's smallest unit. A put struck at K and floored at F pays nothing at or above K, the whole 1.00 at or below F, and in between the share (K - value) / (K - F), which takes whatever the rounding leaves. What a unit does not pay the buyer it pays the writer.
- **Window.** A chain is named for a Friday: this one, the next, and the one four weeks on. Its seven epochs are the ones a contract of JITO-TIPS-7E for that Friday would name: the last is the latest epoch whose observation is expected before Friday 16:00 UTC. The epochs are the term, and the Friday is not.
- **Strikes.** Set from the 28 epochs that end at the chain's strike epoch, which is 7 epochs before its last epoch for this Friday's chain, 14 for next Friday's and 35 for the chain four weeks on. Form the 22 sums of seven epochs in a row, oldest first. The money is the newest of them, the sum of the seven epochs that end at the strike epoch. The move is the 8th smallest of the 15 differences, taken without sign, between each sum and the sum seven epochs after it. The step is the move divided by seven, rounded down to a millionth and then to its two leading digits. The middle strike, as a mean an epoch, is the multiple of the step nearest to the money divided by seven, the upper one if two are as near. The seven strikes are the middle one and three steps either side. Each call is capped four steps above its strike and each put floored four steps below it. A put whose floor would be below nothing is not made. If the step comes out as nothing, no chain is made.
- **A missing reading.** If any of the seven epochs has no observation when a contract's time runs out, the buyer and the writer each take back what they locked.
- **Replay.** As JITO-MEV-PERP, for each of the seven epochs.
- **A chain.** 7 strikes, a call and a put at each, each capped 4 strike steps beyond its strike. The epoch its strikes are set at is this many epochs before its last: 7 for this Friday's chain, 14 for next Friday's, 35 for the chain 4 weeks on.
- **Listing.** Not approved: its chains are priced and measured on history, and none is listed or quoted until the card is approved.

## SOL-APY-OPT-7E: Options on the Solana staking return over seven epochs

Version 1. Unit: percent a year, summed over seven epochs. Card hash `4b7e0441b90374d4e26795e414c745bf5e0c6a3e004e80138d995365a893a39f`.

Capped calls and floored puts on the staking return of seven named epochs. Each unit holds exactly 1.00 test USDC, locked by the buyer and the writer together when it is opened, and nobody is ever owed more than that.

- **Formula.** The value is the sum of the seven epochs' observations of SOL-APY-PERP, each a rate in percent a year. So the value is a sum of seven percentages and is not itself a rate. A strike, a cap and a floor are sums of the same kind, and the page writes each as a mean an epoch, which is the sum divided by seven and is a rate. A call struck at K and capped at C pays nothing if the value is at or below K, the whole 1.00 if it is at or above C, and in between the share (value - K) / (C - K) of it, rounded down to the token's smallest unit. A put struck at K and floored at F pays nothing at or above K, the whole 1.00 at or below F, and in between the share (K - value) / (K - F), which takes whatever the rounding leaves. What a unit does not pay the buyer it pays the writer.
- **Window.** A chain is named for a Friday: this one, the next, and the one four weeks on. Its seven epochs are the ones a contract of SOL-APY-7E for that Friday would name: the last is the latest epoch whose observation is expected before Friday 16:00 UTC. The epochs are the term, and the Friday is not.
- **Strikes.** Set from the 28 epochs that end at the chain's strike epoch, which is 7 epochs before its last epoch for this Friday's chain, 14 for next Friday's and 35 for the chain four weeks on. Form the 22 sums of seven epochs in a row, oldest first. The money is the newest of them, the sum of the seven epochs that end at the strike epoch. The move is the 8th smallest of the 15 differences, taken without sign, between each sum and the sum seven epochs after it. The step is the move divided by seven, rounded down to a millionth and then to its two leading digits. The middle strike, as a mean an epoch, is the multiple of the step nearest to the money divided by seven, the upper one if two are as near. The seven strikes are the middle one and three steps either side. Each call is capped four steps above its strike and each put floored four steps below it. A put whose floor would be below nothing is not made. If the step comes out as nothing, no chain is made.
- **A missing reading.** If any of the seven epochs has no observation when a contract's time runs out, the buyer and the writer each take back what they locked.
- **Replay.** As SOL-APY-PERP, for each of the seven epochs.
- **A chain.** 7 strikes, a call and a put at each, each capped 4 strike steps beyond its strike. The epoch its strikes are set at is this many epochs before its last: 7 for this Friday's chain, 14 for next Friday's, 35 for the chain 4 weeks on.
- **Listing.** Not approved: its chains are priced and measured on history, and none is listed or quoted until the card is approved.

## RAY-USDC-IDX: Raydium treasury USDC

Version 1. Unit: USDC an epoch. Card hash `70dc7312573835506feb83793981f608cf8615d46f32a1cf63e435d1679f0427`.

USDC swept into Raydium's two public treasury token accounts during an epoch, counted from every transaction of those accounts signed by Raydium's two treasury sweep wallets. Published as an exact L1 index for fully backed binary contracts, never as a leveraged perp.

- **Formula.** Sum the positive USDC balance change across CHynyGLd4fDo35VP4yftAZ9724Gt49uXYXuqmdWtt68F and FS3HipLdf13nhaeN9NhRfGr1cnH84GdNEam3WHhUXVYJ in every finalized transaction of the epoch signed by FundHfY8oo8J9KYGyfXFFuQCHe7Z1VBNmsj84eMcdYs4 or FUNDduJTA7XcckKHKfAoEnnhuSud2JUCUZv6opWEjrBU, to six decimals rounded down. The index is the 7-step average of the observations, held inside the collar.
- **Includes.** Swap fee treasury sweeps into Raydium's two documented USDC treasury accounts signed by Raydium's two authorized sweep wallets.
- **Excludes.** Outflows from those accounts, third-party transfers sent by other wallets, and fee collections in other tokens or SOL.
- **A missing reading.** An epoch whose transactions were not wholly read has no observation, and the index keeps its value.
- **Replay.** Read every transaction of both listed USDC accounts inside the epoch's 432,000 slots, filter to the two authorized signers, and sum the positive USDC balance deltas.
- **Collar.** 0 to 500000 USDC an epoch, approved.

## JUP-BUYBACK-IDX: Jupiter JUP buyback

Version 1. Unit: JUP an epoch. Card hash `661389363fa20b0630a7fdb36bb14473a78aae7c22f5ef0ba71e8eaad9df57ce`.

JUP deposited into Jupiter's public buyback reserve account during an epoch, counted from every transaction of that account signed by Jupiter's revenue collector or sweeper. Published as an exact L1 index for fully backed binary contracts, never as a leveraged perp.

- **Formula.** Sum the positive JUP balance change of DpVH8xQZ4aapxwZ6KW9nuEUs9zEePa8HQvXny9Ajj93T in every finalized transaction of the epoch signed by 7JQeyNK55fkUPUmEotupBFpiBGpgEQYLe8Ht1VdSfxcP or 3rA996DAZe5G67HWbC4jdyYPLeNptLXuybtLnx6dvkxn, to six decimals rounded down. The index is the 7-step average of the observations, held inside the collar.
- **Includes.** JUP buyback inflows into Jupiter's public reserve account signed by Jupiter's revenue collector or sweeper wallet.
- **Excludes.** Outflows from the reserve account, third-party gifts, and protocol revenue kept in other tokens.
- **A missing reading.** An epoch whose transactions were not wholly read has no observation, and the index keeps its value.
- **Replay.** Read every transaction of DpVH8xQZ4aapxwZ6KW9nuEUs9zEePa8HQvXny9Ajj93T inside the epoch's 432,000 slots, filter to the two authorized signers, and sum the positive JUP balance deltas.
- **Collar.** 0 to 10000000 JUP an epoch, approved.

## RAY-USDC-7E: Raydium treasury USDC over seven epochs

Version 1. Unit: USDC. Card hash `9e59dd3d69ea7633a588ae2de8d7feeadea4d4d4f7a6856fa81ac4260518f0b5`.

Pays 1.00 test USDC a contract to the side that is right about whether the USDC swept into Raydium's treasury over seven named epochs reaches a level.

- **Formula.** The value is the sum of the seven epochs' observations of RAY-USDC-IDX. YES is paid if the value is at or above the level, and NO otherwise. Each pair of one YES and one NO is backed by exactly 1.00 test USDC, locked when it is opened.
- **Window.** The seven epochs are named when the contract is listed. The last is the latest epoch whose observation is expected before Friday 16:00 UTC, so a contract settles on a Friday or within a day of it. The epochs are the term, and the Friday is not.
- **Level.** Set when the contract is listed: over the 28 epochs before the window, form the 22 sums of seven epochs in a row, and take their median, the mean of the two middle ones, rounded down to six decimals.
- **A missing reading.** If any of the seven epochs has no observation when the contract's time runs out, each side takes back what it locked.
- **Replay.** As RAY-USDC-IDX, for each of the seven epochs.
- **On chain.** Approved: its contracts may be listed and quoted.

## JUP-BUYBACK-7E: Jupiter JUP buyback over seven epochs

Version 1. Unit: JUP. Card hash `7a7f997447ae14bb12febb5de2c695d17419684a3c0b61edd653e2e630e6f329`.

Pays 1.00 test USDC a contract to the side that is right about whether the JUP bought back into Jupiter's reserve over seven named epochs reaches a level.

- **Formula.** The value is the sum of the seven epochs' observations of JUP-BUYBACK-IDX. YES is paid if the value is at or above the level, and NO otherwise. Each pair of one YES and one NO is backed by exactly 1.00 test USDC, locked when it is opened.
- **Window.** The seven epochs are named when the contract is listed. The last is the latest epoch whose observation is expected before Friday 16:00 UTC, so a contract settles on a Friday or within a day of it. The epochs are the term, and the Friday is not.
- **Level.** Set when the contract is listed: over the 28 epochs before the window, form the 22 sums of seven epochs in a row, and take their median, the mean of the two middle ones, rounded down to six decimals.
- **A missing reading.** If any of the seven epochs has no observation when the contract's time runs out, each side takes back what it locked.
- **Replay.** As JUP-BUYBACK-IDX, for each of the seven epochs.
- **On chain.** Approved: its contracts may be listed and quoted.

## What each protocol collects

Counted from every transaction of the account a protocol collects into,
so each figure is exact and anyone can count it again. Ready measures are
listed as fully backed contracts on `program/kpi`, never as leveraged perps.

- **SOL collected by Pump.fun** (`pump_sol`, in SOL): Pump.fun's fee program pays each trade's protocol fee to one of eight fee recipients. One collector empties all eight through the fee program every few minutes. What the eight lose in those transactions, in SOL and in wrapped SOL, is what Pump.fun collected. Read: `C1oVomP6h1TbAyP9KETVFFhgVYXw2KrUsnLvwDQSC5r9`. Counted: what 8 account(s) lose in SOL and WSOL.
- **SOL collected by Axiom** (`axiom_sol`, in SOL): Axiom's twenty fee wallets take each trade's fee in SOL and send what they hold to one collector about every twenty minutes. What the collector gains in a transaction that a fee wallet signed is what Axiom collected, before any cashback or referral is paid. Read: `F8g3GFfCCaZjDfSAUAW3oESposRCKnf7mom7vW7mJ1VB`. Counted: what 1 account(s) gain in SOL.
- **USDC paid to Raydium's treasury** (`raydium_usdc`, in USDC): Raydium's documents name two USDC accounts of its treasury, which two wallets of Raydium's pay the treasury's share of the swap fees into about hourly. What either account gains in a transaction one of those two wallets signed is counted. A payment out counts as nothing, and so does USDC that anyone else sends in, so that nobody can move the figure by a gift. Read: `CHynyGLd4fDo35VP4yftAZ9724Gt49uXYXuqmdWtt68F`, `FS3HipLdf13nhaeN9NhRfGr1cnH84GdNEam3WHhUXVYJ`. Counted: what 2 account(s) gain in USDC.
- **JUP bought back by Jupiter** (`jupiter_jup`, in JUP): Jupiter turns part of its revenue into JUP and holds it in one account, paid in by two wallets of Jupiter's: its revenue collector and its sweeper. What the account gains in a transaction one of those two signed is the JUP bought back. JUP that leaves it counts as nothing, and so does JUP that anyone else sends in. Read: `DpVH8xQZ4aapxwZ6KW9nuEUs9zEePa8HQvXny9Ajj93T`. Counted: what 1 account(s) gain in JUP.
- **USDC the Collector Crypt gacha wallet sends to its bank** (`collector_crypt_bank_usdc`, in USDC): The gacha wallet takes pack payments and pays card buybacks, and about twenty times a day it sends 10,000 USDC of what is left to the team's bank vault. Counted: what the bank's USDC account gains in a transaction the gacha wallet signed. Not counted: the marketplace fee paid into the same account, gifts, the other chains and the card rail. Read: `8YgmKPVmnnf4emLHVTbbyJKDXBLHWnf6NoajF6ELQRZK`. Counted: what 1 account(s) gain in USDC.
- **USDC swap fee paid to Beezie on Solana** (`beezie_swap_usdc`, in USDC): When a player swaps a won card back, the claw's manager wallet pays the buyback and 6% of it goes to Beezie's fee account, about a thousand times a day. Counted: what the fee account gains in a transaction the manager wallet signed. Not counted: the plays themselves, the marketplace cut, Base. Read: `HEcN54bX5HH2H6V5sQP6TX8ZbFJ7Aa1xr7krB6XTqWuf`. Counted: what 1 account(s) gain in USDC.
- **SOL swept from Nullmask's pool to its fee treasury** (`nullmask_sol`, in SOL): The pool keeps its 0.5% fees in its own vault until SweepProtocolFees moves them to the treasury, once every day or three. Counted: SOL the treasury gains in a transaction with a top-level instruction of the pool program. Not counted: fees bridged in from other chains, fees taken in tokens, the ZEC rewards. Read: `2Xkx9CgdeTiHNZ9Fb5nmjQsGK6TbbJkenVZnvrKC8x1w`. Counted: what 1 account(s) gain in SOL.
- **SOL swept from Trojan's fee wallets to its two collectors** (`trojan_sol`, in SOL): Trojan's bot fee wallet sends what it keeps to one collector at 00:01 and 12:01 UTC, and its five Terminal fee wallets send to a second collector at 00:01 UTC. This counts what the two collectors gain in transactions one of those six wallets signed. Cashback and referral payouts are made from the bot wallet before the sweep and are not in it. Fees taken in USDC and USD1 are not counted. Read: `DrXMnPrFSiHA4JKKrSktTbAFrfvQCixHKvD7zGHxkzJP`, `8bQaRpmZxPgCNg5o9F9NZfpzqGGfXem5gmbh1xm9jRAS`. Counted: what 2 account(s) gain in SOL.
- **SOL paid to DEX Screener through its payment program** (`dexscreener_sol`, in SOL): Projects pay DEX Screener for token profiles and boosts through one payment program, in SOL or USDC, into three wallets that see about 450 transactions a day between them. This counts the SOL the three gain in transactions whose top-level instruction is that program: 99% of what the buyer paid, the processor keeping 1%. Payments in USDC are the second measure, and payments on other chains are not on Solana. Read: `23vEM5NAmK68uBHFM52nfNtZn7CgpHDSmAGWebsjg5ft`, `AJENSD55ZJBwipZnEf7UzW2pjxex1cV2jSKPz7aMwJo5`, `21wG4F3ZR8gwGC47CkpD6ySBUgH9AABtYMBWFiYdTTgv`. Counted: what 3 account(s) gain in SOL.
- **USDC paid to DEX Screener through its payment program** (`dexscreener_usdc`, in USDC): The same three wallets and the same payment program, counting the USDC they gain. Read: `23vEM5NAmK68uBHFM52nfNtZn7CgpHDSmAGWebsjg5ft`, `AJENSD55ZJBwipZnEf7UzW2pjxex1cV2jSKPz7aMwJo5`, `21wG4F3ZR8gwGC47CkpD6ySBUgH9AABtYMBWFiYdTTgv`. Counted: what 3 account(s) gain in USDC.
- **SOL swept hourly from Phantom's swap fee wallet to its collector** (`phantom_sol`, in SOL): Phantom's swap fees land in one busy fee wallet. Every hour that wallet sends the native SOL and the wrapped SOL it took in to one collector, in two transactions it signs. This counts what the collector gains in SOL and wrapped SOL in transactions the fee wallet signed. Fees swept in USDC are the second measure. Fees in other tokens, and the fees of Phantom's second fee wallet, are not counted. Read: `ECHhYtSogLASVDZ8NTg1w7oCo2aeJGnNu4pDNvorwB9a`, `6iALDRKVH7JFCJKbRxu9iDvTLYa97RgQttNm6mvACqeo`. Counted: what 1 account(s) gain in SOL and WSOL.
- **USDC swept hourly from Phantom's swap fee wallet to its collector** (`phantom_usdc`, in USDC): The same hourly sweep, in USDC: what the collector's USDC account gains in transactions the fee wallet signed. Read: `CW2X6FpEaEryxKFzrtsePEsmKYccuDHi7byF7samNtp3`. Counted: what 1 account(s) gain in USDC.
- **USDC claimed to Meteora's treasury** (`meteora_usdc`, in USDC): Meteora's operator claims the protocol's share of swap fees from DLMM, DAMM v2 and bonding curve pools about hourly, sells what is not USDC or SOL for USDC, and pays the treasury. Counted is what the treasury's USDC account gains in the operator's transactions. Fees claimed in SOL are the other measure, and fees not yet claimed are not counted. Read: `DVGuLyC4H1fKt1U8oMC1U8sWKyxt2c81PiwGzYtocLc4`. Counted: what 1 account(s) gain in USDC.
- **SOL claimed to Meteora's treasury** (`meteora_sol`, in SOL): The same operator claims protocol fees that are in wrapped SOL straight to the treasury's wrapped SOL account. Counted is what that account gains, as a token amount, in the operator's transactions. Read: `CcACAw2FNna7CNyKL5dcBWCJTBEzDfjqQzmuNCPHPDsg`. Counted: what 1 account(s) gain in WSOL.
- **USDC that Orca's fee collector pays out** (`orca_usdc`, in USDC): Orca's fee collector takes the protocol's share of swap fees from the pools, sells it all for USDC, and each hour pays the USDC out: 80% to the treasury, 10% to buy ORCA for xORCA stakers and 10% to a buyback account. Counted is what its USDC account loses in transactions it signed. Tokens it has not yet sold are not counted. Read: `3iam381oRaKd27DMyktJExEgxBd1TKTitsvHFqHewnKs`. Counted: what 1 account(s) lose in USDC.
- **USDC fees claimed by GMX-Solana's treasury** (`gmx_sol_usdc`, in USDC): A keeper claims the treasury's share of trading and swap fees from each market into the treasury program's receiver, many times a day. Counted is what the receiver's USDC account gains in the keeper's transactions that call the treasury program. Fees claimed in other tokens are not counted. Read: `D3HijdZ9GrYJS1G5KzY9QbQTAcoTXU5KCWfyYL2kN5G8`. Counted: what 1 account(s) gain in USDC.
- **Wrapped SOL that BONK.fun claims from its LaunchLab fee vaults** (`bonkfun_sol`, in SOL): BONK.fun's platform fee on coins quoted in SOL gathers in LaunchLab vaults, and BONK.fun's fee wallet empties them about 30 times a day. Counts what the vaults lose in that wallet's own transactions, before the fifth it rebates to creators. Fees on coins quoted in USD1, BONK and other tokens are not counted here. Read: `YvWXoyyRpD5fPVZHZV6SY8NS1nuTFmyewxudD3mwuE3`. Counted: what 1 account(s) lose in WSOL.
- **SOL the ORE treasury takes from each round** (`ore_vaulted_sol`, in SOL): Every round of ORE's mining game ends with one Reset transaction, about every 78 seconds, which pays a tenth of the losing squares' SOL to the treasury. Read at the admin fee collector, which every Reset names and nothing else does. The 1% admin fee is not counted, nor is anything sent to the treasury outside a Reset. Read: `DyB4Kv6V613gp2LWQTq1dwDYHGKuUEoDHnCouGUtxFiX`. Counted: what 1 account(s) gain in SOL.
- **SOL the ORE treasury spends on buying ORE back** (`ore_buyback_sol`, in SOL): About every five minutes ORE's buyback wallet takes some 4.6 SOL out of the treasury: 85% is swapped for ORE, of which nine tenths are burned and one tenth goes to stakers, and 15% goes to ORE's liquidity manager. Read at the liquidity manager's wallet, which every such transaction pays. Counts the treasury's own SOL only, not its wrapped SOL, which comes and goes inside the same transaction. Read: `Ag3AkRaEbqu3yEVibhEQsgEAxoLrC2MyEcxSEXRxfCuu`. Counted: what 1 account(s) lose in SOL.
- **SOL paid to BONKbot's fee wallet** (`bonkbot_sol`, in SOL): Every trade made through BONKbot pays 1% to one wallet in the same transaction, in SOL on a buy and wrapped SOL on a sell, about 3,200 times a day. Counts all that wallet gains. The referral rewards it later pays out are not taken off, and anything anyone sends it counts. Read: `ZG98FUCjb8mJ824Gbs6RsgVmr1FhXb2oNiJHa2dwmPd`. Counted: what 1 account(s) gain in SOL and WSOL.
- **JitoSOL minted to the Jito stake pool's fee account** (`jito_pool_fee_jitosol`, in JitoSOL): The stake pool program mints 4% of each epoch's rewards (inflation and MEV) to the pool's manager fee account as JitoSOL, once an epoch in UpdateStakePoolBalance, and pays the 0.1% withdrawal fee into the same account. Counted: what the fee account gains in a transaction with a top-level instruction of the stake pool program. Not counted: withdrawal fees paid through another program (the Interceptor, a router), the Interceptor's own fees, what the Boost program deposits there, TipRouter and block engine fees, JTX fees. Read: `8yoigZfzZ1nNaadumY9uPVD118225UYHTDpmjpr2nrSa`. Counted: what 1 account(s) gain in JitoSOL.
- **BNSOL minted to the Binance stake pool's fee account** (`bnsol_pool_fee`, in BNSOL): The stake pool program mints 10% of each epoch's rewards to the pool's manager fee account as BNSOL, once an epoch in UpdateStakePoolBalance, and pays the 0.1% withdrawal fee into the same account. Counted: what the fee account gains in a transaction with a top-level instruction of the stake pool program. Not counted: withdrawal fees paid through another program, of which Binance's own wrapper is the largest. Read: `3ZC6mkJr9hnFSrVHzXXcPopw3SArgKGm8agcah1vhy2Z`. Counted: what 1 account(s) gain in BNSOL.
- **SOL claimed from validators' bonds into Marinade's two fee accounts** (`marinade_bond_fee_sol`, in SOL): Validators bid for Marinade's stake and pay from their bonds. Each epoch the validator bonds program settles those payments, and Marinade's cut of each settlement is claimed into two stake accounts that hold SOL and are not delegated: one of the DAO's wallet, one of the wallet that buys back MNDE. About 140 claims a day into the first. Counted: what the two accounts gain in a transaction with a top-level instruction of the validator bonds program. Not counted: the 0.2% unstake fees, which stay in the mSOL pool, and the treasury's cut of instant unstakes, which is dust. Read: `3gCd7H4P86p962xkwL261NqxUuBSuNJhTEz59v4e8qQC`, `Uc5ioGWnSes4UxWGnTPLHukbr8HspWHqEVn2B1hSamK`. Counted: what 2 account(s) gain in SOL.
- **SOL withdrawn by Marinade's two fee wallets from their fee accounts** (`marinade_fee_withdrawn_sol`, in SOL): Once a day each wallet withdraws from its fee stake account what the bonds program paid in. Counted: what either wallet gains in a transaction it signed that has a top-level instruction of the stake program. The swaps to mSOL and to MNDE that follow lose SOL and so are not counted. Read: `mDAo14E6YJfEHcVZLcc235RVjviypmKMhftq7jeiLJz`, `BBaQsiRo744NAYaqL3nKRfgeJayoqVicEQsEnLpfsJ6x`. Counted: what 2 account(s) gain in SOL.
- **INF minted to Sanctum as Infinity's protocol fee** (`sanctum_infinity_fee_inf`, in INF): Infinity keeps 5% of the pool's yield for Sanctum as a running total in its pool state. Once an epoch, at the first full hour after the epoch starts, Sanctum's beneficiary key calls the controller's withdrawProtocolFeesV2, which mints the total as INF to the beneficiary's INF account and sets the total to zero. Counted: what that account gains in a transaction the beneficiary signed with a top-level instruction of the controller. Read: `etRLqizPcnGKa31iy3V9okmEf5Ue9C3EnrWg6g6Kmqe`. Counted: what 1 account(s) gain in INF.
