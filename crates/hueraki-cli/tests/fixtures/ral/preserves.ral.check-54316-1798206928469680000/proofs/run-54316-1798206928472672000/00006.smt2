; line 10: transition ResetLink.expire guard domain
(set-logic QF_LIA)
(set-option :timeout 5000)
(set-option :produce-models true)
(declare-const row_0 Int)
(assert (and (<= 0 row_0) (<= row_0 36000)))
(assert (<= row_0 60))
(check-sat)
