// Command zktee is the off-chain side of the zk-TEE's epoch proof (docs/zk_tee.md), up to the
// prover's input:
//
//	zktee keygen --out FILE
//	    the simulated attester's key, made from the system's randomness, into FILE (mode 0600),
//	    and its public key into FILE.pub.json. Ben runs this: no attester's key is in the
//	    repository.
//	zktee builds --out FILE MEASUREMENT...
//	    the approved builds' tree, from each build's measurement (hex), and its root
//	zktee attest --key FILE --maker ADDRESS --quoter ADDRESS --bounds JUMP,SPREAD,STALE
//	             --expires SLOT --nonce N --build MEASUREMENT [--at UNIX] --out FILE
//	    the simulated enclave's attestation: the build's measurement, the time and the report
//	    data binding the quoting key to the maker, the bounds, the expiry and the nonce, signed
//	    by the attester. It says in the file that it is simulated.
//	zktee witness --attestation FILE --builds FILE --caps JUMP,SPREAD,STALE --out FILE
//	    the circuit's witness, as the prover reads it
//
// Every file this writes is JSON. A key file is the attester's alone and never leaves the host
// it was made on.
package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"math/big"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/consensys/gnark-crypto/ecc/bn254/fr"

	"circuits/attest"
)

const simulated = "SIMULATED: this attestation was signed by a test key on the devnet test, not by " +
	"Intel's or AMD's hardware. It is worth nothing, as the test tokens it quotes are."

func main() {
	if len(os.Args) < 2 {
		usage()
	}
	var err error
	switch os.Args[1] {
	case "keygen":
		err = keygen(os.Args[2:])
	case "builds":
		err = buildTree(os.Args[2:])
	case "attest":
		err = attestCmd(os.Args[2:])
	case "witness":
		err = witness(os.Args[2:])
	default:
		usage()
	}
	if err != nil {
		fmt.Fprintf(os.Stderr, "zktee %s: %v\n", os.Args[1], err)
		os.Exit(1)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, "zktee keygen | builds | attest | witness: see the command's header")
	os.Exit(2)
}

func writeJSON(path string, value interface{}, mode os.FileMode) error {
	body, err := json.MarshalIndent(value, "", " ")
	if err != nil {
		return err
	}
	part := path + ".part"
	if err := os.WriteFile(part, append(body, '\n'), mode); err != nil {
		return err
	}
	return os.Rename(part, path)
}

func readJSON(path string, into interface{}) error {
	body, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	return json.Unmarshal(body, into)
}

type attesterPublic struct {
	X, Y       string
	Compressed string
	Note       string
}

func keygen(args []string) error {
	fs := flag.NewFlagSet("keygen", flag.ExitOnError)
	out := fs.String("out", "", "the key's file")
	fs.Parse(args)
	if *out == "" {
		return errors.New("give --out FILE")
	}
	if _, err := os.Stat(*out); err == nil {
		return fmt.Errorf("%s is there already: a key is never written over", *out)
	}
	key, err := attest.NewAttester(nil)
	if err != nil {
		return err
	}
	if err := os.WriteFile(*out, key.Bytes(), 0o600); err != nil {
		return err
	}
	x, y := key.Public()
	return writeJSON(*out+".pub.json", attesterPublic{X: x.String(), Y: y.String(),
		Compressed: hex.EncodeToString(key.PublicBytes()), Note: simulated}, 0o644)
}

// Measurement is a build's measurement as a field element: SHA-256 of its bytes, reduced into
// BN254's scalar field. A TDX measurement is 48 bytes and an SEV-SNP one 48 too.
func measurement(text string) (*big.Int, []byte, error) {
	raw, err := hex.DecodeString(strings.TrimPrefix(text, "0x"))
	if err != nil || len(raw) == 0 {
		return nil, nil, fmt.Errorf("%q is not a measurement in hex", text)
	}
	digest := sha256.Sum256(raw)
	n := new(big.Int).SetBytes(digest[:])
	return n.Mod(n, fr.Modulus()), raw, nil
}

