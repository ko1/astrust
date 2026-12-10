# the result of a failed conversion is named nil / true / false, not NilClass
o = Object.new
def o.to_int = nil
begin; Process.setrlimit(:CPU, o); rescue TypeError => e; puts e.message; end
def o.to_int = true
begin; Process.setrlimit(:CPU, o); rescue TypeError => e; puts e.message; end
