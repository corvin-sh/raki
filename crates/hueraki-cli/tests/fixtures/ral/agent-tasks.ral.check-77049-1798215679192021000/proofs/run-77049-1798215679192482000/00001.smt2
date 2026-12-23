; line 10: table Agents invariant domain
(set-logic QF_LIA)
(set-option :timeout 5000)
(set-option :produce-models true)
(declare-const row_0 Int)
(assert (and (<= 0 row_0) (<= row_0 1000000)))
(check-sat)
