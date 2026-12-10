# File.realpath of /dev/fd/N for a pipe: realpath(3) says ENOENT, the magic link stands for itself
if File.directory?("/proc/self/fd")
  IO.pipe do |r, w|
    path = "/dev/fd/#{r.fileno}"
    x = File.realpath(path)
    p x.match?(%r{\A/proc/\d+/fd/\d+\z}), File.identical?(x, path), File.pipe?(x)
  end
else
  p true, true, true
end
begin; File.realpath("/nonexistent_dir_1210t/x"); rescue SystemCallError => e; p e.class; end
