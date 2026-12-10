# look-behind: every top-level alternative has a fixed length, and a negative look-behind holds no capture
pats = [
  '(?<=a?)b', '(?<=(a|bc))b', '(?<=x(?:a|bc))b', '(?<!(a))b', '(?<=a{1,2})b', '(?<=a|bc)b', '(?<!a|bc)b',
  '(?<=ab|c)b', '(?<=(a))b', '(?<=\w\d)b', '(?<=a{2})b', '(?<=(?<=a)b)c', '(?<!(?:a|bc))b',
]
pats.each do |s|
  begin
    r = Regexp.new(s)
    p [s, :ok, r.match?("aab abc bc xab")]
  rescue RegexpError => e
    p [s, e.message]
  end
end
