# Struct.new calls inherited after members exist (2026-12-10)
a = Class.new(Struct) { def self.inherited(k) = (p [:inh, k.superclass.equal?(self), (k.members rescue :nomem)]; super) }
b = a.new(:member) { p [:blk] }
p b.members
