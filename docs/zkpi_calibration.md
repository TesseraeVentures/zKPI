# zKPI calibration: collars, moves and margins from measured history

Written by `python -m zkpi calibrate`. Every figure is measured.
The collars are the ones on the cards, which Ben has approved.

All of it is for a test on Solana devnet with test tokens that are worth nothing.

## What it was measured on

- History from epoch 880. The collars are set from all of it.
- Today's rules from epoch 1064. Moves and margins are measured from there, on an
  average started fresh at that epoch.
- An epoch is 432,000 slots. Until August 2026 that was about two days. Since October
  2026 it is about a day, so a figure "an epoch" from before then covers about twice
  the time.
- Before the first epoch under today's rules, every validator's vote was a transaction
  and paid a base fee, so the burn was about three times what it is now.
- Past epochs are from Trillium (CC BY 4.0, "Fueled By Trillium | Solana"). Its burn
  is signatures times 2,500 lamports, which is the fee part alone. The reader's own
  burn is the fall in supply, which also counts anything else the chain destroys. The
  two are compared as the reader's epochs come in.

## The collars the history gives

Each holds twice the range the index covered: half the range again below its lowest
value and half again above its highest, never below zero, rounded outward to two
figures.

| Market | Unit | Lowest | Highest | Floor | Cap | Index now | Where it sits |
| --- | --- | --- | --- | --- | --- | --- | --- |
| SOL-REV-PERP | SOL an epoch | 419.188295 | 1711.264658 | 0 | 2400 | 427.336257 | 18% of the way up |
| JITO-MEV-PERP | SOL an epoch | 1175.761013 | 7210.957038 | 0 | 11000 | 1478.442565 | 13% of the way up |
| SOL-APY-PERP | percent a year | 4.930041 | 6.393249 | 4.1 | 7.2 | 5.044975 | 30% of the way up |

## Moves and margins

The move is the spread of the index's change in one step. The margin move is the
larger of it and 0.01 of the index. Maintenance is
5 margin moves and initial margin 20.

| Market | Steps | Move | 99th percentile step | Largest step | Margin move | Maintenance | Share of the index | Initial | Share of the index | Covers the 99th | Covers the largest |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| SOL-REV-PERP | 34 | 11.022502 | 25.200116 | 25.200116 | 11.022502 (the measured move) | 55.11251 | 12.9% | 220.45004 | 51.6% | yes | yes |
| JITO-MEV-PERP | 34 | 56.902942 | 137.53766 | 137.53766 | 56.902942 (the measured move) | 284.51471 | 19.2% | 1138.05884 | 77.0% | yes | yes |
| SOL-APY-PERP | 34 | 0.006674 | 0.014713 | 0.014713 | 0.050449 (the share of the index) | 0.252245 | 5.0% | 1.00898 | 20.0% | yes | yes |

Where the measured move is the larger, initial margin is more than the 20% of the
index the specification starts from, and the most a position can be geared is the
index divided by the initial margin. That is the specification's own rule: a market
whose moves are too large for the margin starts with less leverage.

The specification asks for at least twelve months of history under one set of rules.
There are 34 steps under
today's. The moves above rest on that, and should be measured again as epochs come in.

## The roll

The roll is the part of the next step that can be seen coming, which funding takes
back from whoever would gain it. Scored on the same steps: what is left of a step
with no roll, and with a roll that expects the next observation to equal the last.

| Market | Left with no roll | Left with persistence | Share of the step cancelled | The price file uses |
| --- | --- | --- | --- | --- |
| SOL-REV-PERP | 11.317199 | 11.509636 | -3% | none |
| JITO-MEV-PERP | 56.902958 | 60.703309 | -14% | none |
| SOL-APY-PERP | 0.006964 | 0.006378 | 16% | persistence |

A share below zero means persistence made the step harder to see coming, and the
price file publishes no roll for that market.
