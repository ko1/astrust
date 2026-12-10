# round(half:) with a to_str returning a non-String, non-nil raises TypeError
class HB; def to_str; 1; end; end
class HN; def to_str; nil; end; end
[2.5, 25, 2.5r, 2**70+5].each do |v|
  [HB.new, HN.new].each do |h|
    begin; p v.round(half: h); rescue Exception => e; p [e.class, e.message.gsub(/0x\h+/, "0xADDR")]; end
  end
end
