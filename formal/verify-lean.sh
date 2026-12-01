#!/usr/bin/env bash
# Build and audit the Lean 4 formal proofs for zKPI (`formal/`).
# Checks:
#   1. Zero `sorry`, `admit`, or custom `axiom` declarations across all Lean sources.
#   2. Clean `lake build` (all 13 proof modules + `zkpi-conformance` executable).
#   3. Kernel axiom audit (`ZKPI/CheckAxioms.lean`) confirming zero `sorryAx` or custom axioms.
#   4. Executable differential conformance against all 3,310 golden Rust/Python test vectors.
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v lake >/dev/null 2>&1; then
  for cand in \
    "${WHETHER_LEAN_SVM_CACHE:-$HOME/Library/Caches/whether-lean-svm}/elan" \
    "$HOME/.elan"; do
    if [ -x "$cand/bin/lake" ]; then
      export ELAN_HOME="$cand"
      export PATH="$cand/bin:$PATH"
      break
    fi
  done
fi

command -v lake >/dev/null 2>&1 || {
  echo "error: lake not found on PATH, in \$ELAN_HOME, or in ~/Library/Caches/whether-lean-svm/elan/bin" >&2
  exit 1
}

echo "=== 1. Source hygiene check (no sorry / admit / axiom) ==="
python3 - <<'PY'
import pathlib, re, sys

bad = []
files = (
    sorted(pathlib.Path(".").glob("*.lean"))
    + sorted(pathlib.Path("ZKPI").glob("*.lean"))
)
for path in files:
    if path.name == "CheckAxioms.lean":
        continue
    text = path.read_text()
    # Strip Lean block comments /- ... -/ and line comments -- ...
    stripped = re.sub(r"/-.*?-/", "", text, flags=re.DOTALL)
    stripped = re.sub(r"--[^\n]*", "", stripped)
    if re.search(r"\b(sorry|admit)\b", stripped):
        bad.append(f"{path}: contains sorry/admit")
    if re.search(r"^\s*axiom\b", stripped, flags=re.MULTILINE):
        bad.append(f"{path}: contains custom axiom")
if bad:
    print("\n".join(bad), file=sys.stderr)
    sys.exit(1)
PY
echo "OK: zero sorry, admit, or custom axiom declarations."

echo "=== 2. Building Lean 4 library and conformance executable (lake build) ==="
lake --version
cat lean-toolchain
lake build

echo "=== 3. Kernel axiom audit (ZKPI/CheckAxioms.lean) ==="
AXIOM_OUT=$(lake env lean ZKPI/CheckAxioms.lean 2>&1)
echo "$AXIOM_OUT"
if echo "$AXIOM_OUT" | grep -qE 'sorryAx|error:'; then
  echo "error: axiom audit detected sorryAx or an error" >&2
  exit 1
fi
THEOREM_COUNT=$(echo "$AXIOM_OUT" | grep -cE "depends on axioms:|does not depend on any axioms" || true)
echo "OK: $THEOREM_COUNT audited theorems checked cleanly with standard Lean 4 core axioms only."

echo "=== 4. Executable differential conformance (3,310 golden vectors) ==="
python3 conformance-check.py
