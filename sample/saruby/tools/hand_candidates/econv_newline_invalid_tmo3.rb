ins = ["\xE1\r\xC3", "\xE1\ra", "a\r\n\xE1", "\r", "\xE1\r"]
tgts = ["UTF-16LE", "UTF-32BE", "UTF-8"]
opts = [{universal_newline: true}, {crlf_newline: true}, {cr_newline: true}, {}]
ins.each do |s|
  tgts.each do |t|
    opts.each do |o|
      r = begin
        s.dup.force_encoding("UTF-8").encode(t, invalid: :replace, **o).bytes.inspect
      rescue => e
        e.class.to_s
      end
      puts "#{s.inspect} #{t} #{o.inspect} #{r}"
    end
  end
end
