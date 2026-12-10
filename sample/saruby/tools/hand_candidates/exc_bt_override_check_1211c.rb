# $@ and full_message validate what an overridden #backtrace returns (TypeError unless nil / Array of String)
def g; yield; rescue Exception => x; [x.class, x.message]; end
ec = Class.new(StandardError) { def backtrace = :backtrace }
begin; raise ec, "m"; rescue ec => e; p g { $@ }; p g { e.full_message }; end
ec2 = Class.new(StandardError) { def backtrace = [1] }
begin; raise ec2, "m"; rescue ec2 => e; p g { $@ }; p g { e.full_message }; end
ec3 = Class.new(StandardError) { def backtrace = ["a:1"] }
begin; raise ec3, "m"; rescue ec3 => e; p g { $@ }; p g { e.full_message(highlight: false) }; end
ec4 = Class.new(StandardError) { def backtrace = nil }
begin; raise ec4, "m"; rescue ec4 => e; p g { $@ }; end
