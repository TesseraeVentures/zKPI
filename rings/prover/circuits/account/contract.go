package account

import (
	"circuits/position"

	"github.com/consensys/gnark/frontend"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// EnterContract is a member entering a program/kpi contract (binary over/under, 3-bucket range,
// or capped slope option) out of their shielded account note.
//
//	in 0   the account note
//	out 0  the contract note: amount 0, owned by the program's authority, its data naming the
//	       contract account, maker, side (0, 1 or 2), units, taker cost paid into escrow, and
//	       the member's unique commitment
//	out 1  the account note, with the commitment placed into an empty slot of its list
//
// The USDC cost and fee leave the shielded pool into the ring's till via the pool's own
// transaction proof (conserving USDC: Account.Amount - After.Amount == cost + fee), and the
// ring program invokes program/kpi's EnterRing to move cost into escrow and fee into treasury.
type EnterContract struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Authority     frontend.Variable
	Contract      frontend.Variable
	Maker         frontend.Variable
	Side          frontend.Variable
	Units         frontend.Variable
	Cost          frontend.Variable
	Deadline      frontend.Variable

	Account      gnarksdk.Utxo
	ContractNote gnarksdk.Utxo
	After        gnarksdk.Utxo

	List  [position.ListLen]frontend.Variable
	Place [position.ListLen]frontend.Variable

	CloseKey frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *EnterContract) Define(api frontend.API) error {
	member := c.Account.Owner
	commitment := position.Commitment(api, member, c.CloseKey)
	api.AssertIsDifferent(commitment, 0)
	// Side is 0, 1, or 2 (binary NO/YES, range LOW/MID/HIGH, slope LOW/HIGH).
	position.Below(api, c.Side, 3, 2)

	terms := gnarksdk.Poseidon(api, c.Contract, c.Maker, c.Side, c.Units, c.Cost)
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority,
		terms, c.Deadline, position.Stated(api, commitment, c.ContractNote)))

	before := position.NoteWith(api, c.Account, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, c.List))

	// Exactly one place is marked, it was empty, and the commitment is nowhere on the list.
	var after [position.ListLen]frontend.Variable
	marked := frontend.Variable(0)
	taken := frontend.Variable(0)
	for i := range c.List {
		api.AssertIsBoolean(c.Place[i])
		api.AssertIsDifferent(c.List[i], commitment)
		marked = api.Add(marked, c.Place[i])
		taken = api.Add(taken, api.Mul(c.Place[i], c.List[i]))
		after[i] = api.Add(c.List[i], api.Mul(c.Place[i], commitment))
	}
	api.AssertIsEqual(marked, 1)
	api.AssertIsEqual(taken, 0)

	held := position.Note(api, c.ContractNote, c.Ring, c.UsdcAsset, c.Authority,
		position.ContractHash(api, c.Contract, c.Maker, c.Side, c.Units, c.Cost, commitment))
	// The contract's backing USDC sits in program/kpi's Escrow, not in this note.
	api.AssertIsEqual(c.ContractNote.Amount, 0)

	written := position.NoteWith(api, c.After, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, after))

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{before},
		[]frontend.Variable{held, written},
		c.PrivateTxBlinding))
	return nil
}

// ClaimContract is a member claiming a settled contract or refunding a timed-out contract back
// into their shielded account note.
//
//	in 0   the account note
//	in 1   the authority-owned contract note (nullified so it can never be claimed twice)
//	out 0  the account note, with the commitment removed from its list
//
// The ring program invokes program/kpi's ClaimRing (or RefundRing) first to release the settled
// payout (or refund) into the ring's till, then runs the pool's transaction depositing that
// exact amount into the updated account note. Even when the payout is 0 (a losing binary), this
// proof nullifies the contract note and frees the member's list slot.
type ClaimContract struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Authority     frontend.Variable
	Contract      frontend.Variable
	Maker         frontend.Variable
	Side          frontend.Variable
	Units         frontend.Variable
	Cost          frontend.Variable
	Deadline      frontend.Variable

	Account      gnarksdk.Utxo
	ContractNote gnarksdk.Utxo
	After        gnarksdk.Utxo

	List  [position.ListLen]frontend.Variable
	Place [position.ListLen]frontend.Variable

	CloseSecret frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *ClaimContract) Define(api frontend.API) error {
	position.Below(api, c.Side, 3, 2)
	terms := gnarksdk.Poseidon(api, c.Contract, c.Maker, c.Side, c.Units, c.Cost)
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority, terms, c.Deadline))

	member := c.Account.Owner
	before := position.NoteWith(api, c.Account, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, c.List))

	commitment := position.Commitment(api, member, position.CloseKey(api, c.CloseSecret))
	api.AssertIsDifferent(commitment, 0)
	held := position.Note(api, c.ContractNote, c.Ring, c.UsdcAsset, c.Authority,
		position.ContractHash(api, c.Contract, c.Maker, c.Side, c.Units, c.Cost, commitment))
	api.AssertIsEqual(c.ContractNote.Amount, 0)

	var after [position.ListLen]frontend.Variable
	marked := frontend.Variable(0)
	off := frontend.Variable(0)
	for i := range c.List {
		api.AssertIsBoolean(c.Place[i])
		marked = api.Add(marked, c.Place[i])
		off = api.Add(off, api.Mul(c.Place[i], api.Sub(c.List[i], commitment)))
		after[i] = api.Sub(c.List[i], api.Mul(c.Place[i], commitment))
	}
	api.AssertIsEqual(marked, 1)
	api.AssertIsEqual(off, 0)

	written := position.NoteWith(api, c.After, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, after))

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{before, held},
		[]frontend.Variable{written},
		c.PrivateTxBlinding))
	return nil
}
