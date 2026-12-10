# Kernel#instance_variables_to_inspect is a default private method (nil = all ivars);
# Object#inspect reaches it through rb_check_funcall, so an own respond_to? is asked first.
p Object.new.respond_to?(:instance_variables_to_inspect)
p Object.new.respond_to?(:instance_variables_to_inspect, true)
p Object.private_method_defined?(:instance_variables_to_inspect)
p Object.new.method(:instance_variables_to_inspect).owner rescue p $!.class
p Object.new.send(:instance_variables_to_inspect)
class Log
  def initialize; @a = 1; @b = 2; end
  def respond_to?(m, priv = false) = ($log << [m, priv]; super)
end
$log = []
Log.new.inspect
p $log
class Hide
  def initialize; @a = 1; @b = 2; end
  def respond_to?(m, priv = false) = m == :instance_variables_to_inspect ? false : super
  private def instance_variables_to_inspect = [:@a]
end
p Hide.new.inspect.sub(/0x\h+/, "X")
class Show
  def initialize; @a = 1; @b = 2; end
  private def instance_variables_to_inspect = [:@b]
end
p Show.new.inspect.sub(/0x\h+/, "X")
class Plain; def initialize; @x = 1; @y = [2]; end; end
p Plain.new.inspect.sub(/0x\h+/, "X")
