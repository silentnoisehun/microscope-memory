#!/usr/bin/env python3
"""Verify arithmetic claims in Self-Echo paper. Stdlib only, no network.
Checks Table1 capped queries fall to 2, pool formula, LongMemEval diffs."""
table=[(5,5,5,True),(8,2,8,False),(9,2,10,False),(8,2,8,False),(9,2,9,False),(8,2,8,False),(8,8,8,True),(9,2,9,False),(10,2,10,False)]
for before,after,control,exempt in table:
    if not exempt:
        assert 8<=before<=10 and after==2, (before,after)
assert max(10*10,10+40)==100
assert abs((58.16-52.20)-5.96)<0.02  # paper paired diff 5.97 from unrounded
assert abs((53.68-52.20)-1.48)<0.02
assert abs((49.2-52.2)+3.0)<0.05
assert 4.11<5.97<7.81
print("VERIFIED self-echo table, pool formula, LongMemEval arithmetic")
