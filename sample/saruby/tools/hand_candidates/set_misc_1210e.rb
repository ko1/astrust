# Array#join type-checks its separator even when empty; Set#add? on a frozen Set; Set subclass: ^ / delete_if / keep_if
# follow set.rb, #new / #merge call an overridden #add; Enumerable#to_h's "wrong element type nil"
require "set"
class MySet < Set; end
def t(l)
  r = begin
    yield
  rescue Exception => e
    [:exc, e.class, e.message[0, 60]]
  end
  puts "#{l}: #{r.inspect}"
end
t("join1") { [].join(1) }
t("join2") { Set[].join(1) }
t("join3") { [1].join(1) }
t("add?") { Set[1, 2].freeze.add?(1) }
t("add?2") { Set[1, 2].freeze.add?(3) }
t("xor1") { MySet[1, 2, 3] ^ Set[2, 3, 4] }
t("xor2") { MySet[1, 2, 3] ^ [2, 3, 4] }
t("xor3") { MySet[1, 2, 3] ^ nil }
t("xor4") { Set[1, 2, 3] ^ nil }
t("xor5") { Set[1, 2, 3] ^ Set[2, 3, 4] }
t("dif1") { s = MySet[1, 2, 3]; r = s.delete_if { s << 1 }; [r, s] }
t("dif2") { s = Set[1, 2, 3]; s.delete_if { s << 1 } }
t("kif1") { s = MySet[1, 2, 3]; r = s.keep_if { s << 1; false }; [r, s] }
t("kif2") { s = MySet[1, 2, 3]; s.keep_if { |x| x > 1 } }
t("add_ov") { c = Class.new(Set) { def add(x) = super(x.to_s) }; [c.new([1]).to_a, c.new([1]) { |x| x + 1 }.to_a, c.new.merge([5], [6]).to_a] }
t("to_h_nil") { Set[1].to_h { nil } }
t("to_h_true") { Set[1].to_h { true } }
t("to_h_int") { Set[1].to_h { 5 } }
t("to_h_sym") { [1].each.to_h { :a } }
t("ary_to_h_nil") { [1].to_h { nil } }
t("ary_to_h_nil2") { [nil].to_h }
t("ary_to_h_int") { [1].to_h }
