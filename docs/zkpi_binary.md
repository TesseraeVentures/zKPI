# zKPI: the contracts' prices, on each index's history

Written by `python -m zkpi binary`. Every figure is measured on kept history. It is
for a test on Solana devnet with test tokens that are worth nothing.

## The rule

- An over and under pays 1.00 a unit to YES if its index, summed over the
  contract's epochs, reaches its level, and to NO if not. A range of three has two
  levels and pays LOW below the lower, MID from the lower up to the upper, and HIGH
  at or above the upper. The levels are the ones each card gives.
- For the epochs of a window not yet observed, the rule takes every past case of
  the same number of epochs the same distance ahead, as a multiple of the value of
  the epoch it is seen from, and applies each to the last epoch observed. The
  probability of a side is the share of those that land on it, with half a count
  added to every side. The probabilities of a contract's sides sum to one.
- It quotes only with enough past cases. Each side is offered at its probability
  plus a half spread, and not below a least price or above one less it.
- A card that is proposed is priced and measured here like the others. No contract
  of it is listed, and the house quotes no price for it, until it is approved.

## How to read a card's figures

- Every window the history holds whole is priced on the eve of each of its epochs,
  from what was observed by then and nothing later.
- The windows overlap: one starts every epoch. So the prices are not independent,
  and the figures are steadier than that many separate weeks would give.
- The Brier score is the mean squared distance between the probability and what
  happened. Lower is better. For an over and under it is taken on YES, and a half
  every time scores 0.25. For a range it is summed over the three sides, and a third
  each every time scores 0.6667.
- The last table of a card is one taker: one who already knows the next epoch's
  observation, prices the window with it by the same rule, and buys a side whenever
  that says it is worth more than the house asks. A taker with no view pays the half
  spread on every unit instead. Amounts are in units of the 1.00 payout, and a
  figure below nothing is what the house loses.
- That taker is the most anyone can gain from reading Solana while an epoch is in
  progress. The rule prices from whole epochs, and the epoch in progress can be read
  from Solana by anyone. How much of it a taker can really see is between nothing
  and these tables. It would be less if the house's price read the epoch in progress
  too, which this rule does not.

## SOL-BURN-7E: Solana fee burn over seven epochs

Approved: its contracts are listed and quoted.

- An over and under on `SOL-REV-PERP` summed over 7 epochs.
- It quotes with 20 past cases or more. Each side is offered at
  its probability plus 0.06, and not below 0.03
  or above one less that.
- Measured on 185 windows whose epochs run from 908 to 1098:
  1295 prices.
- Of those prices' windows, YES was paid in 45%.
- The history spans the change of October 2026, when the burn fell to a third.
  The rule works in multiples of the burn, so it reads across the change, and
  the windows that straddle it are in the figures.
- The rule scores 0.0686. Even odds every time score 0.25.
- On the windows that begin at epoch 1064 or later alone:
  0.1133, on 203 prices. Of their windows,
  YES was paid in 24%. It rests on few windows.

| Epochs of the window observed | Prices | Brier score |
| --- | --- | --- |
| 0 | 185 | 0.1217 |
| 1 | 185 | 0.1021 |
| 2 | 185 | 0.0882 |
| 3 | 185 | 0.0648 |
| 4 | 185 | 0.0524 |
| 5 | 185 | 0.0318 |
| 6 | 185 | 0.0189 |

| Probability of YES | Prices | Mean probability | Share that paid YES |
| --- | --- | --- | --- |
| 0 to 0.2 | 585 | 0.0205 | 0.0308 |
| 0.2 to 0.4 | 81 | 0.3109 | 0.3086 |
| 0.4 to 0.6 | 86 | 0.4804 | 0.4535 |
| 0.6 to 0.8 | 54 | 0.7014 | 0.5185 |
| 0.8 to 1 | 489 | 0.9696 | 0.9632 |

