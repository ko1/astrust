# exit / SystemExit.new status: NUM2INT range, Float conversion, success?, extra args
def t(label)
  r = begin
    yield
  rescue Exception => e
    [e.class, e.message]
  end
  puts "#{label}: #{r.inspect}"
end
class ToI; def to_int; 7; end; end
vals = [0, 1, 255, 256, -1, 2**31 - 1, 2**31, -(2**31), -(2**31) - 1, 2**40, -(2**40), 2**62, 2**63, -(2**63), 2**70,
        2.9, -2.9, 0.5, 1e10, 2.0**31, Float::NAN, Float::INFINITY, -Float::INFINITY, true, false, nil, "s", :sym, ToI.new, [1]]
vals.each do |v|
  l = v.is_a?(Float) || v.is_a?(Integer) || v == true || v == false || v.nil? ? v.inspect : v.class.to_s
  t("exit(#{l})") { begin; exit(v); rescue SystemExit => e; [e.status, e.success?, e.message]; end }
  t("new(#{l})") { e = SystemExit.new(v); [e.status, e.success?, e.message.class] }
  t("new(#{l},'m')") { e = SystemExit.new(v, "m"); [e.status, e.success?, e.message] }
end
t("new()") { e = SystemExit.new; [e.status, e.success?, e.message] }
t("new('m')") { e = SystemExit.new("m"); [e.status, e.message] }
t("new(1,'m',3)") { SystemExit.new(1, "m", 3) }
t("new(1,2,3)") { SystemExit.new(1, 2, 3) }
t("new(nil,'a')") { SystemExit.new(nil, "a") }
t("exit()") { begin; exit; rescue SystemExit => e; [e.status, e.success?, e.message]; end }
t("exit(1,2)") { exit(1, 2) }
%w[2**40 -2**31 2.9 true false 255 256].each do |s|
  out = `#{RbConfig.ruby} -e 'exit!(#{s})' 2>&1`
  t("exit!(#{s})") { [out, $?.exitstatus] }
end

# success? reads the status as a wait status
p [0, 1, 128, 255, 256, 65536, 3 << 16, 1 << 24, -256, -2147483648].map { |s| SystemExit.new(s).success? }
