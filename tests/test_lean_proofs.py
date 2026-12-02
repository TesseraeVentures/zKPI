"""Tests for the Lean 4 formal verification package (`formal/` and `docs/lean_verification.md`).

Holds all 13 Lean 4 modules, the conformance executable (`ConformanceMain.lean`),
the axiom audit (`ZKPI/CheckAxioms.lean`), the verification script (`formal/verify-lean.sh`),
the 38 Rust-source PDA seeds across all 4 Solana programs, and documentation
(`docs/lean_verification.md`) in strict sync; enforces zero `sorry`/`admit`/custom axioms;
and runs `formal/verify-lean.sh` (including all 3,310 golden conformance vectors) whenever
`lake` is installed.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
FORMAL = ROOT / "formal"
ZKPI_DIR = FORMAL / "ZKPI"
DOC = ROOT / "docs" / "lean_verification.md"
SCRIPT = FORMAL / "verify-lean.sh"
CHECK_AXIOMS = ZKPI_DIR / "CheckAxioms.lean"

EXPECTED_MODULES = [
    "Arithmetic.lean",
    "AuthorityAndLimits.lean",
    "Collateral.lean",
    "Curve.lean",
    "CurveExec.lean",
    "FeeIndexAndRisk.lean",
    "IndexReplay.lean",
    "Kpi.lean",
    "MarkAndFunding.lean",
    "PrivacyRingFull.lean",
    "ProtocolSystem.lean",
    "RingVerifier.lean",
    "Vault.lean",
    "VaultProgram.lean",
]

RUST_PDA_SEED_SOURCES: dict[str, list[str]] = {
    "collateral": [
        "program/collateral/src/state.rs",
        "program/collateral/src/limits.rs",
    ],
    "kpi": [
        "program/kpi/src/state.rs",
    ],
    "vaults": [
        "program/vaults/src/state.rs",
    ],
    "ring": [
        "rings/program/src/lib.rs",
    ],
}


def _strip_lean_comments(text: str) -> str:
    text = re.sub(r"/-.*?-/", "", text, flags=re.DOTALL)
    return re.sub(r"--[^\n]*", "", text)


def _find_lake() -> str | None:
    if found := shutil.which("lake"):
        return found
    for cand in (
        Path(os.environ.get("WHETHER_LEAN_SVM_CACHE", Path.home() / "Library/Caches/whether-lean-svm"))
        / "elan/bin/lake",
        Path.home() / ".elan/bin/lake",
    ):
        if cand.is_file() and os.access(cand, os.X_OK):
            return str(cand)
    return None


def _lean_modules() -> list[Path]:
    return sorted(p for p in ZKPI_DIR.glob("*.lean") if p.name != "CheckAxioms.lean")


def test_toolchain_pinned_and_zero_dependencies():
    toolchain = (FORMAL / "lean-toolchain").read_text().strip()
    assert toolchain == "leanprover/lean4:v4.36.0"
    lakefile = (FORMAL / "lakefile.toml").read_text()
    assert 'name = "ZKPI"' in lakefile
    assert 'name = "zkpi-conformance"' in lakefile
    assert "[[require]]" not in lakefile


def test_zero_sorry_admit_or_custom_axioms():
    modules = _lean_modules()
    assert [p.name for p in modules] == EXPECTED_MODULES
    for path in [FORMAL / "ZKPI.lean", FORMAL / "ConformanceMain.lean", *modules]:
        stripped = _strip_lean_comments(path.read_text())
        assert not re.search(r"\b(sorry|admit)\b", stripped), f"found sorry/admit in {path.name}"
        assert not re.search(r"^\s*axiom\b", stripped, flags=re.MULTILINE), (
            f"found custom axiom in {path.name}"
        )


def test_every_documented_theorem_exists_and_is_audited():
    doc_text = DOC.read_text()
    doc_theorems = re.findall(
        r"^\| `(ZKPI\.[A-Za-z0-9_]+\.[A-Za-z0-9_]+)` \|", doc_text, flags=re.MULTILINE
    )
    assert len(doc_theorems) == 117
    assert len(doc_theorems) == len(set(doc_theorems))

    # Every documented theorem must exist as a real Lean `theorem` in its module
    module_theorems: set[str] = set()
    for path in _lean_modules():
        mod = path.stem
        stripped = _strip_lean_comments(path.read_text())
        for name in re.findall(
            r"^\s*(?:private\s+)?theorem\s+([A-Za-z0-9_]+)\b", stripped, flags=re.MULTILINE
        ):
            module_theorems.add(f"ZKPI.{mod}.{name}")
    missing = set(doc_theorems) - module_theorems
    assert not missing, f"documented theorems missing from Lean sources: {sorted(missing)}"

    # Every documented theorem must be audited in CheckAxioms.lean
    audited = set(
        re.findall(
            r"^#print axioms (ZKPI\.[A-Za-z0-9_]+\.[A-Za-z0-9_]+)\s*$",
            CHECK_AXIOMS.read_text(),
            flags=re.MULTILINE,
        )
    )
    assert set(doc_theorems) == audited


def test_pda_seeds_match_rust_sources_byte_for_byte():
    rust_pairs: set[tuple[str, str]] = set()
    for prog, rel_paths in RUST_PDA_SEED_SOURCES.items():
        for rel in rel_paths:
            text = (ROOT / rel).read_text()
            for seed in re.findall(r'pub\s+const\s+[A-Z0-9_]+_SEED:\s*&\[u8\]\s*=\s*b"([^"]+)";', text):
                rust_pairs.add((prog, seed))
    assert len(rust_pairs) == 38

    lean_text = (ZKPI_DIR / "AuthorityAndLimits.lean").read_text()
    owner_match = re.search(
        r"def PdaKind\.ownerProgram : PdaKind → ProgramId(.*?)def PdaKind\.seedPrefix",
        lean_text,
        flags=re.DOTALL,
    )
    assert owner_match is not None
    owner_map: dict[str, str] = {}
    for block in re.finditer(r"((?:\|\s*\.[A-Za-z0-9_]+\s*)+)=>\s*\.([a-z]+)", owner_match.group(1)):
        prog = block.group(2)
        for ctor in re.findall(r"\.([A-Za-z0-9_]+)", block.group(1)):
            owner_map[ctor] = prog

    seed_match = re.search(
        r"def PdaKind\.seedPrefix : PdaKind → String(.*?)theorem pda_seed_prefixes_disjoint",
        lean_text,
        flags=re.DOTALL,
    )
    assert seed_match is not None
    lean_pairs: set[tuple[str, str]] = set()
    for ctor, seed in re.findall(r"\|\s*\.([A-Za-z0-9_]+)\s*=>\s*\"([^\"]+)\"", seed_match.group(1)):
        assert ctor in owner_map, f"PDA constructor {ctor} missing from ownerProgram"
        lean_pairs.add((owner_map[ctor], seed))

    assert lean_pairs == rust_pairs, (
        f"PDA seed mismatch between Lean and Rust:\n"
        f"  only in Rust: {sorted(rust_pairs - lean_pairs)}\n"
        f"  only in Lean: {sorted(lean_pairs - rust_pairs)}"
    )


def test_doc_uses_honest_verification_wording():
    doc_text = DOC.read_text()
    assert "Do not describe the platform as formally verified." in doc_text
    assert "\u2014" not in doc_text


def test_verify_script_is_executable():
    assert SCRIPT.is_file()
    assert os.access(SCRIPT, os.X_OK)
    text = SCRIPT.read_text()
    assert "set -euo pipefail" in text
    assert "lake build" in text
    assert "CheckAxioms.lean" in text
    assert "sorryAx" in text
    assert "conformance-check.py" in text


@pytest.mark.skipif(_find_lake() is None, reason="Lean 4 lake is not installed")
def test_lean_build_axiom_audit_and_conformance_pass():
    res = subprocess.run([str(SCRIPT)], capture_output=True, text=True, check=False)
    assert res.returncode == 0, f"verify-lean.sh failed:\n{res.stdout}\n{res.stderr}"
    assert "sorryAx" not in res.stdout
    assert "sorryAx" not in res.stderr
    assert "OK: 117 audited theorems checked cleanly" in res.stdout
    assert "PASS: Lean 4 executable model matched all 3310 golden cross-language cases." in res.stdout
