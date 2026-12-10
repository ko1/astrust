# a negative bignum beyond 64 bits is "too big", within 64 bits "out of range" (NUM2UIDT)
def t; yield; rescue Exception => e; [e.class, e.message]; end
[-2**64, -2**64 - 1, -2**63 - 1, -(2**64 - 1), 2**64, 2**70].each do |v|
  p [v, t { Process.initgroups("nobody", v) }]
end
