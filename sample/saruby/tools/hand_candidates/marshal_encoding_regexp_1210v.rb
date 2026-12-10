# Encoding's _dump name is US-ASCII (E false); a loaded Regexp is frozen
p Marshal.dump(Encoding::UTF_8), Marshal.dump(Encoding::US_ASCII)
p Marshal.load(Marshal.dump(Encoding::UTF_8)).equal?(Encoding::UTF_8)
r = Marshal.load(Marshal.dump(/a/i))
p r, r.frozen?, r.options
r = Marshal.load(Marshal.dump([/b/m, /c/]))
p r, r.map(&:frozen?)
