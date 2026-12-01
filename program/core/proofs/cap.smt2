; A market with a cap holds its curve at the cap, and prices that by the floor's own rule on
; the market in a mirror (program/core/src/lib.rs, `mean_below` and `held`, and
; docs/zkpi_program.md, part A). These are the three facts of algebra that rests on. Each
; lemma is asserted false and Z3 must find that impossible: `unsat`. Run by
; program/verify-core.sh.

(declare-const slope Int) (declare-const c Int) (declare-const k Int) (declare-const x Int)
(declare-const fair Int) (declare-const floor Int) (declare-const cap Int)
(define-fun size ((v Int)) Int (ite (>= v 0) v (- v)))

; How far the curve is above a bound at inventory x, times c * 1000, is
; (fair - bound) * k - slope * x * (c + |x|), with k for c * 1000 (`over_floor`).
(define-fun over ((f Int) (bound Int) (v Int)) Int
  (- (* (- f bound) k) (* slope (* v (+ c (size v))))))

; The mirror. Turn the inventory and every price over: the fair value to its negative, the cap
; to a floor of its negative, x to -x. How far the mirrored curve is above that floor is how
; far the curve is below its cap, to the last digit. So the curve is above its cap exactly
; where the mirrored curve is below its floor, and the mean of one held curve is the mean of
; the other turned over.
(push)
(assert (not (= (over (- fair) (- cap) (- x)) (- (over fair cap x)))))
(check-sat)
(pop)

; With the fair value at or below the cap, the curve is never above the cap where the house
; is long or flat. So a stretch on which the house is never short cannot meet the cap.
(push)
(assert (and (>= slope 0) (> c 0) (> k 0) (<= fair cap) (>= x 0)))
(assert (not (<= (over fair cap x) 0)))
(check-sat)
(pop)

; With the fair value at or above the floor, the curve is never below the floor where the
; house is short or flat. So a stretch that meets both the cap and the floor crosses zero
; inventory, and `held` splits it there.
(push)
(assert (and (>= slope 0) (> c 0) (> k 0) (>= fair floor) (<= x 0)))
(assert (not (>= (over fair floor x) 0)))
(check-sat)
(pop)

; The mean of a stretch in two parts is the two parts' means weighted by their lengths, and
; lies between them: `held` keeps its answer there whatever its rounding does.
(declare-const a Int) (declare-const b Int) (declare-const m Int) (declare-const n Int)
(push)
(assert (and (<= a b) (> m 0) (> n 0)))
(assert (not (and (<= (* a (+ m n)) (+ (* a m) (* b n)))
                  (<= (+ (* a m) (* b n)) (* b (+ m n))))))
(check-sat)
(pop)
