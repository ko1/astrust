# a utc_offset string with a NUL raises "string contains null byte"
s = "+09:00\0"
[-> { Time.now.getlocal(s) }, -> { Time.new(2000, 1, 1, 0, 0, 0, s) }, -> { Time.at(0, in: s) },
 -> { Time.new("2000-01-01 00:00:00", in: s) }, -> { Time.now.localtime(s) }, -> { Time.new(2000, in: s) },
 -> { Time.at(0, in: "Z\0") }].each { |f| begin; f.call; puts "ok"; rescue => e; p [e.class, e.message]; end }
p Time.at(0, in: "+09:00").utc_offset
