# unpack: x! counts from offset:, @! from the string start
p "z\x01\x00\x00\x02".unpack("C @!4 C", offset: 1)
p "z\x01\x00\x00\x02".unpack("C x!4 C", offset: 1)
p "zz\x01\x00\x00\x02".unpack("C x!4 C", offset: 2)
p "zz\x01\x00\x00\x02".unpack("C @!4 C", offset: 2)
p "\x01\x00\x00\x02".unpack("C x!4 C")
