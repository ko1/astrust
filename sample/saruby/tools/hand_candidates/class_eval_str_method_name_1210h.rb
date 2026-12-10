# __method__ through a binding taken inside a class_eval(string) run from a method names that method
class Obj2
  def grab = self.class.class_eval("binding", __FILE__, __LINE__)
end
p Obj2.new.grab.eval("::Kernel.__method__")
def top = Object.class_eval("binding").eval("::Kernel.__method__")
p top
