; line 11: ResetLink.expire output valid_minutes range
(set-logic QF_LIA)
(set-option :timeout 5000)
(set-option :produce-models true)
(declare-const row_0 Int)
(assert (and (<= 0 row_0) (<= row_0 36000)))
(assert (<= row_0 60))
(assert (not (and (<= 0 0) (<= 0 36000))))
(check-sat)
