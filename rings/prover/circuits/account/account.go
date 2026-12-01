// Package account holds the three circuits that move a member's account note without touching
// a position (docs/collateral_and_makers_spec.md, section 14).
//
// A member has one account note in the perps ring. Its amount is their free balance and its ring
// data is the hash of the list of positions they have open. These circuits make it, add to it and
// take from it. None of them changes the list.
//
//	Open      in 0   a plain note of the member
//	          out 0  the account note, with an empty list
//	Fund      in 0   the account note
//	          in 1   a plain note of the member
//	          out 0  the account note, with the same list
//	Withdraw  in 0   the account note
//	          out 0  the account note, with the same list
//	          out 1  a plain note, or nothing when the amount leaves the pool
//
// The pool's own proof over the same private transaction hash conserves USDC, checks that the
// member's hidden key signed, and holds every amount to 64 bits. So these circuits say nothing of
// amounts: what a member moves in and out of their own account is theirs.
package account

import (
	"circuits/position"

	"github.com/consensys/gnark/frontend"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// Open makes a member's account note. The program registers Tag in the same instruction and
// refuses a tag it has seen, so a member has one account.
type Open struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Tag           frontend.Variable

	Funding gnarksdk.Utxo
	Account gnarksdk.Utxo

	// The opening of the member's owner hash: the hash of their key, and their nullifier secret.
	KeyHash         frontend.Variable
	NullifierSecret frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *Open) Define(api frontend.API) error {
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset, c.Tag))

	member := c.Funding.Owner
	api.AssertIsEqual(member, position.OwnerHash(api, c.KeyHash, c.NullifierSecret))
	api.AssertIsEqual(c.Tag, position.MemberTag(api, member, c.NullifierSecret))

	funding := position.Plain(api, c.Funding, c.Ring, c.UsdcAsset)
	made := position.NoteWith(api, c.Account, c.Ring, c.UsdcAsset, member, 0,
		position.ListHash(api, position.EmptyList()))

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{funding},
		[]frontend.Variable{made},
		c.PrivateTxBlinding))
	return nil
}

// Fund adds a plain note of the member to their account note.
type Fund struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable

	Account gnarksdk.Utxo
	Funding gnarksdk.Utxo
	After   gnarksdk.Utxo

	PrivateTxBlinding frontend.Variable
}

func (c *Fund) Define(api frontend.API) error {
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset))

	before := position.Account(api, c.Account, c.Ring, c.UsdcAsset)
	api.AssertIsEqual(c.Funding.Owner, c.Account.Owner)
	funding := position.Plain(api, c.Funding, c.Ring, c.UsdcAsset)
	after := position.NoteWith(api, c.After, c.Ring, c.UsdcAsset, c.Account.Owner, 0, c.Account.RingDataHash)

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{before, funding},
		[]frontend.Variable{after},
		c.PrivateTxBlinding))
	return nil
}

// Withdraw takes USDC out of a member's account note: into a plain note, or out of the pool.
type Withdraw struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	PrivateTxHash frontend.Variable
	Ring          frontend.Variable
	UsdcAsset     frontend.Variable

	Account gnarksdk.Utxo
	After   gnarksdk.Utxo
	// Paid is the plain note the amount goes into, and HasPaid whether there is one. Without
	// one the transaction's second slot is empty and the amount is a public withdrawal.
	Paid    gnarksdk.Utxo
	HasPaid frontend.Variable

	PrivateTxBlinding frontend.Variable
}

func (c *Withdraw) Define(api frontend.API) error {
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.PrivateTxHash, c.Ring, c.UsdcAsset))

	before := position.Account(api, c.Account, c.Ring, c.UsdcAsset)
	after := position.NoteWith(api, c.After, c.Ring, c.UsdcAsset, c.Account.Owner, 0, c.Account.RingDataHash)
	paid := position.PlainIf(api, c.HasPaid, c.Paid, c.Ring, c.UsdcAsset)

	api.AssertIsEqual(c.PrivateTxHash, gnarksdk.PrivateTxHash(api,
		[]frontend.Variable{before},
		[]frontend.Variable{after, paid},
		c.PrivateTxBlinding))
	return nil
}
