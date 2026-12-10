# Range#overlap? is false when the begins are not comparable; String range include? with begin past end
p (1..).overlap?("a"..), ("a"..).overlap?(1..)
p (1..).overlap?(2..), (1..2).overlap?(2..3), (1...2).overlap?(2..3)
p ("z".."a").include?("a"), ("b".."a").include?("a"), ("a".."a").include?("a"), ("a"..."a").include?("a"), ("a".."c").include?("b"), ("a".."c").include?("c")
