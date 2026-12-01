#!/usr/bin/env bash
# The proofs of the core's rules (docs/formal_verification.md): every Kani harness in
# core/src/proofs.rs, and the algebra Z3 proves in core/proofs/*.smt2. It fails unless every
# harness is proved, none is left out, every success case a harness names is reached, and
# every lemma is unsatisfiable.
#
# It needs Kani (cargo install --locked kani-verifier, then cargo kani setup) and z3. It
# takes about half an hour, so it is not one of the checks before every commit: run it after a
# change to program/core.
set -euo pipefail

cd "$(dirname "$0")/core"
command -v cargo-kani >/dev/null || { echo "Kani is not installed: cargo install --locked kani-verifier && cargo kani setup"; exit 1; }
command -v z3 >/dev/null || { echo "z3 is not installed"; exit 1; }

echo "== the algebra, for every whole number (z3)"
for file in proofs/*.smt2; do
  answers="$(z3 -T:120 "$file")"
  lemmas="$(grep -c '^(check-sat)' "$file")"
  proved="$(grep -c '^unsat$' <<<"$answers" || true)"
  if [ "$proved" != "$lemmas" ] || [ "$(wc -l <<<"$answers" | tr -d ' ')" != "$lemmas" ]; then
    echo "$answers"
    echo "$file: z3 proved $proved of $lemmas lemmas"
    exit 1
  fi
  echo "   $file: $proved of $lemmas lemmas proved"
done

echo "== the rules, for every input a harness allows (Kani)"
harnesses="$(grep -c '^#\[kani::proof\]' src/proofs.rs)"
log="$(mktemp)"
trap 'rm -f "$log"' EXIT
cargo kani -Z stubbing > "$log" 2>&1 || true
summary="$(grep -E '^Complete - ' "$log" || true)"
echo "   ${summary:-Kani did not finish}"
if ! grep -q "^Complete - $harnesses successfully verified harnesses, 0 failures, $harnesses total" "$log"; then
  grep -E 'Checking harness|VERIFICATION:- FAILED|Status: FAILURE|^error' -A2 "$log" | tail -40
  exit 1
fi
# a proof that reaches no success case proves nothing: every cover must be reached
if grep -E '^ \*\* [0-9]+ of [0-9]+ cover properties satisfied' "$log" \
   | awk '{ if ($2 != $4) bad = 1 } END { exit !bad }'; then
  echo "a cover was not reached: a harness may be proving nothing"
  grep -E 'cover properties satisfied' "$log"
  exit 1
fi
echo "   every cover reached"
