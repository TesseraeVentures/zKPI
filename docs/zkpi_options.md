# zKPI: the options' prices, on each index's history

Written by `python -m zkpi option`. Every figure is measured on kept history. It is
for a test on Solana devnet with test tokens that are worth nothing.

## The rule

- An option is a slope of the contract program: two levels on an index summed over a
  window's epochs, and a unit of exactly 1.00 split between its high side and its
  low side by where the sum falls between the levels. A call struck at K is the high
  side of the slope from K up to its cap. A put struck at K is the low side of the
  slope from its floor up to K. The other side of each is the writer's.
- A chain is a card's options for one Friday: its strikes, with a call and a put at
  each. Its strikes are set from the 28 epochs that end at its strike epoch, a set
  number of epochs before its last, by the rule the card states. The money is the sum
  of the newest seven of them, and the step a typical move of such a sum.
- For the epochs of a window not yet observed, the rule takes the past cases the
  contracts' price takes (`docs/zkpi_binary.md`): the same number of epochs the same
  distance ahead, as a multiple of the value of the epoch it is seen from, applied to
  the last epoch observed. Each gives a value for the window, and so a share of the
  unit for the high side. The expected share is their mean, with one case of a half
  added. The low side's is the rest of the unit.
- It quotes only with enough past cases. Each side is offered at its expected share
  plus a half spread, and not below a least price or above one less it.
- A card that is proposed is priced and measured here like any other. No chain of it
  is listed, and the house quotes no price for it, until it is approved.

## How to read a card's figures

- Every chain the history holds whole is made for each of the card's expiries, with
  the strikes its rule gives at its strike epoch. Each of its contracts is priced on
  the eve of each of the seven epochs that follow the strike epoch, from what was
  observed by then and nothing later. That is about the week a chain is quoted for.
- The chains overlap: one ends every epoch, and its contracts share one outcome. So
  the prices are not independent, and the figures are steadier than that many
  separate options would give.
- The error is the mean squared distance between the expected share of the high side
  and the share it was paid, both between 0 and 1. Lower is better. Where a contract
  ends wholly on one side it is the Brier score of `docs/zkpi_binary.md`. A half
  every time is given beside it.
- Expected less paid is the mean of the expected share of the high side less what it
  was paid. Above nothing, the rule expects more for the high side than came. What an
  option was paid is the mean share of the unit its buyer received: the high side's
  for a call and the low side's for a put.
- The last table of a card is one taker: one who already knows the next epoch's
  observation, prices the window with it by the same rule, and buys a side whenever
  that says it is worth more than the house asks. A taker with no view pays the half
  spread on every unit instead. Amounts are in units of 1.00, and a figure below
  nothing is what the house loses.
- That taker is the most anyone can gain from reading Solana while an epoch is in
  progress. The rule prices from whole epochs, and the epoch in progress can be read
  from Solana by anyone. How much of it a taker can really see is between nothing
  and these tables. This is the options' main weakness as built, as it is the
  contracts'.

## JITO-TIPS-OPT-7E: Options on Jito tips over seven epochs

Proposed: priced and measured here, and not listed or quoted.

- Capped calls and floored puts on `JITO-MEV-PERP` summed over 7 epochs:
  7 strikes a chain, each option capped 4 steps beyond
  its strike.
- It quotes with 20 past cases or more. Each side is offered at
  its expected share plus 0.06, and not below 0.03
  or above one less that.
- Measured on 505 chains whose epochs run from 908 to 1098:
  42925 prices.
- The rule's error is 0.0678. A half every time has 0.1737.
- The expected share is 0.0676 above what the high side was paid on average.
- The window's sum landed among its chain's strikes in 84% of the
  chains.
- On the chains whose window begins at epoch 1064 or later
  alone: an error of 0.0502 on 7182 prices, where a half
  has 0.1695. It rests on few chains.

| Chain | Strikes set, in epochs before the last | Chains | Prices | Error | A half's error | Expected less paid | Sum among the strikes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| this Friday | 7 | 185 | 15953 | 0.0286 | 0.1707 | 0.015 | 86% |
| next Friday | 14 | 178 | 15099 | 0.0812 | 0.1737 | 0.0506 | 84% |
| the Friday 4 weeks on | 35 | 142 | 11873 | 0.1034 | 0.1777 | 0.1598 | 82% |

| Option | Prices | Error | A half's error | Expected less paid | What the option was paid, a unit |
| --- | --- | --- | --- | --- | --- |
| call | 24089 | 0.0674 | 0.1847 | 0.0897 | 0.2303 |
| put | 18836 | 0.0683 | 0.1597 | 0.0392 | 0.3836 |

