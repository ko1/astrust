# MatchData#[] with a String name: a non-ASCII name in a different encoding than the regexp's is an IndexError (begin / values_at are not)
key = "\u{30ad 30fc}"; m2 = /(?<#{key}>.*)/.match("xxx")
m3 = /(?<ab>.*)/.match("xxx")
p [key, key.dup.force_encoding("Shift_JIS"), key.dup.force_encoding("BINARY"), key.encode("UTF-16LE")].map { |k| (m2[k] rescue $!.class) }
p [key.dup.force_encoding("Shift_JIS"), key.dup.force_encoding("BINARY")].map { |k| (m2.begin(k) rescue $!.class) }
p ["ab".encode("Shift_JIS"), "ab".b, "ab".encode("UTF-16LE")].map { |k| (m3[k] rescue $!.class) }
