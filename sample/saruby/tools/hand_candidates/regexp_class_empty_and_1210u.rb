# an empty side of && in a character class is the empty set (so the class matches nothing; a negated one matches everything)
p [(/[a&&]/ =~ "a"), (/[&&a]/ =~ "a"), (/[a&&b]/ =~ "a"), (/[a&&]/ =~ "&"), (/[^a&&]/ =~ "a")]
p [(/[&&a]/ =~ "&"), (/[a&&]b/ =~ "ab"), (/[ab&&]/ =~ "b"), (/[&&]/ =~ "&"), (/x[&&a]/ =~ "x")]
p [(/[a-c&&b-d]/ =~ "c"), (/[^&&a]/ =~ "z"), "abc".scan(/[a-c&&]/), "abc".gsub(/[^a&&]/, "-")]
