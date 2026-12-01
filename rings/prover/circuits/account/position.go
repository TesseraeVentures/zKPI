package account

import (
	"circuits/position"

	"github.com/consensys/gnark/frontend"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// OpenPosition is a member opening a position, from flat, out of their account note
// (docs/collateral_and_makers_spec.md, section 14).
//
//	in 0   the account note
//	out 0  the position: the margin, in USDC, owned by the program's authority, its data naming
//	       its maker, the market, the side, the size, the entry price, the funding index and
//	       the position's commitment
//	out 1  the account note, with the commitment in a place of its list that was empty
//
// The position cannot be made without the list taking it: that is what lets a member prove
// later that a list of positions is all of theirs. The commitment may not be on the list
// already, so no two places ever stand for one position.
//
// The pool's own proof over the same private transaction hash conserves USDC and checks that the
// member's hidden key signed. So what the account is left with is its balance less the margin
// and less whatever the transaction pays out of the pool, which is the taker fee. The program
// gives the public values after the perps program has filled: the maker, the market, the side
// and the size are that fill's, the price is the member's limit, and the funding index and the
// margin per lot are the market's terms'.
//
// The instruction states the position's commitment and its note's blinding in the clear, and
// they are among the public values (position.Stated), so anyone can open the note it writes.
type OpenPosition struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Authority     frontend.Variable
	Maker         frontend.Variable
	Market        frontend.Variable
	Side          frontend.Variable
	Lots          frontend.Variable
	Price         frontend.Variable
	FundingEntry  frontend.Variable
	MarginPerLot  frontend.Variable
	Deadline      frontend.Variable

	Account  gnarksdk.Utxo
	Position gnarksdk.Utxo
	After    gnarksdk.Utxo

	// List is the account's list before the trade, and Place marks the one place the position's
	// commitment goes into: one for that place and zero for every other.
	List  [position.ListLen]frontend.Variable
	Place [position.ListLen]frontend.Variable

	// CloseKey is Poseidon(CloseDomain, a secret the member keeps).
	CloseKey frontend.Variable
	// MarginRemainder is what rounding the margin up to a whole raw USDC added, in thousandths.
	MarginRemainder frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *OpenPosition) Define(api frontend.API) error {
	member := c.Account.Owner
	commitment := position.Commitment(api, member, c.CloseKey)
	// An empty place holds zero, so a commitment of zero would be a position on no list.
	api.AssertIsDifferent(commitment, 0)

	// The position's terms are hashed on their own first: a Poseidon takes twelve values.
	terms := gnarksdk.Poseidon(api, c.Maker, c.Market, c.Side, c.Lots, c.Price, c.FundingEntry)
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority,
		terms, c.MarginPerLot, c.Deadline, position.Stated(api, commitment, c.Position)))
	api.AssertIsBoolean(c.Side)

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

	held := position.Note(api, c.Position, c.Ring, c.UsdcAsset, c.Authority,
		position.HeldHash(api, c.Maker, c.Market, c.Side, c.Lots, c.Price, c.FundingEntry, commitment))
	// The margin: margin per lot × size / SizeOne, rounded up, as the rules' own `requirement`.
	// The program gives a size of at most 2^24 and a margin per lot below 2^63, and the pool's
	// proof holds every amount to 64 bits, so nothing wraps.
	position.Below(api, c.MarginRemainder, position.SizeOne, 10)
	api.AssertIsEqual(api.Mul(c.Position.Amount, position.SizeOne),
		api.Add(api.Mul(c.MarginPerLot, c.Lots), c.MarginRemainder))

	written := position.NoteWith(api, c.After, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, after))

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{before},
		[]frontend.Variable{held, written},
		c.PrivateTxBlinding))
	return nil
}

