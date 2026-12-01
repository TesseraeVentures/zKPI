#!/usr/bin/env bash
# Makes tests/fixtures/attest.json: two epoch proofs of the zk-TEE (docs/zk_tee.md) for the fixed
# test desk and quoting key of tests/attest_keys.rs, with nonces 0 and 1, against the circuit's
# insecure test keys. A throwaway test attester signs them, and its key is removed when this
# ends: only its public key is in the fixture. Run it again after the circuit changes, once
# rings/build/gnark/attest has the circuit's test keys:
#
#   rings/target/release/whether-perps-ring-prover-setup attest rings/build/gnark/attest \
#     --rust-vk program/collateral/src/verifying_keys/attest.rs --insecure-test-keys
#   program/collateral-tests/tests/fixtures/make-attest.sh
#
# Needs Go, the rings' prover built (cargo build --release -p whether-perps-ring-prover) and
# Python 3. Nothing here touches a cluster.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../../.." && pwd)"
circuits="$root/rings/prover/circuits"
prove="$root/rings/target/release/whether-perps-attest-prove"
bridge="$(ls -d "$HOME"/.cargo/git/checkouts/zolana-*/ca4cf4f/sdk-libs/gnark-ffi-prover/build-helper/go | head -1)"
[ -x "$prove" ] || { echo "build the prover first: cargo build --release -p whether-perps-ring-prover" >&2; exit 1; }
[ -d "$bridge" ] || { echo "no gnark FFI bridge in ~/.cargo/git: build the rings once" >&2; exit 1; }

work="$(mktemp -d -t attest-fixture.XXXXXX)"
trap 'rm -rf "$work"' EXIT
# the circuits' module with the bridge put in, as the prover's build does
cp "$circuits/go.mod" "$work/circuits.mod"
cp "$circuits/go.sum" "$work/circuits.sum"
(cd "$circuits" && go mod edit -modfile="$work/circuits.mod" -replace="zolana/gnarkffiprover=$bridge")
zktee() { (cd "$circuits" && go run -modfile="$work/circuits.mod" ./cmd/zktee "$@"); }

desk=GmaDrppBC7P5ARKV8g3djiwP89vz1jLK23V2GBjuAEGB
quoter=J2xccRtuG43drESLYznHhLhQkLTdfepcKYbiQ9BsJVaf
build=5e1ec7ab1e0b111d
caps=2000,500,72000
bounds=1500,600,54000

zktee keygen --out "$work/attester.key"
zktee builds --out "$work/builds.json" a11ce0ff "$build" b0b0cafe
for nonce in 0 1; do
  expires=$((1000000 + nonce * 500000))
  zktee attest --key "$work/attester.key" --maker "$desk" --quoter "$quoter" --bounds "$bounds" \
    --expires "$expires" --nonce "$nonce" --build "$build" --at 1795660000 \
    --out "$work/attestation-$nonce.json"
  zktee witness --attestation "$work/attestation-$nonce.json" --builds "$work/builds.json" \
    --caps "$caps" --out "$work/witness-$nonce.json"
  WHETHER_RING_KEYS="$root/rings/build/gnark" "$prove" "$work/witness-$nonce.json" "$work/proof-$nonce.json"
done

python3 - "$work" "$here/attest.json" "$desk" "$quoter" "$caps" "$bounds" <<'PY'
import json
import sys
from pathlib import Path

work, out, desk, quoter, caps, bounds = sys.argv[1:]
work = Path(work)
hex32 = lambda decimal: format(int(decimal), "064x")
public = json.loads((work / "attester.key.pub.json").read_text())
builds = json.loads((work / "builds.json").read_text())
proofs = []
for nonce in (0, 1):
    proof = json.loads((work / f"proof-{nonce}.json").read_text())
    attestation = json.loads((work / f"attestation-{nonce}.json").read_text())
    proofs.append({"nonce": nonce, "expires_slot": attestation["ExpiresSlot"],
                   "a": proof["a"], "b": proof["b"], "c": proof["c"],
                   "public_input_hash": proof["public_input_hash"]})
fixture = {
    "note": "Test proofs against the zk-TEE circuit's insecure test keys, from a throwaway test "
            "attester whose key is gone. Made by make-attest.sh. A local SVM only.",
    "desk": desk, "quoter": quoter,
    "caps": [int(v) for v in caps.split(",")],
    "bounds": [int(v) for v in bounds.split(",")],
    "most_epoch_slots": 2000000,
    "builds_root": hex32(builds["Root"]),
    "attester_x": hex32(public["X"]), "attester_y": hex32(public["Y"]),
    "proofs": proofs,
}
Path(out).write_text(json.dumps(fixture, indent=1) + "\n")
print(f"wrote {out}")
PY
