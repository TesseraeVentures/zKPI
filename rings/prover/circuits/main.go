// Command circuits is built as the perps ring prover's C archive: the zolana/gnarkffiprover
// bridge with the ring's circuits registered.
package main

import "C"

import (
	"github.com/consensys/gnark/frontend"

	"circuits/account"
	"circuits/attest"
	"zolana/gnarkffiprover"
)

func init() {
	gnarkffiprover.Register("open", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Open{} },
	})
	gnarkffiprover.Register("fund", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Fund{} },
	})
	gnarkffiprover.Register("withdraw", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Withdraw{} },
	})
	gnarkffiprover.Register("open_position", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.OpenPosition{} },
	})
	gnarkffiprover.Register("close_position", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.ClosePosition{} },
	})
	gnarkffiprover.Register("margin", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Margin{} },
	})
	gnarkffiprover.Register("liquidate", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Liquidate{} },
	})
	gnarkffiprover.Register("end", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.End{} },
	})
	gnarkffiprover.Register("claim", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Claim{} },
	})
	gnarkffiprover.Register("audit", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.Audit{} },
	})
	gnarkffiprover.Register("enter_contract", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.EnterContract{} },
	})
	gnarkffiprover.Register("claim_contract", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &account.ClaimContract{} },
	})
	// the zk-TEE's epoch proof, which the perps program checks (docs/zk_tee.md)
	gnarkffiprover.Register("attest", gnarkffiprover.Circuit{
		New: func() frontend.Circuit { return &attest.Epoch{} },
	})
}

func main() {}
