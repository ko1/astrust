# GC-stress repro for Rust-buffer Values held across Ruby calls (portable)
def churn; 30.times { "x" * 20; [1, 2, 3].map(&:to_s) }; end
class Obj; def inspect; churn; "OBJ#{"y" * 3}"; end; end
class Ins; def initialize; @a = "a" * 5; @b = [1, "b"]; @c = Obj.new; end; end
puts Ins.new.inspect.sub(/0x\h+/, "0x")
class TA; def to_ary; churn; [1, [2, "z" * 3]]; end; end
p [[TA.new, 3], TA.new].flatten
p [1, TA.new, [TA.new]].flatten(2)
p Array.new(10) { |i| "s#{i}" }.sample(4, random: Random.new(3))
p Array.new(10) { |i| "s#{i}" }.sample(random: Random.new(3))
p (1..5).each_slice(2).inspect, [1, "q" * 4].each_with_index.inspect
p [Obj.new].each.inspect
p "abc".each_char.with_index(1).inspect
class Vis; def pub; end; private def priv; end; protected def prot; end; end
p Vis.new.public_methods(false).sort, Vis.new.private_methods(false).sort, Vis.new.protected_methods(false).sort
p Vis.instance_methods(false).sort, Vis.private_instance_methods(false).sort
$g = 1
trace_var(:$g) { |v| churn; $tv = v.to_s + "!" }
$g = "hello" * 2
puts $tv
untrace_var(:$g)
begin
  begin; raise "inner"; rescue => e; churn; raise TypeError, "outer"; end
rescue => e
  churn
  puts e.full_message(highlight: false).lines.map { |l| l.sub(/^.*:\d+:in /, "") }.grep(/outer|inner/)
end
class MD; def initialize; @x = ["m" * 4, {k: "v" * 3}]; end; def marshal_dump; churn; @x; end; def marshal_load(x); churn; @x = x; end; attr_reader :x; end
p Marshal.load(Marshal.dump([MD.new, MD.new, "s" * 3])).map { |m| m.respond_to?(:x) ? m.x : m }
class UD; def initialize(s); @s = s; end; def _dump(l); churn; @s; end; def self._load(s); churn; new(s); end; attr_reader :s; end
p Marshal.load(Marshal.dump([UD.new("ud" * 2), UD.new("e")])).map(&:s)
IO.popen(["echo", "po" * 2, "q" * 3]) { |io| churn; puts io.read }
IO.popen("echo sh#{"x" * 3}") { |io| churn; puts io.read }
pid = spawn("echo", "sp" * 2, out: ["/dev/null", "w"]); Process.wait(pid)
t = Thread.new { sleep }; Thread.pass; churn; p t.inspect.sub(/0x\h+/, "").sub(/ .*:\d+/, " L"); t.kill; t.join
