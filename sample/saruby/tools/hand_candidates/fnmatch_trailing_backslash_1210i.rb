# File.fnmatch: a trailing backslash is dropped unless FNM_NOESCAPE
[["a\\", "a"], ["a\\", "a\\"], ["\\", "\\"], ["\\", ""], ["*\\", "ab"], ["?\\", "a"], ["[a]\\", "a"]].each do |pat, s|
  p [pat, s, File.fnmatch(pat, s), File.fnmatch(pat, s, File::FNM_NOESCAPE), File.fnmatch(pat, s, File::FNM_PATHNAME)]
end
