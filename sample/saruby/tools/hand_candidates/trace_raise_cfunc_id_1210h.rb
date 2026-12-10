# :raise from a builtin names the builtin and comes before its c_return
def m = {}.fetch(:x)
ev = []
tp = TracePoint.new(:raise) { |t| ev << [t.method_id, t.defined_class, t.lineno, t.raised_exception.class] }
tp.enable do
  begin; m; rescue KeyError; end
  begin; [1].fetch(9); rescue IndexError; end
  begin; raise "x"; rescue; end
  begin; [1].each { raise "y" }; rescue; end
end
p ev
ev = []
tp = TracePoint.new(:raise, :c_return) { |t| ev << [t.event, t.method_id] if t.method_id == :fetch }
tp.enable { begin; m; rescue KeyError; end }
p ev
