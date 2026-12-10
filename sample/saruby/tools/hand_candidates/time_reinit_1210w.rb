# Time#initialize on a Time that is already initialized is a TypeError and leaves it unchanged;
# an allocated Time takes one initialize
t = Time.utc(2000, 1, 1)
p((t.send(:initialize, 2013, 3, 14) rescue $!), t)
t = Time.now
p((t.send(:initialize) rescue $!.class))
t = Time.at(0)
p((t.send(:initialize, 2001) rescue $!.message), t.to_i)
a = Time.allocate
a.send(:initialize, 2000, 1, 2)
p a.year, a.month, a.day
p((a.send(:initialize, 2001) rescue $!), a.year)
class MyT < Time; def initialize(*a) = super; end
m = MyT.new(2000, 1, 2)
p m.class, m.year
p((m.send(:initialize, 2002) rescue $!), m.year)
p Time.new(2000, 1, 2).year, Time.new("2001-02-03 04:05:06 +00:00").month
d = Time.utc(2005).dup
p((d.send(:initialize, 2006) rescue $!), d.year)
