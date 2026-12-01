// Package position holds what the ring's circuits share: a position's commitment and data hash,
// a close key, an account note's list, and the checks every note of these transactions passes.
package position

import (
	"github.com/consensys/gnark/frontend"

	spp "github.com/helius-labs/zolana/prover/server/circuits/spp_transaction/shared"

	gnarksdk "github.com/helius-labs/zolana/sdk-libs/gnark-sdk"
)

// CloseDomain separates a close key from every other Poseidon value ("WCLS").
const CloseDomain = 0x57434c53

// SizeOne is one lot as the perps program counts sizes: thousandths. A margin per lot times a
// size is raw USDC times SizeOne.
const SizeOne = 1000

// CloseKey is what a position's data carries of the secret that closes it.
func CloseKey(api frontend.API, secret frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, CloseDomain, secret)
}

// Note asserts u is a note of the perps ring (ring, the field of the program's id), of the asset,
// owned by the owner hash, with the data hash and no ring data, and returns its hash. Pinning
// every output to the ring keeps the authority's notes where only the program can spend them.
func Note(api frontend.API, u gnarksdk.Utxo, ring, asset, owner, dataHash frontend.Variable) frontend.Variable {
	return NoteWith(api, u, ring, asset, owner, dataHash, 0)
}

// NoteWith is Note for a note that carries ring data. Only a member's account note does: its
// ring data is the hash of the list of positions the member has open (ListHash). Every other
// note of the ring has none, and every circuit of the ring says which it is for each note it
// moves, so a note with ring data can only come from a circuit that writes an account note.
func NoteWith(api frontend.API, u gnarksdk.Utxo, ring, asset, owner, dataHash, ringData frontend.Variable) frontend.Variable {
	api.AssertIsEqual(u.Domain, spp.UtxoDomain)
	api.AssertIsEqual(u.RingProgramID, ring)
	api.AssertIsEqual(u.RingDataHash, ringData)
	api.AssertIsEqual(u.Asset, asset)
	api.AssertIsEqual(u.Owner, owner)
	api.AssertIsEqual(u.DataHash, dataHash)
	return u.Hash(api)
}

// AccountDomain separates an account note's ring data from every other Poseidon value ("WACC").
const AccountDomain = 0x57414343

// MemberDomain separates a member's tag from every other Poseidon value ("WMEM").
const MemberDomain = 0x574d454d

// ListLen is how many positions one account holds at once.
const ListLen = 16

// ListHash is an account note's ring data: the list of the commitments of the positions its
// member has open, zero for an empty place. It is never zero itself, so it tells an account note
// from a plain one.
func ListHash(api frontend.API, list [ListLen]frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, AccountDomain,
		gnarksdk.Poseidon(api, list[:ListLen/2]...),
		gnarksdk.Poseidon(api, list[ListLen/2:]...))
}

// EmptyList is the list of an account with no position open.
func EmptyList() [ListLen]frontend.Variable {
	var list [ListLen]frontend.Variable
	for i := range list {
		list[i] = 0
	}
	return list
}

// Account asserts u is an account note of the perps ring, in the asset, and returns its hash.
// Its owner and its list are whatever the note says: a circuit that changes neither compares
// them between the note it spends and the note it writes.
func Account(api frontend.API, u gnarksdk.Utxo, ring, asset frontend.Variable) frontend.Variable {
	api.AssertIsDifferent(u.RingDataHash, 0)
	return NoteWith(api, u, ring, asset, u.Owner, 0, u.RingDataHash)
}

// PlainIf asserts, when used is one, that u is a plain note in the asset: no data and no ring
// data, in the perps ring or outside every ring. It returns the note's hash, or zero when used is
// zero, which is what an empty slot of a transaction hashes to. A plain note is what a member
// brings into an account and what they take out of one.
func PlainIf(api frontend.API, used frontend.Variable, u gnarksdk.Utxo, ring, asset frontend.Variable) frontend.Variable {
	api.AssertIsBoolean(used)
	api.AssertIsEqual(api.Mul(used, api.Sub(u.Domain, spp.UtxoDomain)), 0)
	api.AssertIsEqual(api.Mul(used, u.RingProgramID, api.Sub(u.RingProgramID, ring)), 0)
	api.AssertIsEqual(api.Mul(used, u.RingDataHash), 0)
	api.AssertIsEqual(api.Mul(used, u.DataHash), 0)
	api.AssertIsEqual(api.Mul(used, api.Sub(u.Asset, asset)), 0)
	return api.Mul(used, u.Hash(api))
}

