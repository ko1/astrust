# Time + nil / true / false names the value (not the class)
[nil, true, false, Object.new].each { |v| p((Time.at(0) + v rescue [$!.class, $!.message.sub(/0x\h+/, "XX")])) }
p Time.at(0) + 1.5r == Time.at(1, 500000)
