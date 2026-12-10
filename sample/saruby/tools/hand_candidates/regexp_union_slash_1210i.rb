# Regexp.escape leaves "/" alone; Regexp.union embeds regexps without escaping "/" (to_s / inspect still do)
p Regexp.escape("a/b-c"), Regexp.union("a/b").source, Regexp.union("a/b", "c/d").source
p Regexp.union(/a\/b/, "c").source, Regexp.union(/a\/b/, /c/i).source, Regexp.union(/a\/b/).source
re = Regexp.union(/\//, "")
p re.to_s, re.source, re.inspect
p(/a\/b/.to_s, /a\/b/.source, Regexp.new("a/b").inspect)
