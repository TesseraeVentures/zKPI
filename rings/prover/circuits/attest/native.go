package attest

import (
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"math/big"

	"github.com/consensys/gnark-crypto/ecc/bn254/fr"
	"github.com/consensys/gnark-crypto/ecc/bn254/twistededwards/eddsa"
	"github.com/consensys/gnark-crypto/hash"
	"github.com/iden3/go-iden3-crypto/poseidon"

	tedwards "github.com/consensys/gnark-crypto/ecc/twistededwards"
)

// The same hashes outside the circuit, as the off-chain tools and the tests make them. The
// circuit's Poseidon is light_poseidon's, which is iden3's.

// Hash is Poseidon over field elements.
func Hash(inputs ...*big.Int) (*big.Int, error) {
	return poseidon.Hash(inputs)
}

func mustHash(inputs ...*big.Int) *big.Int {
	out, err := Hash(inputs...)
	if err != nil {
		panic(err)
	}
	return out
}

// KeyHalves is a 32-byte key as the circuit takes it: its first 16 bytes and its last 16.
func KeyHalves(key [32]byte) (*big.Int, *big.Int) {
	return new(big.Int).SetBytes(key[:16]), new(big.Int).SetBytes(key[16:])
}

// Statement is everything public about one epoch proof, as the program puts it together.
type Statement struct {
	Maker, Quoter [32]byte
	Bounds, Caps  [NBounds]uint64
	ExpiresSlot   uint64
	Nonce         uint64
	BuildsRoot    *big.Int
	AttesterX     *big.Int
	AttesterY     *big.Int
}

func u(values ...uint64) []*big.Int {
	out := make([]*big.Int, len(values))
	for i, v := range values {
		out[i] = new(big.Int).SetUint64(v)
	}
	return out
}

// PublicInputHash is the circuit's one public input.
func (s *Statement) PublicInputHash() *big.Int {
	mh, ml := KeyHalves(s.Maker)
	qh, ql := KeyHalves(s.Quoter)
	keys := mustHash(mh, ml, qh, ql)
	bounds := mustHash(u(s.Bounds[:]...)...)
	caps := mustHash(u(s.Caps[:]...)...)
	return mustHash(keys, bounds, caps, new(big.Int).SetUint64(s.ExpiresSlot),
		new(big.Int).SetUint64(s.Nonce), s.BuildsRoot, s.AttesterX, s.AttesterY)
}

// ReportData is what the enclave binds its session key with.
func (s *Statement) ReportData() *big.Int {
	mh, ml := KeyHalves(s.Maker)
	qh, ql := KeyHalves(s.Quoter)
	return mustHash(big.NewInt(ReportDomain), mh, ml, qh, ql, mustHash(u(s.Bounds[:]...)...),
		new(big.Int).SetUint64(s.ExpiresSlot), new(big.Int).SetUint64(s.Nonce))
}

// Leaf is a build's leaf in the approved builds' tree.
func Leaf(measurement *big.Int) *big.Int {
	return mustHash(big.NewInt(LeafDomain), measurement)
}

// Tree is the approved builds' tree: its leaves, padded with zeros to 2^Depth.
type Tree struct {
	levels [][]*big.Int
}

// NewTree builds the tree of the measurements given, at most 2^Depth of them.
func NewTree(measurements []*big.Int) (*Tree, error) {
	size := 1 << Depth
	if len(measurements) == 0 || len(measurements) > size {
		return nil, fmt.Errorf("the tree holds 1 to %d builds, not %d", size, len(measurements))
	}
	level := make([]*big.Int, size)
	for i := range level {
		if i < len(measurements) {
			level[i] = Leaf(measurements[i])
		} else {
			level[i] = big.NewInt(0)
		}
	}
	tree := &Tree{levels: [][]*big.Int{level}}
	for len(level) > 1 {
		next := make([]*big.Int, len(level)/2)
		for i := range next {
			next[i] = mustHash(level[2*i], level[2*i+1])
		}
		tree.levels = append(tree.levels, next)
		level = next
	}
	return tree, nil
}

// Root is the tree's root: the builds_root the platform publishes.
func (t *Tree) Root() *big.Int { return t.levels[len(t.levels)-1][0] }

// Path is the siblings and index bits of the leaf at `index`, from the leaf up.
func (t *Tree) Path(index int) ([Depth]*big.Int, [Depth]uint8) {
	var path [Depth]*big.Int
	var bits [Depth]uint8
	for level := 0; level < Depth; level++ {
		bits[level] = uint8(index & 1)
		path[level] = t.levels[level][index^1]
		index >>= 1
	}
	return path, bits
}

// Attester is the simulated attester's EdDSA key.
type Attester struct {
	key *eddsa.PrivateKey
}

// NewAttester makes an attester's key from `randomness`. On devnet Ben runs this; nothing in
// the repository holds an attester's key.
func NewAttester(randomness io.Reader) (*Attester, error) {
	if randomness == nil {
		randomness = rand.Reader
	}
	key, err := eddsa.GenerateKey(randomness)
	if err != nil {
		return nil, err
	}
	return &Attester{key: key}, nil
}

// AttesterFromBytes reads an attester's key as Bytes wrote it.
func AttesterFromBytes(raw []byte) (*Attester, error) {
	key := new(eddsa.PrivateKey)
	if _, err := key.SetBytes(raw); err != nil {
		return nil, fmt.Errorf("not an attester's key: %w", err)
	}
	return &Attester{key: key}, nil
}

