; line 4: ResetLink.expire preserves cap
(set-logic QF_LIA)
(set-option :timeout 5000)
(set-option :produce-models true)
(declare-const row_0 Int)
(assert (and (<= 0 row_0) (<= row_0 36000)))
(assert (<= row_0 60))
(assert (not (<= 0 60)))
(check-sat)
