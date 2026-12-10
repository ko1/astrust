# MatchData.new is undefined (NoMethodError), also for a subclass
def t = (begin; p yield; rescue Exception => e; p [e.class, e.message[0, 60]]; end)
t { MatchData.new }
t { MatchData.allocate }
class MD2 < MatchData; end
t { MD2.new }
p MatchData.respond_to?(:new), MD2.respond_to?(:new), MD2.respond_to?(:allocate)
