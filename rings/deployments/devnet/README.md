# What a devnet build of the ring is made from

Nothing is here yet. A devnet build of the ring program reads these files from this folder, and
its build stops with the name of the first one that is missing. Ben makes them, with the two
commands in `rings/README.md` under "A devnet build" and in `docs/ring_devnet.md`, section 6. Every one of them is public and is
committed.

| File | What it is | Made by |
|---|---|---|
| `deployment.rs` | the ring program's address, and the authority's owner hash that follows from it | `whether-ring-setup ids` |
| `open_vk.rs`, `fund_vk.rs`, `withdraw_vk.rs`, `open_position_vk.rs`, `close_position_vk.rs`, `margin_vk.rs`, `liquidate_vk.rs`, `end_vk.rs`, `claim_vk.rs`, `audit_vk.rs` | the ten circuits' verifying keys: nine the ring program checks, and `audit`, which an auditor's program checks | the circuits' setup |
| `keys/` | the ten circuits' proving keys, one folder each | the circuits' setup |

Two more files belong here once an instance exists, and neither can be written before Ben has
run the perps program's publisher on devnet:

- `listing.json`: which markets and tenors the ring offers, with each market's number as the
  platform's registry gives it. `whether-ring-setup listing` writes it from the registry, and
  the ring's programs refuse a listing that disagrees with the registry.
- `instance.json`: where the instance is on chain. `whether-ring-setup setup` writes it.

Devnet only, with test tokens. Nothing here is a secret, and no key belongs in this folder.
