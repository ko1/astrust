# Regexp#=== with a non-String / non-Symbol sets $~ to nil; Enumerable#grep keeps that; zip uses #each
def t(x) = ("ba" =~ /b/; r = (/x/ === x); [r, $~])
p t([1]), t(3), t(nil), t(:zz)
"ba" =~ /b/
p %w(bar baz).each_slice(1).grep(/x/) { 1 }, $~
"ba" =~ /b/
p %w(bar baz).each_slice(1).grep(/x/), $~
class H < Hash
  def each = super { |k, v| yield [k, "v=#{v}"] }
end
h = H.new; h[:a] = 1
p h.zip([1])