| Half spread | Sides offered | Taken by that taker | House, a unit taken | House, a side offered |
| --- | --- | --- | --- | --- |
| 0.02 | 1018 | 412 | -0.1893 | -0.0766 |
| 0.04 | 1647 | 387 | -0.1892 | -0.0445 |
| 0.06 | 1613 | 348 | -0.19 | -0.041 |
| 0.08 | 1595 | 322 | -0.1851 | -0.0374 |
| 0.1 | 1569 | 304 | -0.1699 | -0.0329 |
| 0.15 | 1537 | 254 | -0.1511 | -0.025 |

No half spread in the table stops the taker who knows the next observation: the
house loses between 0.1511 and 0.19 of the payout on each unit
that taker chooses to take.

The half spread in the settings is 0.06: a setting, to be
judged against this table, and not a measurement.

## JITO-TIPS-7E: Jito tips over seven epochs

Proposed: priced and measured here, and not listed or quoted.

- An over and under on `JITO-MEV-PERP` summed over 7 epochs.
- It quotes with 20 past cases or more. Each side is offered at
  its probability plus 0.06, and not below 0.03
  or above one less that.
- Measured on 185 windows whose epochs run from 908 to 1098:
  1295 prices.
- Of those prices' windows, YES was paid in 44%.
- The rule scores 0.0691. Even odds every time score 0.25.
- On the windows that begin at epoch 1064 or later alone:
  0.0629, on 203 prices. Of their windows,
  YES was paid in 55%. It rests on few windows.

| Epochs of the window observed | Prices | Brier score |
| --- | --- | --- |
| 0 | 185 | 0.1446 |
| 1 | 185 | 0.1151 |
| 2 | 185 | 0.0865 |
| 3 | 185 | 0.054 |
| 4 | 185 | 0.0426 |
| 5 | 185 | 0.0292 |
| 6 | 185 | 0.0116 |

| Probability of YES | Prices | Mean probability | Share that paid YES |
| --- | --- | --- | --- |
| 0 to 0.2 | 553 | 0.0416 | 0.0235 |
| 0.2 to 0.4 | 134 | 0.3032 | 0.209 |
| 0.4 to 0.6 | 72 | 0.4987 | 0.5139 |
| 0.6 to 0.8 | 95 | 0.6957 | 0.8105 |
| 0.8 to 1 | 441 | 0.9529 | 0.9501 |

| Half spread | Sides offered | Taken by that taker | House, a unit taken | House, a side offered |
| --- | --- | --- | --- | --- |
| 0.02 | 1498 | 619 | -0.1413 | -0.0584 |
| 0.04 | 1834 | 569 | -0.1291 | -0.04 |
| 0.06 | 1797 | 506 | -0.1234 | -0.0347 |
| 0.08 | 1741 | 433 | -0.1269 | -0.0316 |
| 0.1 | 1708 | 384 | -0.1217 | -0.0274 |
| 0.15 | 1627 | 285 | -0.1253 | -0.022 |

No half spread in the table stops the taker who knows the next observation: the
house loses between 0.1217 and 0.1413 of the payout on each unit
that taker chooses to take.

The half spread in the settings is 0.06: a setting, to be
judged against this table, and not a measurement.

## SOL-APY-7E: Solana staking return over seven epochs

Proposed: priced and measured here, and not listed or quoted.

- An over and under on `SOL-APY-PERP` summed over 7 epochs.
- It quotes with 20 past cases or more. Each side is offered at
  its probability plus 0.06, and not below 0.03
  or above one less that.
- Measured on 185 windows whose epochs run from 908 to 1098:
  1295 prices.
- Of those prices' windows, YES was paid in 17%.
- The rule scores 0.0397. Even odds every time score 0.25.
- On the windows that begin at epoch 1064 or later alone:
  0.1141, on 203 prices. Of their windows,
  YES was paid in 76%. It rests on few windows.

| Epochs of the window observed | Prices | Brier score |
| --- | --- | --- |
| 0 | 185 | 0.076 |
| 1 | 185 | 0.0672 |
| 2 | 185 | 0.0539 |
| 3 | 185 | 0.038 |
| 4 | 185 | 0.0213 |
| 5 | 185 | 0.0115 |
| 6 | 185 | 0.0102 |