// ClosePosition is a member closing the whole of a position into their account note
// (docs/collateral_and_makers_spec.md, sections 14 and 16).
//
//	in 0   the account note
//	in 1   the position
//	out 0  the account note, with the position's commitment taken off its list
//
// Only the member can make this proof. The position's commitment is of the account's own owner
// and of a close key whose secret the prover knows, and it is on the account's list, in the
// place that is emptied. The member's key also signs the pool's transaction, which the pool's
// own proof checks.
//
// The circuit says nothing of what the close pays. The program names the position in the clear:
// its maker, market, side, size, entry, funding index and margin, which were public when it
// opened. The perps program runs the rules on those and moves the profit or the loss and the
// fee between its accounts and the ring's till, and the till must end as it began. The pool's
// proof conserves USDC over the two notes in, the note out and that public amount. So the
// account note written holds what the account held, plus what the rules pay the member, less
// the fee, and no other amount can stand.
type ClosePosition struct {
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
	Deadline      frontend.Variable

	Account  gnarksdk.Utxo
	Position gnarksdk.Utxo
	After    gnarksdk.Utxo

	// List is the account's list before the close, and Place marks the one place that holds the
	// position's commitment: one for that place and zero for every other.
	List  [position.ListLen]frontend.Variable
	Place [position.ListLen]frontend.Variable

	// CloseSecret opens the position's close key.
	CloseSecret frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *ClosePosition) Define(api frontend.API) error {
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority,
		c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry, c.Margin, c.Deadline))
	api.AssertIsBoolean(c.Side)

	member := c.Account.Owner
	before := position.NoteWith(api, c.Account, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, c.List))

	commitment := position.Commitment(api, member, position.CloseKey(api, c.CloseSecret))
	api.AssertIsDifferent(commitment, 0)
	held := position.Note(api, c.Position, c.Ring, c.UsdcAsset, c.Authority,
		position.HeldHash(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry, commitment))
	api.AssertIsEqual(c.Position.Amount, c.Margin)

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
		[]frontend.Variable{before, held},
		[]frontend.Variable{written},
		c.PrivateTxBlinding))
	return nil
}

// Margin is a member adding margin to a position from their account note, or taking margin out
// of it into the account note (docs/collateral_and_makers_spec.md, sections 4.2 and 14).
//
//	in 0   the account note
//	in 1   the position
//	out 0  the position, with the same data and the new margin
//	out 1  the account note, with the same list
//
// Only the member can make this proof: the position's commitment is of the account's own owner
// and of a close key whose secret the prover knows. The position keeps its commitment, its
// entry and its funding index. The pool's own proof conserves USDC over the four notes, so what
// the position gains the account loses.
//
// Whether a removal is allowed is the program's to say. The instruction names the position and
// both margins in the clear, and the program runs the rules' own function on them at the
// market's terms and mark. It also states the position's commitment and the blinding of the
// note written, which are among the public values (position.Stated).
type Margin struct {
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
	MarginBefore  frontend.Variable
	MarginAfter   frontend.Variable
	Deadline      frontend.Variable

	Account       gnarksdk.Utxo
	Position      gnarksdk.Utxo
	PositionAfter gnarksdk.Utxo
	After         gnarksdk.Utxo

	// CloseSecret opens the position's close key.
	CloseSecret frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *Margin) Define(api frontend.API) error {
	member := c.Account.Owner
	commitment := position.Commitment(api, member, position.CloseKey(api, c.CloseSecret))
	api.AssertIsDifferent(commitment, 0)

	// The position's terms are hashed on their own first: a Poseidon takes twelve values.
	terms := gnarksdk.Poseidon(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry)
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Authority,
		terms, c.MarginBefore, c.MarginAfter, c.Deadline,
		position.Stated(api, commitment, c.PositionAfter)))
	api.AssertIsBoolean(c.Side)

	before := position.Account(api, c.Account, c.Ring, c.UsdcAsset)
	data := position.HeldHash(api, c.Maker, c.Market, c.Side, c.Lots, c.Entry, c.FundingEntry, commitment)
	held := position.Note(api, c.Position, c.Ring, c.UsdcAsset, c.Authority, data)
	api.AssertIsEqual(c.Position.Amount, c.MarginBefore)
	heldAfter := position.Note(api, c.PositionAfter, c.Ring, c.UsdcAsset, c.Authority, data)
	api.AssertIsEqual(c.PositionAfter.Amount, c.MarginAfter)

	written := position.NoteWith(api, c.After, c.Ring, c.UsdcAsset, member, 0, c.Account.RingDataHash)

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{before, held},
		[]frontend.Variable{heldAfter, written},
		c.PrivateTxBlinding))
	return nil
}
