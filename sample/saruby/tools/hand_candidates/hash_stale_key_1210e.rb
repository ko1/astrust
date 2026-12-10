# Hash.new(capacity: "a") is a TypeError; a Hash whose Array key was mutated after
# insertion: transform_values! replaces in place, dup / == / eql? keep the stale table, shift inside an iteration deletes by key
def t(l)
  r = begin
    yield
  rescue Exception => e
    [:exc, e.class, e.message[0, 60]]
  end
  puts "#{l}: #{r.inspect}"
end
t("cap1") { Hash.new(capacity: "a") }
t("cap2") { Hash.new(capacity: 3).size }
t("cap3") { Hash.new(capacity: nil) }
def mk
  ak = [1]
  h = { ak => 1, :b => 2 }
  ak << 2
  h
end
t("tv!") { h = mk; h.transform_values!(&:to_s); h.inspect }
t("tv!2") { h = mk; h.transform_values! { |v| v * 2 }; h.size }
t("dup==") { h = mk; h == h.dup }
t("dup eql?") { h = mk; h.eql?(h.dup) }
t("dup size") { h = mk; h.dup.size }
t("shift_iter") { h = mk; h.each { |k, v| h.shift }; h.inspect }
t("shift") { h = mk; [h.shift, h.size] }
t("replace") { h = mk; g = {}; g.replace(h); [g.size, g == h] }
t("shift_iter_ok") { h = { a: 1, b: 2 }; h.each { |k, v| h.shift }; h.inspect }
