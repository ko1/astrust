# Integer#times without a block: a Bignum receiver is its own size
p (2**64).times.size, (-(2**64)).times.size, (2**64).times.first(2), 5.times.size, (-3).times.size
