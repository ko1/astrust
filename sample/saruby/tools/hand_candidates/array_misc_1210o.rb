# Array#find argc before the Enumerator, filter-in-place frozen in the block, values_at overflow
def t; p yield; rescue Exception => e; p [e.class, e.message.sub(/0x\h+/, "0xX")]; end
a = [1, 2, 3]
t { a.find(nil, 2, 3) }
t { a.detect(1, 2) }
t { a.find { |x| x > 1 } }
t { b = [1, 2, 3, 42]; b.keep_if { b.freeze; false } }
t { b = [1, 2, 3]; b.reject! { b.freeze; true } }
t { b = [1, 2, 3]; b.select! { b.freeze; true } }
t { b = [1, 2]; b.uniq! { b.freeze; 1 } }
t { b = [1, 2, 3, 42]; begin; b.keep_if { |x| b.freeze if x == 2; x != 1 }; rescue => e; [e.class, b]; end }
t { [1, 2].values_at(0, 1, 0..2**63-1) }
t { [1, 2].values_at(0, 0..-1) }
