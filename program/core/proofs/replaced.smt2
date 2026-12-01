; What some harnesses put in place of a multiplication or a division is no less than what the
; real one can return (program/core/src/proofs.rs: `any_share`, `any_quotient`,
; `any_product`). A harness that replaces a step proves its property for every value the
; replacement allows, so the property holds of the real step only if the real answer is one
; of those values. These lemmas say it is, for every whole number. Each is asserted false and
; Z3 must find that impossible: six times `unsat`. Run by program/verify-core.sh.

(declare-const a Int) (declare-const b Int) (declare-const q Int) (declare-const h Int)
(declare-const m Int) (declare-const n Int)
(define-fun size ((x Int)) Int (ite (>= x 0) x (- x)))

; 1. `any_share`, for `floor`: a number divided by one or more and rounded down is no larger
;    than the number, and has its sign or is nothing. Rounded down, q is the whole number
;    with q * b <= a < q * b + b.
(push)
(assert (>= b 1))
(assert (and (<= (* q b) a) (< a (+ (* q b) b))))
(assert (not (and (<= (size q) (size a))
                  (or (= q 0) (= (> q 0) (> a 0))))))
(check-sat)
(pop)

; 2. `any_quotient`, for `div_nearest`: a number of nothing or more, divided by one or more
;    and rounded to the nearest, is no larger than the number and not below nothing. The rule
;    adds half the divisor, h, and rounds down. A number below nothing is rounded as its
;    opposite is, and a divisor below nothing changes both signs first, so this case is all
;    of them.
(push)
(assert (and (>= a 0) (>= b 1)))
(assert (and (<= (* 2 h) b) (<= b (+ (* 2 h) 1))))
(assert (and (<= (* q b) (+ a h)) (< (+ a h) (+ (* q b) b))))
(assert (not (and (>= q 0) (<= q a))))
(check-sat)
(pop)

; 3. And it is small where the divisor is large. With the number below a bound m and the
;    divisor at least a bound n, twice the quotient less one, times n, is below twice m. With
;    m and n powers of two, m the first above the number and n the last not above the
;    divisor, that is: a quotient that is not nothing has no more bits than the number has
;    over its divisor, and two.
(push)
(assert (and (>= a 0) (>= b 1)))
(assert (and (<= (* 2 h) b) (<= b (+ (* 2 h) 1))))
(assert (and (<= (* q b) (+ a h)) (< (+ a h) (+ (* q b) b))))
(assert (and (< a m) (>= b n) (>= n 1)))
(assert (not (< (* (- (* 2 q) 1) n) (* 2 m))))
(check-sat)
(pop)

; 4. `any_product`, for `mul`: two numbers smaller than two bounds have a product smaller
;    than the product of the bounds. With the bounds powers of two, a product has no more
;    bits than its two factors have together.
(push)
(assert (and (< (size a) m) (< (size b) n)))
(assert (not (< (size (* a b)) (* m n))))
(check-sat)
(pop)

; 5. And two numbers no smaller than two bounds have a product no smaller than the product
;    of the bounds: a product has no fewer bits than its factors have together, less one.
(push)
(assert (and (>= (size a) m) (>= (size b) n) (>= m 0) (>= n 0)))
(assert (not (>= (size (* a b)) (* m n))))
(check-sat)
(pop)

; 6. And a product is nothing only when a factor is, and has the sign its factors give it.
(push)
(assert (and (not (= a 0)) (not (= b 0))))
(assert (not (and (not (= (* a b) 0))
                  (= (> (* a b) 0) (= (> a 0) (> b 0))))))
(check-sat)
(pop)
