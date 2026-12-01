package attest

import (
	"math/big"
	mathrand "math/rand"
	"testing"

	"github.com/consensys/gnark-crypto/ecc"
	"github.com/consensys/gnark/backend"
	"github.com/consensys/gnark/test"
)

// a fixed attester and statement, so a failure reads the same each run
func fixture(t *testing.T) (*Statement, *Attestation, *Attester, *Tree, int) {
	t.Helper()
	attester, err := NewAttester(mathrand.New(mathrand.NewSource(7)))
	if err != nil {
		t.Fatal(err)
	}
	builds := []*big.Int{big.NewInt(1111), big.NewInt(2222), big.NewInt(3333)}
	tree, err := NewTree(builds)
	if err != nil {
		t.Fatal(err)
	}
	x, y := attester.Public()
	var maker, quoter [32]byte
	for i := range maker {
		maker[i] = byte(i + 1)
		quoter[i] = byte(200 - i)
	}
	s := &Statement{
		Maker: maker, Quoter: quoter,
		Bounds:      [NBounds]uint64{1500, 600, 54_000},
		Caps:        [NBounds]uint64{2000, 500, 72_000},
		ExpiresSlot: 530_000_000, Nonce: 3, BuildsRoot: tree.Root(),
		AttesterX: x, AttesterY: y,
	}
	sig, err := attester.Sign(Message(builds[1], s.ReportData(), 1_795_660_000))
	if err != nil {
		t.Fatal(err)
	}
	return s, &Attestation{Measurement: builds[1], AttestedAt: 1_795_660_000, Signature: sig},
		attester, tree, 1
}

func TestAnApprovedBuildsAttestationProves(t *testing.T) {
	s, att, attester, tree, index := fixture(t)
	assert := test.NewAssert(t)
	assert.ProverSucceeded(&Epoch{}, Assignment(s, att, attester.PublicBytes(), tree, index),
		test.WithCurves(ecc.BN254), test.WithBackends(backend.GROTH16))
}

func TestWhatThePublicInputDoesNotCoverIsRefused(t *testing.T) {
	assert := test.NewAssert(t)
	cases := map[string]func(*Statement, *Attestation, *Tree) int{
		// the proof says another maker than the one the enclave bound its key to
		"another maker in the public input": func(s *Statement, _ *Attestation, _ *Tree) int {
			s.Maker[0] ^= 1
			return 1
		},
		// a bound past the platform's cap, though the enclave signed it
		"a jump over its cap": func(s *Statement, _ *Attestation, _ *Tree) int {
			s.Bounds[MostJump] = 2001
			return 1
		},
		"a spread kept under its floor": func(s *Statement, _ *Attestation, _ *Tree) int {
			s.Bounds[LeastSpread] = 499
			return 1
		},
		"a staleness over its cap": func(s *Statement, _ *Attestation, _ *Tree) int {
			s.Bounds[MostStale] = 72_001
			return 1
		},
		// a build the platform did not approve
		"an unapproved build": func(s *Statement, a *Attestation, _ *Tree) int {
			a.Measurement = big.NewInt(9999)
			return 1
		},
		// the right build at the wrong place in the tree
		"a wrong path": func(_ *Statement, _ *Attestation, _ *Tree) int { return 2 },
		// a forged or replayed signature: another nonce than the one signed
		"another nonce": func(s *Statement, _ *Attestation, _ *Tree) int {
			s.Nonce++
			return 1
		},
		"a later expiry than the enclave signed": func(s *Statement, _ *Attestation, _ *Tree) int {
			s.ExpiresSlot++
			return 1
		},
	}
	for name, change := range cases {
		s, att, attester, tree, _ := fixture(t)
		// the bounds and the expiry are signed by the enclave as they were; what changes below
		// changes what the proof claims, not what was signed
		index := change(s, att, tree)
		if name == "a jump over its cap" || name == "a spread kept under its floor" ||
			name == "a staleness over its cap" {
			// sign the changed bounds, so the only fault is the cap
			sig, err := attester.Sign(Message(att.Measurement, s.ReportData(), att.AttestedAt))
			if err != nil {
				t.Fatal(err)
			}
			att.Signature = sig
		}
		assert.Run(func(assert *test.Assert) {
			assert.SolvingFailed(&Epoch{}, Assignment(s, att, attester.PublicBytes(), tree, index),
				test.WithCurves(ecc.BN254), test.WithBackends(backend.GROTH16))
		}, name)
	}
}

func TestTheTreeAndTheHashesAreStable(t *testing.T) {
	tree, err := NewTree([]*big.Int{big.NewInt(1)})
	if err != nil {
		t.Fatal(err)
	}
	path, bits := tree.Path(0)
	node := Leaf(big.NewInt(1))
	for level := 0; level < Depth; level++ {
		if bits[level] != 0 {
			t.Fatalf("leaf 0 has a set bit at level %d", level)
		}
		node = mustHash(node, path[level])
	}
	if node.Cmp(tree.Root()) != 0 {
		t.Fatal("the path does not lead to the root")
	}
	if _, err := NewTree(nil); err == nil {
		t.Fatal("an empty tree was made")
	}
	if _, err := NewTree(make([]*big.Int, 1<<Depth+1)); err == nil {
		t.Fatal("a tree too large was made")
	}
}

func TestTheProversInputsNameEveryVariableOnce(t *testing.T) {
	s, att, attester, tree, index := fixture(t)
	inputs := ProofInputs(Assignment(s, att, attester.PublicBytes(), tree, index))
	values := 0
	for _, v := range inputs {
		values += len(v)
	}
	// one public input and 36 secret ones, as the compiled circuit counts them
	if values != 37 {
		t.Fatalf("%d values for 37 variables", values)
	}
	if inputs["PublicInputHash"][0] != s.PublicInputHash().String() {
		t.Fatal("the public input is not the statement's hash")
	}
	if len(inputs["Path"]) != Depth || len(inputs["Bounds"]) != NBounds {
		t.Fatal("an array has the wrong length")
	}
}