| Expected share of the high side | Prices | Mean expected | Mean paid |
| --- | --- | --- | --- |
| 0 to 0.2 | 12565 | 0.0647 | 0.0393 |
| 0.2 to 0.4 | 6951 | 0.299 | 0.2105 |
| 0.4 to 0.6 | 6967 | 0.4992 | 0.4044 |
| 0.6 to 0.8 | 6665 | 0.6987 | 0.599 |
| 0.8 to 1 | 9777 | 0.924 | 0.8583 |

| Half spread | Sides offered | Taken by that taker | House, a unit taken | House, a side offered |
| --- | --- | --- | --- | --- |
| 0.02 | 69873 | 29182 | -0.0705 | -0.0294 |
| 0.04 | 73080 | 24242 | -0.0664 | -0.022 |
| 0.06 | 71474 | 20361 | -0.0559 | -0.0159 |
| 0.08 | 69904 | 17004 | -0.045 | -0.0109 |
| 0.1 | 68434 | 14098 | -0.0354 | -0.0073 |
| 0.15 | 64957 | 8830 | -0.0122 | -0.0017 |

No half spread in the table stops the taker who knows the next observation: the
house loses between 0.0122 and 0.0705 of the unit on each unit that
taker chooses to take.

The half spread in the settings is 0.06: a setting, to be
judged against this table, and not a measurement.

## SOL-APY-OPT-7E: Options on the Solana staking return over seven epochs

Proposed: priced and measured here, and not listed or quoted.

- Capped calls and floored puts on `SOL-APY-PERP` summed over 7 epochs:
  7 strikes a chain, each option capped 4 steps beyond
  its strike.
- It quotes with 20 past cases or more. Each side is offered at
  its expected share plus 0.06, and not below 0.03
  or above one less that.
- Measured on 505 chains whose epochs run from 908 to 1098:
  48734 prices.
- The rule's error is 0.0429. A half every time has 0.1889.
- The expected share is 0.014 below what the high side was paid on average.
- The window's sum landed among its chain's strikes in 71% of the
  chains.
- On the chains whose window begins at epoch 1064 or later
  alone: an error of 0.1491 on 8526 prices, where a half
  has 0.1783. It rests on few chains.

| Chain | Strikes set, in epochs before the last | Chains | Prices | Error | A half's error | Expected less paid | Sum among the strikes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| this Friday | 7 | 185 | 18130 | 0.0135 | 0.175 | -0.006 | 89% |
| next Friday | 14 | 178 | 17276 | 0.0476 | 0.1851 | -0.0246 | 78% |
| the Friday 4 weeks on | 35 | 142 | 13328 | 0.0768 | 0.2126 | -0.0112 | 39% |

| Option | Prices | Error | A half's error | Expected less paid | What the option was paid, a unit |
| --- | --- | --- | --- | --- | --- |
| call | 24367 | 0.0261 | 0.2023 | -0.012 | 0.1298 |
| put | 24367 | 0.0597 | 0.1755 | -0.0161 | 0.4748 |

| Expected share of the high side | Prices | Mean expected | Mean paid |
| --- | --- | --- | --- |
| 0 to 0.2 | 26855 | 0.0388 | 0.0651 |
| 0.2 to 0.4 | 5463 | 0.2943 | 0.3198 |
| 0.4 to 0.6 | 4333 | 0.4943 | 0.4947 |
| 0.6 to 0.8 | 3821 | 0.6959 | 0.6689 |
| 0.8 to 1 | 8262 | 0.9474 | 0.9398 |

| Half spread | Sides offered | Taken by that taker | House, a unit taken | House, a side offered |
| --- | --- | --- | --- | --- |
| 0.02 | 56887 | 20197 | -0.0751 | -0.0267 |
| 0.04 | 70565 | 15056 | -0.0735 | -0.0157 |
| 0.06 | 68976 | 11269 | -0.0725 | -0.0119 |
| 0.08 | 67625 | 8647 | -0.0656 | -0.0084 |
| 0.1 | 66317 | 6756 | -0.052 | -0.0053 |
| 0.15 | 63441 | 3819 | -0.032 | -0.0019 |

No half spread in the table stops the taker who knows the next observation: the
house loses between 0.032 and 0.0751 of the unit on each unit that
taker chooses to take.

The half spread in the settings is 0.06: a setting, to be
judged against this table, and not a measurement.
