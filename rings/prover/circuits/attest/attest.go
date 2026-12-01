// Package attest holds the zk-TEE's epoch circuit (docs/zk_tee.md): proof that a maker's quoting
// key was made inside an approved build of an enclave, bound by that enclave to the risk bounds
// and the expiry it is registered with, without showing which build or the attestation itself.
//
// On the devnet test the attestation is simulated: an attester's EdDSA key on BN254's twisted
// Edwards curve signs it in place of Intel's or AMD's, and says so wherever it is shown.
//
// The one public input is the Poseidon hash of everything the program checks the proof against,
// which the program puts together itself:
//
//	Poseidon(
//	    Poseidon(MakerHi, MakerLo, QuoterHi, QuoterLo),
//	    Poseidon(Bounds...), Poseidon(Caps...),
//	    ExpiresSlot, Nonce, BuildsRoot, AttesterX, AttesterY)
//
// A 32-byte key is two field elements: its first 16 bytes and its last 16, each big-endian.
package attest

import (
	"github.com/consensys/gnark/frontend"
	"github.com/consensys/gnark/std/algebra/native/twistededwards"
	"github.com/consensys/gnark/std/hash/mimc"
	"github.com/consensys/gnark/std/signature/eddsa"

	tedwards "github.com/consensys/gnark-crypto/ecc/twistededwards"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// Depth of the tree of approved builds: up to 2^Depth of them.
const Depth = 8

// The risk bounds, in this order, each a whole number under 2^64:
//
//	MostJump    how far one update may move a market's fair value, in thousandths of the half
//	            spread it had before
//	LeastSpread how far one update may narrow a market's half spread, as the least share of the
//	            one before it may keep, in thousandths
//	MostStale   the longest staleness, in slots, an update may give a market's price
const (
	MostJump = iota
	LeastSpread
	MostStale
	NBounds
)

// Domains keep each hash apart from every other the program and the rings make.
const (
	ReportDomain = 0x7a6b746565_01 // "zktee" 01: the report data the enclave binds its key with
	SignDomain   = 0x7a6b746565_02 // the message the attester signs
	LeafDomain   = 0x7a6b746565_03 // a leaf of the approved builds' tree
)

// Epoch is the circuit.
type Epoch struct {
	PublicInputHash frontend.Variable `gnark:",public"`

	MakerHi, MakerLo   frontend.Variable
	QuoterHi, QuoterLo frontend.Variable
	Bounds             [NBounds]frontend.Variable
	Caps               [NBounds]frontend.Variable
	ExpiresSlot        frontend.Variable
	Nonce              frontend.Variable
	BuildsRoot         frontend.Variable
	Attester           eddsa.PublicKey

	// The attestation, which never leaves the desk: the build's measurement, as a field
	// element, the time it was made, and the attester's signature over it.
	Measurement frontend.Variable
	AttestedAt  frontend.Variable
	Signature   eddsa.Signature

	// The measurement's place in the approved builds' tree: a sibling each level, from the
	// leaf up, and the bits of its index, the lowest first.
	Path  [Depth]frontend.Variable
	Index [Depth]frontend.Variable
}

// ReportData is what the enclave puts in its attestation's report data: its session key bound
// to the maker, the bounds, the expiry and the nonce.
func ReportData(api frontend.API, c *Epoch) frontend.Variable {
	return gnarksdk.Poseidon(api, ReportDomain, c.MakerHi, c.MakerLo, c.QuoterHi, c.QuoterLo,
		gnarksdk.Poseidon(api, c.Bounds[:]...), c.ExpiresSlot, c.Nonce)
}

func (c *Epoch) Define(api frontend.API) error {
	// 1. the public input is the hash of what the program checks
	api.AssertIsEqual(c.PublicInputHash, gnarksdk.Poseidon(api,
		gnarksdk.Poseidon(api, c.MakerHi, c.MakerLo, c.QuoterHi, c.QuoterLo),
		gnarksdk.Poseidon(api, c.Bounds[:]...),
		gnarksdk.Poseidon(api, c.Caps[:]...),
		c.ExpiresSlot, c.Nonce, c.BuildsRoot, c.Attester.A.X, c.Attester.A.Y))

	// 2. the attester signed this measurement with this report data
	curve, err := twistededwards.NewEdCurve(api, tedwards.BN254)
	if err != nil {
		return err
	}
	hasher, err := mimc.NewMiMC(api)
	if err != nil {
		return err
	}
	message := gnarksdk.Poseidon(api, SignDomain, c.Measurement, ReportData(api, c), c.AttestedAt)
	if err := eddsa.Verify(curve, c.Signature, message, c.Attester, &hasher); err != nil {
		return err
	}

	// 3. the measurement is one of the approved builds
	node := gnarksdk.Poseidon(api, LeafDomain, c.Measurement)
	for level := 0; level < Depth; level++ {
		api.AssertIsBoolean(c.Index[level])
		left := api.Select(c.Index[level], c.Path[level], node)
		right := api.Select(c.Index[level], node, c.Path[level])
		node = gnarksdk.Poseidon(api, left, right)
	}
	api.AssertIsEqual(node, c.BuildsRoot)

	// 4. each bound is within the platform's cap: the jump and the staleness at most their
	// caps, the share of the spread kept at least its cap. The comparison is over the whole
	// field, and the program gives every bound and cap as a 64-bit whole number, so no range
	// check is needed and the proof carries no commitment.
	api.AssertIsLessOrEqual(c.Bounds[MostJump], c.Caps[MostJump])
	api.AssertIsLessOrEqual(c.Caps[LeastSpread], c.Bounds[LeastSpread])
	api.AssertIsLessOrEqual(c.Bounds[MostStale], c.Caps[MostStale])
	return nil
}
