# A :raise hook's caller chain has no Kernel#raise frame (the hook is reported from the raising frame)
def m = raise("boom")
tp = TracePoint.new(:raise) { |t| p [t.lineno, t.raised_exception.message, caller(0).map { _1[/in '(.*)'/, 1] }] }
tp.enable
begin
  raise "a"
rescue
end
begin
  m
rescue
end
begin
  fail ArgumentError, "b"
rescue
end
tp.disable
