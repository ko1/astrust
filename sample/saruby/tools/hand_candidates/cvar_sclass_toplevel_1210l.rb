# @@x in a def inside `class << obj` at the top level: the singleton cref is skipped, so it is the top level (RuntimeError)
def t(tag) = (puts "#{tag}: #{(yield).inspect}" rescue puts("#{tag}: #{$!.class}: #{$!.message[0, 60]}"))
module CVM; @@cv = :mod; end
h = Object.new; h.extend(CVM)
class << h; def s = @@cv; def w = (@@cv = 1); def d = defined?(@@cv); end
t(:read) { h.s }
t(:write) { h.w }
t(:defined) { h.d }
class KzB; @@b = :b; end
class KzA; end
class KzB; class << KzA; def sb = @@b; end; end
t(:outer) { KzA.sb }
class KzC; @@z = :c; class << self; def zz = @@z; end; end
t(:self_sclass) { KzC.zz }
