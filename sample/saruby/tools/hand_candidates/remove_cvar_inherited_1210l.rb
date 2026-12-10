# remove_class_variable of a cvar that is visible but held elsewhere: "cannot remove", not "not defined"
def t(tag) = (puts "#{tag}: #{(yield).inspect}" rescue puts("#{tag}: #{$!.class}: #{$!.message.sub(/0x\h+/, 'X')}"))
class CvP; @@p = 1; end
class CvQ < CvP; end
t(:inherited) { CvQ.send(:remove_class_variable, :@@p) }
t(:none) { CvQ.send(:remove_class_variable, :@@none) }
class CvS; @@s = 1; end
t(:sing) { CvS.singleton_class.send(:remove_class_variable, :@@s) }
t(:own) { CvS.send(:remove_class_variable, :@@s) }
t(:anon) { Module.new.send(:remove_class_variable, :@@x) }
t(:after) { CvQ.class_variable_get(:@@p) }