type buildsFile struct {
	Root         string
	Measurements []string
}

func buildTree(args []string) error {
	fs := flag.NewFlagSet("builds", flag.ExitOnError)
	out := fs.String("out", "", "the tree's file")
	fs.Parse(args)
	if *out == "" || fs.NArg() == 0 {
		return errors.New("give --out FILE and at least one measurement")
	}
	leaves := make([]*big.Int, fs.NArg())
	for i, text := range fs.Args() {
		m, _, err := measurement(text)
		if err != nil {
			return err
		}
		leaves[i] = m
	}
	tree, err := attest.NewTree(leaves)
	if err != nil {
		return err
	}
	return writeJSON(*out, buildsFile{Root: tree.Root().String(), Measurements: fs.Args()}, 0o644)
}

type attestationFile struct {
	Note               string
	Maker, Quoter      string
	Bounds             [attest.NBounds]uint64
	ExpiresSlot, Nonce uint64
	Build              string
	AttestedAt         uint64
	Signature          string
	AttesterX          string
	AttesterY          string
	AttesterCompressed string
}

func numbers(text string) ([attest.NBounds]uint64, error) {
	var out [attest.NBounds]uint64
	parts := strings.Split(text, ",")
	if len(parts) != attest.NBounds {
		return out, fmt.Errorf("%q is not %d numbers apart by commas", text, attest.NBounds)
	}
	for i, part := range parts {
		n, err := strconv.ParseUint(strings.TrimSpace(part), 10, 64)
		if err != nil {
			return out, fmt.Errorf("%q is not a whole number", part)
		}
		out[i] = n
	}
	return out, nil
}

func attestCmd(args []string) error {
	fs := flag.NewFlagSet("attest", flag.ExitOnError)
	keyPath := fs.String("key", "", "the attester's key file")
	maker := fs.String("maker", "", "the maker's address")
	quoter := fs.String("quoter", "", "the quoting key's address")
	boundsText := fs.String("bounds", "", "JUMP,SPREAD,STALE")
	expires := fs.Uint64("expires", 0, "the last slot the key may quote at")
	nonce := fs.Uint64("nonce", 0, "the quoter account's nonce")
	build := fs.String("build", "", "the build's measurement, hex")
	at := fs.Uint64("at", uint64(time.Now().Unix()), "the time of the attestation")
	out := fs.String("out", "", "the attestation's file")
	fs.Parse(args)
	if *keyPath == "" || *maker == "" || *quoter == "" || *boundsText == "" || *expires == 0 ||
		*build == "" || *out == "" {
		return errors.New("give --key, --maker, --quoter, --bounds, --expires, --build and --out")
	}
	raw, err := os.ReadFile(*keyPath)
	if err != nil {
		return err
	}
	key, err := attest.AttesterFromBytes(raw)
	if err != nil {
		return err
	}
	makerKey, err := decodeAddress(*maker)
	if err != nil {
		return err
	}
	quoterKey, err := decodeAddress(*quoter)
	if err != nil {
		return err
	}
	bounds, err := numbers(*boundsText)
	if err != nil {
		return err
	}
	m, _, err := measurement(*build)
	if err != nil {
		return err
	}
	s := &attest.Statement{Maker: makerKey, Quoter: quoterKey, Bounds: bounds,
		ExpiresSlot: *expires, Nonce: *nonce}
	sig, err := key.Sign(attest.Message(m, s.ReportData(), *at))
	if err != nil {
		return err
	}
	x, y := key.Public()
	return writeJSON(*out, attestationFile{Note: simulated, Maker: *maker, Quoter: *quoter,
		Bounds: bounds, ExpiresSlot: *expires, Nonce: *nonce, Build: *build, AttestedAt: *at,
		Signature: hex.EncodeToString(sig), AttesterX: x.String(), AttesterY: y.String(),
		AttesterCompressed: hex.EncodeToString(key.PublicBytes())}, 0o644)
}

