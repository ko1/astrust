def t; p yield; rescue Exception => e; p [e.class, e.message]; end
t { "abcab".tr({"ab"=>"x"}) }
t { "abc".tr({}) }
t { "abc".tr({"a"=>1}) }
t { "abc".tr({"a"=>nil}) }
t { "abc".tr({1=>"x"}) }
t { "abc".tr("a","b") }
t { "abc".tr(Hash.new("Z")) }
t { "abc".tr({"a"=>"x"}, "y") }
t { "あb".tr({"あ"=>"い"}) }
t { "abc".tr({"a"=>"é"}).encoding }
t { "aaa".tr!({"b"=>"c"}) }
t { "ABC".tr({"a"=>"x"}) }
t { Class.new(String).new("abc").tr({"a"=>"x"}).class }
t { "abc".tr(Hash.new{|h,k| k.upcase}) }
t { "a\xFFb".tr({"a"=>"x"}) }
t { "abc".tr({"a"=>""}) }
t { "abc".tr({""=>"x"}) }
t { "abc".tr("a") }
t { "abc".tr(nil) }
t { "abc".freeze.tr!({"a"=>"x"}) }
t { "abc".tr({"a"=>"x"}.freeze) }
t { "a^b-c".tr({"^"=>"x", "-"=>"y"}) }
t { "abc".tr_s({"a"=>"x"}) }
t { "abc".tr!({"a"=>"x"}) }
t { "abc".tr!({"z"=>"x"}) }
