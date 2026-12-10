# A Warning.warn that raises stops the code that warned, after the definition / assignment was made (rb_warn), and
# removing / undefining object_id, __send__, initialize warns.
module Warning
  def self.warn(m, **) = raise(RuntimeError, m.lines.first.chomp.sub(/\A.*warning: /, ""))
end
$VERBOSE = true
k = Class.new do
  def a = 1
  attr_reader :r
  def i = 1
  def initialize; end
end
def t = (yield; :no_raise) rescue [$!.class, $!.message]
p t { k.class_eval { def a = 2 } }
p t { k.send(:define_method, :a) { 3 } }
p t { k.class_eval { attr_reader :r } }
p t { eval("def zz; end; def zz; end") }
p k.new.a
p t { Object.const_set(:WR1210, 1); Object.const_set(:WR1210, 2) }, WR1210
p t { eval("WR1210B = 1; WR1210B = 2") }, WR1210B
p t { k.send(:remove_method, :initialize) }
p t { k.send(:undef_method, :object_id) }
p t { k.send(:remove_method, :i) }
$VERBOSE = nil
p t { k.class_eval { def a = 5 } }, k.new.a
