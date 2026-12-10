s = Set[1, 2, 3]
d = Marshal.dump(s)
p d.size
l = Marshal.load(d)
p l, l == s, l.size, l.include?(2)
class MarshalSet1210 < Set; end
m = Marshal.load(Marshal.dump(MarshalSet1210[1, [2]]))
p m, m.class, m == MarshalSet1210[1, [2]]
p Marshal.dump(Set.new).size, Marshal.load(Marshal.dump(Set.new))
