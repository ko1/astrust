# a module's alias_method of an Object method warns (deprecated), and can't alias its own `private :class`
$stderr = $stdout
Warning[:deprecated] = true
[Module.new { private :class }, Module.new { prepend Module.new { private :class } }].each do |mod|
  p((mod.alias_method :xyz, :class rescue $!.message.sub(/0x\h+/, "")))
end
module AliasFb1211; alias orig_to_s to_s; end
p AliasFb1211.instance_method(:orig_to_s).name
