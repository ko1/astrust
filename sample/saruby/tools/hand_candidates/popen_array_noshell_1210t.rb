# IO.popen with an Array never goes through the shell, even for a lone String element
cmds = [["exit 3"], ["true; false"], ["echo hi"], ["true"], [["true", "x"]], ["true", "x"], [{"A" => "1"}, "exit 3"], ["exit 3", "x"], ["exit"]]
cmds.each do |c|
  r = begin
    IO.popen(c, err: File::NULL) { |io| io.read }
    $?.exitstatus
  rescue SystemCallError => e
    [e.class, e.message]
  end
  p [c, r]
end
p IO.popen("exit 3 && true", err: File::NULL) { |io| io.read } && $?.exitstatus
