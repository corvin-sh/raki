; line 8: table Account invariant domain
(set-logic QF_LIA)
(set-option :timeout 5000)
(set-option :produce-models true)
(declare-const row_0 Int)
(declare-const row_1 Bool)
(assert (and (<= 0 row_0) (<= row_0 100)))
(assert true)
(check-sat)
