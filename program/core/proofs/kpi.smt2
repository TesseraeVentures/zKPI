; An index's average (program/core/src/kpi.rs, `step`) is a mean of its last value and the new
; observation, weighted and rounded down, so it lies between the two: an average of numbers
; within the program's limit is within it, and its cast back to 64 bits loses nothing. The
; first lemma is that. The next two are of an entry's money (`enter`): the rule holds its two
; amounts and its fee to their limits after dividing, and these say the division's real
; answer always passes, so an entry inside its limits is never refused for its arithmetic.
; The last two are of a slope's split (`slope`, `share`): the high side's share is never below
; nothing nor more than the escrow, so a split is never refused for its arithmetic, and it
; does not fall as the value rises.
; Each lemma is asserted false and Z3 must find that impossible: `unsat`. Run by
; program/verify-core.sh.

(declare-const average Int) (declare-const observation Int) (declare-const steps Int)
(declare-const q Int)

; The step is q = (2 * observation + (steps - 1) * average) / (steps + 1), rounded down, with
; one step or more: q is the whole number with
; q * (steps + 1) <= 2 * observation + (steps - 1) * average < q * (steps + 1) + steps + 1.
(push)
(assert (and (>= steps 1) (>= average 0) (>= observation 0)))
(assert (<= (* q (+ steps 1)) (+ (* 2 observation) (* (- steps 1) average))))
(assert (< (+ (* 2 observation) (* (- steps 1) average)) (+ (* q (+ steps 1)) steps 1)))
(assert (not (and (>= q (ite (< average observation) average observation))
                  (<= q (ite (> average observation) average observation)))))
(check-sat)
(pop)

; An entry of `units` at `price`, with one payout and one whole price both a million. A unit
; costs price * payout / one, rounded up: the least e with e * one >= price * payout. What the
; taker pays is that for each unit. It is more than nothing and less than the whole of the
; payouts, so the maker locks something too.
(declare-const units Int) (declare-const price Int) (declare-const e Int)
(push)
(assert (and (>= units 1) (> price 0) (< price 1000000)))
(assert (and (>= (* e 1000000) (* price 1000000))
             (< (* (- e 1) 1000000) (* price 1000000))))
(assert (not (and (> (* units e) 0) (< (* units e) (* units 1000000)))))
(check-sat)
(pop)

; The fee is units * payout * fee / ten thousand, rounded up, with a fee of no more than a
; thousand: the least g with g * 10000 >= units * payout * fee. It is not below nothing and
; no more than a tenth of the payouts, which is the limit the rule holds it to.
(declare-const fee Int) (declare-const g Int)
(push)
(assert (and (>= units 1) (>= fee 0) (<= fee 1000)))
(assert (and (>= (* g 10000) (* (* units 1000000) fee))
             (< (* (- g 1) 10000) (* (* units 1000000) fee))))
(assert (not (and (>= g 0) (<= (* g 10) (* units 1000000)))))
(check-sat)
(pop)

; A slope's split. The high side is paid total * above / width, rounded down, where total is
; the escrow of the units, above is how far the value held between the two levels is above the
; low one, and width is how far apart the levels are: the whole number s with
; s * width <= total * above < s * width + width. It is not below nothing and no more than
; the escrow, which is the limit the rule holds it to.
(declare-const total Int) (declare-const above Int) (declare-const width Int)
(declare-const s Int)
(push)
(assert (and (>= total 0) (> width 0) (>= above 0) (<= above width)))
(assert (<= (* s width) (* total above)))
(assert (< (* total above) (+ (* s width) width)))
(assert (not (and (>= s 0) (<= s total))))
(check-sat)
(pop)

; The same share at a value that is higher or the same: t, with `higher` above the low level.
; The high side's share does not fall as the value rises. This is what stands in for the
; division in the harness `the_high_side_of_a_slope_does_not_fall_as_the_value_rises`.
(declare-const higher Int) (declare-const t Int)
(push)
(assert (and (>= total 0) (> width 0) (>= above 0) (<= above higher)))
(assert (<= (* s width) (* total above)))
(assert (< (* total above) (+ (* s width) width)))
(assert (<= (* t width) (* total higher)))
(assert (< (* total higher) (+ (* t width) width)))
(assert (not (<= s t)))
(check-sat)
(pop)
