package account

import (
	"circuits/position"

	"github.com/consensys/gnark/frontend"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// What a keeper does to a position, and how its member takes what is left
// (docs/collateral_and_makers_spec.md, sections 4.5, 6 and 14).
//
// A keeper is not the member and does not know them. A position is a note of the authority's,
// so anyone who can open it can prove its spend, and what a spend may do is the program's to
// say. The keeper opens the note, reads its terms and its commitment, and writes what the rules
// leave with the same commitment. The commitment names no one, and is different for every
// position, so the keeper learns neither the member nor their other positions.
//
// These circuits say only what the notes hold. Whether the position may be liquidated, how much
// of it closes and what is left are the program's to say: the instruction names the position in
// the clear, and the program and the perps program each run the rules on it.
//
// The instruction also states, in the clear, the position's commitment and the blinding of the
// note the keeper writes, and both are among the public values (position.Stated). So the member
// reads what a keeper left them from the chain, and needs no keeper's word for it.

// Liquidate is a keeper closing part of a position.
//
//	in 0   the position
//	out 0  the position, smaller, with the same commitment and entry, its funding settled
type Liquidate struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Authority     frontend.Variable
	Maker         frontend.Variable
	Market        frontend.Variable
	Side          frontend.Variable
	Lots          frontend.Variable
	Entry         frontend.Variable
	FundingEntry  frontend.Variable
	Margin        frontend.Variable
	// What is left open: its size, the funding index it is settled to, and its margin.
	LotsLeft   frontend.Variable
	FundingNow frontend.Variable
	MarginLeft frontend.Variable
	Deadline   frontend.Variable

	Position gnarksdk.Utxo
	Left     gnarksdk.Utxo

	Commitment frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *Liquidate) Define(api frontend.API) error {
	// The position's terms, and what is left of it, are each hashed on their own first: a
	// Poseidon takes twelve values.
	named := gnarksdk.Poseidon(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry)
	left := gnarksdk.Poseidon(api, c.LotsLeft, c.FundingNow, c.MarginLeft)
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority,
		named, c.Margin, left, c.Deadline, position.Stated(api, c.Commitment, c.Left)))
	api.AssertIsBoolean(c.Side)
	api.AssertIsDifferent(c.Commitment, 0)

	held := position.Note(api, c.Position, c.Ring, c.UsdcAsset, c.Authority,
		position.HeldHash(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry, c.Commitment))
	api.AssertIsEqual(c.Position.Amount, c.Margin)

	after := position.Note(api, c.Left, c.Ring, c.UsdcAsset, c.Authority,
		position.HeldHash(api, c.Maker, c.Market, c.Side, c.LotsLeft, c.Entry, c.FundingNow, c.Commitment))
	api.AssertIsEqual(c.Left.Amount, c.MarginLeft)

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{held},
		[]frontend.Variable{after},
		c.PrivateTxBlinding))
	return nil
}

// End is a keeper closing the whole of a position: a liquidation that leaves nothing open, or a
// winner closed against a maker whose pool has fallen short.
//
//	in 0   the position
//	out 0  a settlement note for the position's commitment, holding what the member is owed
//
// The settlement note is written also when nothing is owed, so that the member can take the
// position off their list.
type End struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Authority     frontend.Variable
	Maker         frontend.Variable
	Market        frontend.Variable
	Side          frontend.Variable
	Lots          frontend.Variable
	Entry         frontend.Variable
	FundingEntry  frontend.Variable
	Margin        frontend.Variable
	// Owed is what the rules leave the member.
	Owed     frontend.Variable
	Deadline frontend.Variable

	Position   gnarksdk.Utxo
	Settlement gnarksdk.Utxo

	Commitment frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *End) Define(api frontend.API) error {
	named := gnarksdk.Poseidon(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry)
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority,
		named, c.Margin, c.Owed, c.Deadline, position.Stated(api, c.Commitment, c.Settlement)))
	api.AssertIsBoolean(c.Side)
	api.AssertIsDifferent(c.Commitment, 0)

	held := position.Note(api, c.Position, c.Ring, c.UsdcAsset, c.Authority,
		position.HeldHash(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry, c.Commitment))
	api.AssertIsEqual(c.Position.Amount, c.Margin)

	settled := position.Note(api, c.Settlement, c.Ring, c.UsdcAsset, c.Authority,
		position.EndHash(api, c.Commitment))
	api.AssertIsEqual(c.Settlement.Amount, c.Owed)

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{held},
		[]frontend.Variable{settled},
		c.PrivateTxBlinding))
	return nil
}

// Claim is a member taking what a keeper's ending of their position left, into their account
// note, and the position off their list.
//
//	in 0   the account note
//	in 1   the settlement note
//	out 0  the account note, with the position's commitment taken off its list
//
// Only the member can make this proof: the settlement note's commitment is of the account's own
// owner and of a close key whose secret the prover knows, and it is on the account's list, in
// the place that is emptied. The pool's own proof conserves USDC, so the account note takes
// exactly what the settlement note held.
type Claim struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Authority     frontend.Variable
	Deadline      frontend.Variable

	Account    gnarksdk.Utxo
	Settlement gnarksdk.Utxo
	After      gnarksdk.Utxo

	List  [position.ListLen]frontend.Variable
	Place [position.ListLen]frontend.Variable

	// CloseSecret opens the position's close key.
	CloseSecret frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *Claim) Define(api frontend.API) error {
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority, c.Deadline))

	member := c.Account.Owner
	before := position.NoteWith(api, c.Account, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, c.List))

	commitment := position.Commitment(api, member, position.CloseKey(api, c.CloseSecret))
	api.AssertIsDifferent(commitment, 0)
	settled := position.Note(api, c.Settlement, c.Ring, c.UsdcAsset, c.Authority,
		position.EndHash(api, commitment))

	// Exactly one place is marked, it holds the commitment, and it is the one emptied.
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
		[]frontend.Variable{before, settled},
		[]frontend.Variable{written},
		c.PrivateTxBlinding))
	return nil
}
