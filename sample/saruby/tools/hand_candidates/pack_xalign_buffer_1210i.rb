# pack "x!N" aligns the bytes packed in this call, not the buffer: contents
b = +"z"; [1, 2].pack("C x!4 C", buffer: b); p b
b = +"zzz"; [1, 2].pack("C x!4 C", buffer: b); p b
p [1, 2].pack("C x!4 C")
b = +"zz"; [1, 2].pack("C @!4 C", buffer: b); p b
b = +"zz"; [1, 2].pack("C @4 C", buffer: b); p b
