package account

import (
	"circuits/position"

	"github.com/consensys/gnark/frontend"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// Audit shows an auditor a member's account note without spending it
// (docs/collateral_and_makers_spec.md, sections 17.12 and 17.13). No instruction carries its
// proof: the auditor's own program checks it, off the chain.
//
// What it says: the note is an account note of the perps ring, in the asset, in the tree with
// TreeID, owned by Owner, with ListHash for its list. It is in the pool's tree at UtxoRoot, and
// Nullifier is its nullifier, which the nullifier tree at NullifierRoot does not hold. The note's
// amount, which is the member's free balance, stays private.
//
// It is sound only with what the auditor then reads from the chain, as Helius's own check of a
// read is: both roots are in the tree account's histories, and no nullifier account exists for
// Nullifier. The second is why the nullifier is public. A spend's nullifier waits in a queue
// before it reaches the nullifier tree, and until then only its account shows the spend.
//
// Owner is opened to the member's nullifier secret, so Nullifier is the note's one nullifier and
// not a value the prover chose. Challenge is the auditor's value, which the proof carries so it
// is made for one auditor.
type Audit struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	Ring          frontend.Variable
	UsdcAsset     frontend.Variable
	Challenge     frontend.Variable
	Nullifier     frontend.Variable
	UtxoRoot      frontend.Variable
	NullifierRoot frontend.Variable

	Account gnarksdk.Utxo

	// The opening of the member's owner hash: the hash of their key, and their nullifier secret.
	KeyHash         frontend.Variable
	NullifierSecret frontend.Variable

	Read gnarksdk.UtxoRead
}

func (c *Audit) Define(api frontend.API) error {
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		c.Ring, c.UsdcAsset, c.Account.Owner, c.Account.RingDataHash, c.Account.TreeID,
		c.Challenge, c.Nullifier, c.UtxoRoot, c.NullifierRoot))

	hash := position.Account(api, c.Account, c.Ring, c.UsdcAsset)
	api.AssertIsEqual(c.Account.Owner, position.OwnerHash(api, c.KeyHash, c.NullifierSecret))
	api.AssertIsEqual(c.Nullifier, position.Nullifier(api, hash, c.Account.Blinding, c.NullifierSecret))
	c.Read.Assert(api, hash, c.UtxoRoot, c.Nullifier, c.NullifierRoot)
	return nil
}
