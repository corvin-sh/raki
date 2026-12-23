; line 5: transition ResetLink.extend guard domain
(set-logic QF_LIA)
(set-option :timeout 5000)
(set-option :produce-models true)
(declare-const param_0 Int)
(declare-const row_0 Int)
(assert (and (<= 0 row_0) (<= row_0 60)))
(assert (and (<= 0 param_0) (<= param_0 60)))
(check-sat)
