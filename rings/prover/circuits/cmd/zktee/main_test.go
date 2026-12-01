package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/consensys/gnark-crypto/ecc"
	"github.com/consensys/gnark/test"

	"circuits/attest"
)

func run(t *testing.T, f func([]string) error, args ...string) {
	t.Helper()
	if err := f(args); err != nil {
		t.Fatal(err)
	}
}

func TestTheCommandsMakeAWitnessTheCircuitAccepts(t *testing.T) {
	dir := t.TempDir()
	key := filepath.Join(dir, "attester.key")
	run(t, keygen, "--out", key)
	info, err := os.Stat(key)
	if err != nil || info.Mode().Perm() != 0o600 {
		t.Fatalf("the key's file is not the owner's alone: %v %v", info.Mode(), err)
	}
	if err := keygen([]string{"--out", key}); err == nil {
		t.Fatal("a key was written over")
	}
	builds := filepath.Join(dir, "builds.json")
	run(t, buildTree, "--out", builds, "aa11", "bb22cc33", "dd44")
	// two real addresses: the house and its forecasts maker's quoting key on devnet
	maker, quoter := "G2VZvgtUQz2ifTKQaxvfDt7kVPSJxUxG3ubdH9m6zJRp", "AidgXzvExgCmMX81XjMyhYwevBygz8m5e4uEiPR3mdDj"
	att := filepath.Join(dir, "attestation.json")
	run(t, attestCmd, "--key", key, "--maker", maker, "--quoter", quoter, "--bounds", "1500,600,54000",
		"--expires", "530000000", "--nonce", "0", "--build", "bb22cc33", "--at", "1795660000", "--out", att)
	body, _ := os.ReadFile(att)
	if !strings.Contains(string(body), "SIMULATED") {
		t.Fatal("the attestation does not say it is simulated")
	}
	w, err := assignment(att, builds, [attest.NBounds]uint64{2000, 500, 72000})
	if err != nil {
		t.Fatal(err)
	}
	if err := test.IsSolved(&attest.Epoch{}, w, ecc.BN254.ScalarField()); err != nil {
		t.Fatalf("the circuit refuses the commands' witness: %v", err)
	}
	out := filepath.Join(dir, "witness.json")
	run(t, witness, "--attestation", att, "--builds", builds, "--caps", "2000,500,72000", "--out", out)
	var inputs map[string][]string
	raw, _ := os.ReadFile(out)
	if err := json.Unmarshal(raw, &inputs); err != nil || len(inputs["Path"]) != attest.Depth {
		t.Fatalf("the witness file is not the prover's inputs: %v", err)
	}
	// caps the bounds break are refused before a proof is tried
	bad, _ := assignment(att, builds, [attest.NBounds]uint64{1000, 500, 72000})
	if test.IsSolved(&attest.Epoch{}, bad, ecc.BN254.ScalarField()) == nil {
		t.Fatal("a bound over its cap was accepted")
	}
	// a build that is not approved has no witness
	other := filepath.Join(dir, "other.json")
	run(t, attestCmd, "--key", key, "--maker", maker, "--quoter", quoter, "--bounds", "1500,600,54000",
		"--expires", "530000000", "--nonce", "0", "--build", "ee55", "--out", other)
	if _, err := assignment(other, builds, [attest.NBounds]uint64{2000, 500, 72000}); err == nil {
		t.Fatal("an unapproved build was given a witness")
	}
}

func TestAnAddressIsReadAsSolanaWritesIt(t *testing.T) {
	key, err := decodeAddress("11111111111111111111111111111111")
	if err != nil || key != [32]byte{} {
		t.Fatalf("the system program's address: %v %x", err, key)
	}
	if _, err := decodeAddress("not-an-address"); err == nil {
		t.Fatal("a bad address was read")
	}
	if _, err := decodeAddress("1111"); err == nil {
		t.Fatal("a short address was read")
	}
}
