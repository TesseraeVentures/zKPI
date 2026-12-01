"""The proofs of the core's rules (docs/formal_verification.md): what must stay true of them
without running Kani, which takes minutes and is run by program/verify-core.sh. The harnesses
and the write-up name the same proofs, what a harness puts in place of a step is shown to be
no less than the step, the script runs all of it, and Z3's lemmas hold where z3 is installed."""

from __future__ import annotations

import os
import re
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "program" / "core"
PROOFS = (CORE / "src" / "proofs.rs").read_text()
WRITE_UP = (ROOT / "docs" / "formal_verification.md").read_text()
SCRIPT = ROOT / "program" / "verify-core.sh"
LEMMAS = sorted((CORE / "proofs").glob("*.smt2"))


def harnesses() -> list[str]:
    return re.findall(r"#\[kani::proof\]\n(?:#\[kani::[^\n]*\]\n)*fn (\w+)\(", PROOFS)


def test_the_proofs_are_compiled_only_by_kani():
    library = (CORE / "src" / "lib.rs").read_text()
    assert "#[cfg(kani)]\nmod proofs;" in library
    assert 'check-cfg = ["cfg(kani)"]' in (CORE / "Cargo.toml").read_text()
    # the crate forbids unsafe code, and its proofs are part of the crate
    assert "#![forbid(unsafe_code)]" in library
    assert "unsafe" not in re.sub(r"//[^\n]*", "", PROOFS)


def test_every_harness_is_in_the_write_up_and_no_other():
    names = harnesses()
    assert len(names) == len(set(names)) == PROOFS.count("#[kani::proof]") >= 33
    written = set(re.findall(r"^\| `(\w+)` \|", WRITE_UP, flags=re.MULTILINE))
    assert written == set(names)


def test_what_stands_in_for_a_step_is_defined_and_shown_to_cover_it():
    stood_in = set(re.findall(r"#\[kani::stub\([\w:]+, (\w+)\)\]", PROOFS))
    assert stood_in >= {"any_profit", "any_share", "any_product", "any_quotient", "any_point",
                        "any_mean", "any_mean_above", "any_halving", "any_held"}
    for name in stood_in:
        assert re.search(rf"^fn {name}\(", PROOFS, flags=re.MULTILINE), name
    covered = (CORE / "proofs" / "replaced.smt2").read_text()
    for name in ("any_share", "any_quotient", "any_product"):
        assert f"`{name}`" in covered, name
    # a replacement that answers nothing would prove everything: none assumes what is false
    assert "assume(false)" not in PROOFS


def test_a_harness_that_can_succeed_says_how():
    """A proof over no cases proves nothing. Every harness whose property is inside an
    `if let Ok` or after a `let Ok ... else` names a case that must be reached."""
    # the one harness with no case of its own: its sibling's reaches a sale that pays
    shares_a_case = {"units_paid_are_never_negative"}
    found = re.findall(r"#\[kani::proof\]\n(?:#\[kani::[^\n]*\]\n)*fn (\w+)\(\) \{\n(.*?)\n\}\n",
                       PROOFS, flags=re.DOTALL)
    assert [name for name, _ in found] == harnesses()
    for name, body in found:
        if re.search(r"let Ok|let \(Ok|= \w+\(.*\) else", body) and name not in shares_a_case:
            assert "kani::cover!" in body, name


def test_the_script_runs_every_lemma_and_every_harness():
    script = SCRIPT.read_text()
    assert os.access(SCRIPT, os.X_OK)
    assert "set -euo pipefail" in script
    assert "for file in proofs/*.smt2" in script
    assert "cargo kani -Z stubbing" in script
    # it counts the harnesses itself, so one added later cannot be left out or left failing
    assert "grep -c '^#\\[kani::proof\\]' src/proofs.rs" in script
    assert "$harnesses successfully verified harnesses, 0 failures, $harnesses total" in script
    assert "cover properties satisfied" in script


def test_the_lemmas_are_each_asserted_false():
    assert [path.name for path in LEMMAS] == ["cap.smt2", "floor.smt2", "kpi.smt2",
                                              "replaced.smt2", "rounding.smt2"]
    for path in LEMMAS:
        text = path.read_text()
        checks = text.count("(check-sat)")
        assert checks >= (1 if path.name in ("floor.smt2", "kpi.smt2") else 3)
        # each lemma stands alone, with its conclusion denied
        assert text.count("(push)") == text.count("(pop)") == checks
        assert text.count("(assert (not ") == checks


@pytest.mark.skipif(shutil.which("z3") is None, reason="z3 is not installed")
def test_z3_proves_every_lemma():
    for path in LEMMAS:
        answers = subprocess.run(["z3", "-T:120", str(path)], capture_output=True, text=True,
                                 check=True).stdout.split()
        assert answers == ["unsat"] * path.read_text().count("(check-sat)"), path.name


def test_the_fill_is_held_to_a_cap_as_it_is_to_a_floor():
    """The cap (docs/zkpi_program.md, part A): the fill's harness asserts it, and the mean it
    takes as given is the one the cap's own harness bounds."""
    fill = re.search(r"fn a_fill_keeps_the_books_and_the_limits\(\) \{\n(.*?)\n\}\n", PROOFS,
                     flags=re.DOTALL).group(1)
    assert "assert!(filled.price >= floor);" in fill
    assert "assert!(filled.price <= cap);" in fill
    assert "#[kani::stub(crate::Market::held, any_held)]\nfn a_fill_keeps" in PROOFS
    held = re.search(r"fn a_held_curve_stays_in_range\(\) \{\n(.*?)\n\}\n", PROOFS,
                     flags=re.DOTALL).group(1)
    assert "market.held(start, end)" in held and "bits(mean) <= MEAN_BITS" in held
    # a market in the proofs may have a cap: none is assumed away
    assert "cap: kani::any()," in PROOFS