// Plain is PlainIf for a note that is always there.
func Plain(api frontend.API, u gnarksdk.Utxo, ring, asset frontend.Variable) frontend.Variable {
	return PlainIf(api, 1, u, ring, asset)
}

// HeldDomain separates the data hash of a position under the collateral rules from every other
// Poseidon value ("WPO2").
const HeldDomain = 0x57504f32

// CommitDomain separates a position's commitment from every other Poseidon value ("WCMT").
const CommitDomain = 0x57434d54

// Commitment is what a position's data carries of its member and its close key together. It
// is different for every position, because the close key is, so it names no one and links no
// two positions. It is what the member's list holds for the position.
func Commitment(api frontend.API, owner, closeKey frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, CommitDomain, owner, closeKey)
}

// HeldHash is the data hash of a position under the collateral rules: its maker, the market and
// tenor, the side (0 long, 1 short), the size, the entry price and the market's funding index
// when it was last settled (each as value + 2^63), and its commitment. Its margin is the note's
// amount.
func HeldHash(api frontend.API, maker, market, side, lots, entry, fundingEntry, commitment frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, HeldDomain, maker, market, side, lots, entry, fundingEntry, commitment)
}

// EndDomain separates the data hash of a settlement note from every other Poseidon value
// ("WEND").
const EndDomain = 0x57454e44

// EndHash is the data hash of a settlement note: what a position left its member when a keeper
// ended it, which only the position's member can claim. Its amount is what is owed, and may be
// nothing.
func EndHash(api frontend.API, commitment frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, EndDomain, commitment)
}

// KpiDomain separates the data hash of a program/kpi contract note (binary, range, or slope
// option) from every other Poseidon value ("WKPI").
const KpiDomain = 0x574b5049

// ContractHash is the data hash of a program/kpi contract stake held by the ring authority:
// the contract account, the maker key, the side (0, 1, or 2), the unit count, the taker cost
// paid into escrow in raw USDC, and the member's unique commitment.
func ContractHash(api frontend.API, contract, maker, side, units, cost, commitment frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, KpiDomain, contract, maker, side, units, cost, commitment)
}

// Stated is what an instruction says in the clear of a note of the authority's it writes, beyond
// the note's terms and its amount: the position's commitment and the note's blinding
// (docs/collateral_and_makers_spec.md, section 17). Every circuit that writes a position's note
// or a settlement note takes it among its public values, so the instruction's words are the
// note's own and anyone can open the note from them. The pool's own proof derives the blinding,
// so no one chooses it.
func Stated(api frontend.API, commitment frontend.Variable, written gnarksdk.Utxo) frontend.Variable {
	return gnarksdk.Poseidon(api, commitment, written.Blinding)
}

// OwnerHash is the pool's owner hash of a key (by its hash) and a nullifier secret.
func OwnerHash(api frontend.API, keyHash, nullifierSecret frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, keyHash, gnarksdk.Poseidon(api, nullifierSecret))
}

// Nullifier is the pool's nullifier of a note: what its spend publishes. It is made of the
// note's hash, its blinding and its owner's nullifier secret, as the pool's own circuits make it.
func Nullifier(api frontend.API, hash, blinding, nullifierSecret frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, hash, blinding, nullifierSecret)
}

// MemberTag is the public value an account is registered under. Only who knows the nullifier
// secret of an owner hash can work it out, and it is one value per owner hash.
func MemberTag(api frontend.API, owner, nullifierSecret frontend.Variable) frontend.Variable {
	return gnarksdk.Poseidon(api, MemberDomain, owner, nullifierSecret)
}

// Below asserts 0 <= v < bound, for a bound of at most 2^bits.
func Below(api frontend.API, v frontend.Variable, bound int, bits int) {
	api.ToBinary(v, bits)
	api.ToBinary(api.Sub(bound-1, v), bits)
}
