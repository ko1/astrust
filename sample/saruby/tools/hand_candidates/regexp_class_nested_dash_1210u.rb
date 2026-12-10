# Onigmo quirk: in a character class `a-[...]` drops the low operand and the '-'; a literal right after the nested class
# then ends a range that starts at the dropped operand
CASES = {
  "[a-[bc]]"      => %w[a b c - d],
  "[x-[bc]]"      => %w[x b c -],
  "[a-[^bc]]"     => %w[a b c d -],
  "[a-c[e-g]]"    => %w[a b c d e g h],
  "[ab-[cd]]"     => %w[a b c d e -],
  "[a-[cd]e]"     => %w[a b c d e f -],
  "[ab-[cd]ef]"   => %w[a b c d e f -],
  "[abc-[d]]"     => %w[a b c d e -],
  "[xb-[cd]]"     => %w[a b c d x -],
}
CASES.each do |src, subjects|
  re = Regexp.new(src)
  p [src, subjects.map { |s| !!(re =~ s) }]
end
p [/[a-[b-d]]/ =~ "c", /[a-[b-d]]/ =~ "-"]