func witness(args []string) error {
	fs := flag.NewFlagSet("witness", flag.ExitOnError)
	attestationPath := fs.String("attestation", "", "the attestation's file")
	buildsPath := fs.String("builds", "", "the approved builds' file")
	capsText := fs.String("caps", "", "JUMP,SPREAD,STALE: the platform's caps")
	out := fs.String("out", "", "the witness's file")
	fs.Parse(args)
	if *attestationPath == "" || *buildsPath == "" || *capsText == "" || *out == "" {
		return errors.New("give --attestation, --builds, --caps and --out")
	}
	caps, err := numbers(*capsText)
	if err != nil {
		return err
	}
	w, err := assignment(*attestationPath, *buildsPath, caps)
	if err != nil {
		return err
	}
	return writeJSON(*out, attest.ProofInputs(w), 0o644)
}

// assignment is the circuit's witness from an attestation's file, the builds' file and the
// platform's caps.
func assignment(attestationPath, buildsPath string, caps [attest.NBounds]uint64) (*attest.Epoch, error) {
	var a attestationFile
	if err := readJSON(attestationPath, &a); err != nil {
		return nil, err
	}
	var b buildsFile
	if err := readJSON(buildsPath, &b); err != nil {
		return nil, err
	}
	leaves := make([]*big.Int, len(b.Measurements))
	index := -1
	for i, text := range b.Measurements {
		m, _, err := measurement(text)
		if err != nil {
			return nil, err
		}
		leaves[i] = m
		if strings.EqualFold(strings.TrimPrefix(text, "0x"), strings.TrimPrefix(a.Build, "0x")) {
			index = i
		}
	}
	if index < 0 {
		return nil, fmt.Errorf("the build %s is not one of the approved builds", a.Build)
	}
	tree, err := attest.NewTree(leaves)
	if err != nil {
		return nil, err
	}
	if tree.Root().String() != b.Root {
		return nil, errors.New("the builds file's root is not the root of its measurements")
	}
	makerKey, err := decodeAddress(a.Maker)
	if err != nil {
		return nil, err
	}
	quoterKey, err := decodeAddress(a.Quoter)
	if err != nil {
		return nil, err
	}
	x, okX := new(big.Int).SetString(a.AttesterX, 10)
	y, okY := new(big.Int).SetString(a.AttesterY, 10)
	if !okX || !okY {
		return nil, errors.New("the attestation's attester is not two numbers")
	}
	sig, err := hex.DecodeString(a.Signature)
	if err != nil {
		return nil, err
	}
	public, err := hex.DecodeString(a.AttesterCompressed)
	if err != nil {
		return nil, err
	}
	m, _, err := measurement(a.Build)
	if err != nil {
		return nil, err
	}
	s := &attest.Statement{Maker: makerKey, Quoter: quoterKey, Bounds: a.Bounds, Caps: caps,
		ExpiresSlot: a.ExpiresSlot, Nonce: a.Nonce, BuildsRoot: tree.Root(), AttesterX: x,
		AttesterY: y}
	return attest.Assignment(s, &attest.Attestation{Measurement: m, AttestedAt: a.AttestedAt,
		Signature: sig}, public, tree, index), nil
}

const alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"

// decodeAddress reads a Solana address: 32 bytes in base58.
func decodeAddress(text string) ([32]byte, error) {
	var out [32]byte
	n := new(big.Int)
	for _, r := range text {
		i := strings.IndexRune(alphabet, r)
		if i < 0 {
			return out, fmt.Errorf("%q is not an address", text)
		}
		n.Mul(n, big.NewInt(58)).Add(n, big.NewInt(int64(i)))
	}
	raw := n.Bytes()
	zeros := 0
	for zeros < len(text) && text[zeros] == '1' {
		zeros++
	}
	if zeros+len(raw) != 32 {
		return out, fmt.Errorf("%q is not a 32-byte address", text)
	}
	copy(out[zeros:], raw)
	return out, nil
}