// Bytes is the key, to keep in a file of its own.
func (a *Attester) Bytes() []byte { return a.key.Bytes() }

// Public is the attester's public key as two field elements, for the platform's settings.
func (a *Attester) Public() (*big.Int, *big.Int) {
	point := a.key.PublicKey.A
	var x, y big.Int
	point.X.BigInt(&x)
	point.Y.BigInt(&y)
	return &x, &y
}

// PublicBytes is the public key in its compressed form, for the circuit's witness.
func (a *Attester) PublicBytes() []byte { return a.key.Public().Bytes() }

// Message is what the attester signs for an attestation.
func Message(measurement, reportData *big.Int, attestedAt uint64) *big.Int {
	return mustHash(big.NewInt(SignDomain), measurement, reportData,
		new(big.Int).SetUint64(attestedAt))
}

// Sign signs an attestation's message.
func (a *Attester) Sign(message *big.Int) ([]byte, error) {
	if message.Cmp(fr.Modulus()) >= 0 {
		return nil, errors.New("the message is not a field element")
	}
	var buf [fr.Bytes]byte
	message.FillBytes(buf[:])
	return a.key.Sign(buf[:], hash.MIMC_BN254.New())
}

// Attestation is what a (simulated) enclave hands its desk: the build's measurement, the time,
// and the signature over them and the report data.
type Attestation struct {
	Measurement *big.Int
	AttestedAt  uint64
	Signature   []byte
}

// Assignment is the circuit's full witness for a statement, an attestation and the tree.
func Assignment(s *Statement, att *Attestation, attesterPublic []byte, tree *Tree,
	index int) *Epoch {
	mh, ml := KeyHalves(s.Maker)
	qh, ql := KeyHalves(s.Quoter)
	w := &Epoch{
		PublicInputHash: s.PublicInputHash(),
		MakerHi:         mh, MakerLo: ml, QuoterHi: qh, QuoterLo: ql,
		ExpiresSlot: s.ExpiresSlot, Nonce: s.Nonce, BuildsRoot: s.BuildsRoot,
		Measurement: att.Measurement, AttestedAt: att.AttestedAt,
	}
	for i := 0; i < NBounds; i++ {
		w.Bounds[i] = s.Bounds[i]
		w.Caps[i] = s.Caps[i]
	}
	w.Attester.Assign(tedwards.BN254, attesterPublic)
	w.Signature.Assign(tedwards.BN254, att.Signature)
	path, bits := tree.Path(index)
	for level := 0; level < Depth; level++ {
		w.Path[level] = path[level]
		w.Index[level] = bits[level]
	}
	return w
}

func decimal(v interface{}) string {
	switch n := v.(type) {
	case *big.Int:
		return n.String()
	case big.Int:
		return n.String()
	case fr.Element:
		var b big.Int
		return n.BigInt(&b).String()
	case *fr.Element:
		var b big.Int
		return n.BigInt(&b).String()
	case []byte:
		// how gnark's EdDSA assigns a coordinate or a scalar: big-endian bytes
		return new(big.Int).SetBytes(n).String()
	case uint64:
		return new(big.Int).SetUint64(n).String()
	case uint8:
		return big.NewInt(int64(n)).String()
	case int:
		return big.NewInt(int64(n)).String()
	default:
		panic(fmt.Sprintf("attest: a witness value of type %T", v))
	}
}

// ProofInputs is the circuit's witness as the prover's bridge reads it: each variable by its
// field path, joined with "_", as decimal values, one for each element of an array.
func ProofInputs(w *Epoch) map[string][]string {
	one := func(v interface{}) []string { return []string{decimal(v)} }
	many := func(vs []interface{}) []string {
		out := make([]string, len(vs))
		for i, v := range vs {
			out[i] = decimal(v)
		}
		return out
	}
	vars := func(n int, at func(int) interface{}) []interface{} {
		out := make([]interface{}, n)
		for i := range out {
			out[i] = at(i)
		}
		return out
	}
	return map[string][]string{
		"PublicInputHash": one(w.PublicInputHash),
		"MakerHi":         one(w.MakerHi), "MakerLo": one(w.MakerLo),
		"QuoterHi": one(w.QuoterHi), "QuoterLo": one(w.QuoterLo),
		"Bounds":      many(vars(NBounds, func(i int) interface{} { return w.Bounds[i] })),
		"Caps":        many(vars(NBounds, func(i int) interface{} { return w.Caps[i] })),
		"ExpiresSlot": one(w.ExpiresSlot), "Nonce": one(w.Nonce), "BuildsRoot": one(w.BuildsRoot),
		"Attester_A_X": one(w.Attester.A.X), "Attester_A_Y": one(w.Attester.A.Y),
		"Measurement": one(w.Measurement), "AttestedAt": one(w.AttestedAt),
		"Signature_R_X": one(w.Signature.R.X), "Signature_R_Y": one(w.Signature.R.Y),
		"Signature_S": one(w.Signature.S),
		"Path":        many(vars(Depth, func(i int) interface{} { return w.Path[i] })),
		"Index":       many(vars(Depth, func(i int) interface{} { return w.Index[i] })),
	}
}
