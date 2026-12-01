; The curve of a market only falls as the house's inventory rises, which is what lets one
; point divide a stretch of it into the part above the floor and the part below, and lets
; that point be found by halving (program/core/src/lib.rs, `held_until`, and
; `proofs::halving_finds_where_a_curve_meets_its_floor`). The lemma is asserted false and Z3
; must find that impossible: `unsat`. Run by program/verify-core.sh.

(declare-const slope Int) (declare-const c Int) (declare-const x Int) (declare-const y Int)
(define-fun size ((v Int)) Int (ite (>= v 0) v (- v)))

; The curve at inventory x is fair - slope * x * (c + |x|) / (c * 1000), with a slope of
; nothing or more and c above nothing. So the shade, slope * x * (c + |x|), is no smaller at
; a larger inventory, and the curve no higher: once below the floor it stays below.
(push)
(assert (and (>= slope 0) (> c 0) (< x y)))
(assert (not (<= (* slope (* x (+ c (size x)))) (* slope (* y (+ c (size y)))))))
(check-sat)
(pop)
