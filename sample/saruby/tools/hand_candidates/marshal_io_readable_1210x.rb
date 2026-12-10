# Marshal.load from an IO: after a container promised N more objects, CRuby reads that many bytes ahead
# with #read (marshal data too short on a short read) instead of #getbyte (EOFError); a read-ahead buffer
# serves the following bytes.  Also the String path and multiple dumps in one stream.
require "stringio"
class Tracer < StringIO
  attr_reader :calls
  def getbyte; (@calls ||= []) << :getbyte; super; end
  def read(*a); (@calls ||= []) << [:read, *a]; super; end
end
S2 = Struct.new(:a, :b)
samples = [[1, 2, 3], {foo: [1, "abc"]}, "hello", 300, S2.new(1, [2]), [[], {}, [S2.new(2, 3)]], {1 => 2, 3 => {4 => 5}}]
samples.each do |o|
  s = Marshal.dump(o)
  puts (0...s.bytesize).map { |n|
    r = begin; Marshal.load(StringIO.new(s.byteslice(0, n))); "ok"; rescue Exception => e; e.class.to_s[0, 3]; end
    "#{n}:#{r}"
  }.join(" ")
  t = Tracer.new(s)
  p Marshal.load(t) == o
  p t.calls.size
  p t.calls.first(6)
end
io = StringIO.new(Marshal.dump([1, 2]) + Marshal.dump({a: 1}) + Marshal.dump("x"))
p [Marshal.load(io), Marshal.load(io), Marshal.load(io), (Marshal.load(io) rescue $!.class)]
begin; Marshal.load("\x04\b[\b"); rescue ArgumentError => e; puts e.message; end
begin; Marshal.load(StringIO.new("\x04\b[\bi\x06")); rescue ArgumentError => e; puts e.message; end
begin; Marshal.load(StringIO.new("\x04\b[")); rescue EOFError => e; puts e.message; end
