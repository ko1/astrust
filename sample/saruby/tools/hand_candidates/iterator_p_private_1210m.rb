# Kernel#iterator? exists next to block_given? (both private)
p Object.private_method_defined?(:block_given?)
p Object.private_method_defined?(:iterator?)
p Kernel.private_instance_methods.include?(:iterator?)
def m; block_given?; end
p m { }, m
