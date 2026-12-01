// Command constraints prints each circuit's constraint count as JSON. It compiles each circuit
// exactly as the gnark FFI bridge does: BN254, the R1CS builder, no options.
//
//	go run ./cmd/constraints
package main

import (
	"encoding/json"
	"fmt"
	"os"

	"github.com/consensys/gnark-crypto/ecc"
	"github.com/consensys/gnark/frontend"
	"github.com/consensys/gnark/frontend/cs/r1cs"

	"circuits/account"
	"circuits/attest"
)

func main() {
	circuits := []struct {
		name    string
		circuit frontend.Circuit
	}{
		{"open", &account.Open{}},
		{"fund", &account.Fund{}},
		{"withdraw", &account.Withdraw{}},
		{"open_position", &account.OpenPosition{}},
		{"close_position", &account.ClosePosition{}},
		{"margin", &account.Margin{}},
		{"liquidate", &account.Liquidate{}},
		{"end", &account.End{}},
		{"claim", &account.Claim{}},
		{"audit", &account.Audit{}},
		{"enter_contract", &account.EnterContract{}},
		{"claim_contract", &account.ClaimContract{}},
		{"attest", &attest.Epoch{}},
	}
	counts := map[string]int{}
	for _, c := range circuits {
		cs, err := frontend.Compile(ecc.BN254.ScalarField(), r1cs.NewBuilder, c.circuit)
		if err != nil {
			fmt.Fprintf(os.Stderr, "%s: %v\n", c.name, err)
			os.Exit(1)
		}
		counts[c.name] = cs.GetNbConstraints()
	}
	if err := json.NewEncoder(os.Stdout).Encode(counts); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
