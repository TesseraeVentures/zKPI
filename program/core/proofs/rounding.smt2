; The algebra from each rule's rounding to what the tranche fund means by it
; (program/core/src/proofs.rs, docs/formal_verification.md). Kani proves the roundings for
; every 64-bit input; these lemmas take a rounding as given and conclude the statement about
; the holders, for every whole number, with no division anywhere. Each is asserted false and
; Z3 must find that impossible: three times `unsat`. Run by program/verify-core.sh.

(declare-const paid Int) (declare-const worth Int) (declare-const units Int)
(declare-const bought Int) (declare-const back Int) (declare-const sold Int)
(declare-const out Int)
(assert (and (>= paid 0) (>= worth 0) (>= units 0) (>= bought 0) (>= back 0) (>= sold 0)
             (>= out 0)))

; 1. If the units bought are rounded against the buyer, bought * worth <= paid * units, each
;    unit is worth at least what it was after the purchase.
(push)
(assert (<= (* bought worth) (* paid units)))
(assert (not (>= (* (+ worth paid) units) (* worth (+ units bought)))))
(check-sat)
(pop)

; 2. And a buyer who sells straight back, at the seller's rounding on the fund as it then
;    stands, gets no more than they paid.
(push)
(assert (> (+ units bought) 0))
(assert (<= (* bought worth) (* paid units)))
(assert (<= (* back (+ units bought)) (* bought (+ worth paid))))
(assert (not (<= back paid)))
(check-sat)
(pop)

; 3. If what a seller is paid is rounded against the seller, out * units <= sold * worth, it
;    is no more than the tranche holds, and each unit left is worth at least what it was.
(push)
(assert (and (> units 0) (<= sold units)))
(assert (<= (* out units) (* sold worth)))
(assert (not (and (<= out worth)
                  (>= (* (- worth out) units) (* worth (- units sold))))))
(check-sat)
(pop)