| Probability of YES | Prices | Mean probability | Share that paid YES |
| --- | --- | --- | --- |
| 0 to 0.2 | 1020 | 0.0147 | 0.0137 |
| 0.2 to 0.4 | 66 | 0.3051 | 0.4091 |
| 0.4 to 0.6 | 49 | 0.4962 | 0.6735 |
| 0.6 to 0.8 | 42 | 0.7029 | 0.881 |
| 0.8 to 1 | 118 | 0.9528 | 0.9576 |

| Half spread | Sides offered | Taken by that taker | House, a unit taken | House, a side offered |
| --- | --- | --- | --- | --- |
| 0.02 | 739 | 284 | -0.1783 | -0.0685 |
| 0.04 | 1536 | 247 | -0.1782 | -0.0287 |
| 0.06 | 1516 | 220 | -0.1667 | -0.0242 |
| 0.08 | 1498 | 195 | -0.1691 | -0.022 |
| 0.1 | 1487 | 167 | -0.1639 | -0.0184 |
| 0.15 | 1458 | 118 | -0.1276 | -0.0103 |

No half spread in the table stops the taker who knows the next observation: the
house loses between 0.1276 and 0.1783 of the payout on each unit
that taker chooses to take.

The half spread in the settings is 0.06: a setting, to be
judged against this table, and not a measurement.

## SOL-BURN-RANGE-7E: Solana fee burn over seven epochs, a range of three

Proposed: priced and measured here, and not listed or quoted.

- A range of three on `SOL-REV-PERP` summed over 7 epochs.
- It quotes with 20 past cases or more. Each side is offered at
  its probability plus 0.06, and not below 0.03
  or above one less that.
- Measured on 185 windows whose epochs run from 908 to 1098:
  1295 prices.
- Of those prices' windows, LOW was paid in 49%, MID in 15% and HIGH in 36%.
- The history spans the change of October 2026, when the burn fell to a third.
  The rule works in multiples of the burn, so it reads across the change, and
  the windows that straddle it are in the figures.
- The rule scores 0.216. Even odds every time score 0.6667.
- On the windows that begin at epoch 1064 or later alone:
  0.2899, on 203 prices. Of their windows,
  LOW was paid in 59%, MID in 28% and HIGH in 14%. It rests on few windows.

| Epochs of the window observed | Prices | Brier score |
| --- | --- | --- |
| 0 | 185 | 0.3905 |
| 1 | 185 | 0.321 |
| 2 | 185 | 0.2446 |
| 3 | 185 | 0.1834 |
| 4 | 185 | 0.162 |
| 5 | 185 | 0.1291 |
| 6 | 185 | 0.0815 |

| Probability of a side | Sides priced | Mean probability | Share that was paid |
| --- | --- | --- | --- |
| 0 to 0.2 | 2256 | 0.0287 | 0.0395 |
| 0.2 to 0.4 | 289 | 0.2992 | 0.3253 |
| 0.4 to 0.6 | 213 | 0.4988 | 0.446 |
| 0.6 to 0.8 | 181 | 0.7004 | 0.663 |
| 0.8 to 1 | 946 | 0.9627 | 0.9482 |

| Half spread | Sides offered | Taken by that taker | House, a unit taken | House, a side offered |
| --- | --- | --- | --- | --- |
| 0.02 | 1846 | 671 | -0.1647 | -0.0599 |
| 0.04 | 3106 | 644 | -0.1697 | -0.0352 |
| 0.06 | 3069 | 575 | -0.168 | -0.0315 |
| 0.08 | 3038 | 521 | -0.1536 | -0.0263 |
| 0.1 | 3013 | 483 | -0.147 | -0.0236 |
| 0.15 | 2962 | 398 | -0.1338 | -0.018 |

No half spread in the table stops the taker who knows the next observation: the
house loses between 0.1338 and 0.1697 of the payout on each unit
that taker chooses to take.

The half spread in the settings is 0.06: a setting, to be
judged against this table, and not a measurement.
