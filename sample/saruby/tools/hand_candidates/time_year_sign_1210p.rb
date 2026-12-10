# Time.new(str): "year must be 4 or more digits" shows the sign
%w[+00 -1 000 00].each { |s| p((Time.new(s) rescue $!.message)) }
