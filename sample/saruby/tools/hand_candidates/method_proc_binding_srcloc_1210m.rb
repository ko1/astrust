# Method#to_proc's Binding reports the method's own def (a C method: ["(binding)", 1])
def cap(&b) = b
m = method(:cap).to_proc
p m.binding.source_location == method(:cap).source_location
p m.binding.source_location[1]
p method(:puts).to_proc.binding.source_location
p proc { 1 }.binding.source_location[1]
