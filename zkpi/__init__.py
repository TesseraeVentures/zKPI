"""The indices of the zKPI markets: read from Solana mainnet, worked out in whole numbers,
and written as a price file the perps services read.

Everything here is for a test on Solana devnet with test tokens that are worth nothing.
`docs/zkpi_plan.md` is the plan, and `configs/zkpi/cards.yaml` holds each index's
methodology card.

Nothing in this package holds a key or sends a transaction. Its RPC client can only ask the
read methods listed in `zkpi.rpc.READ_METHODS`.
"""
