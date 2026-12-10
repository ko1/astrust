# trap: a Symbol handler is its String; EXIT reports nil after IGNORE; names with NUL are ArgumentError
def t(l); r = yield; puts "#{l}: #{r.inspect}"; rescue Exception => e; puts "#{l}: #{e.class}: #{e.message}"; end
t("EXIT ign") { trap("EXIT", "IGNORE") }
t("EXIT dfl") { trap("EXIT", "SIG_DFL") }
t("sym") { trap("USR1", :bogus_handler) }
t("after sym") { trap("USR1", "DEFAULT") }
t("nul str") { trap("USR1\0", "IGNORE") }
t("nul sym") { trap(:"USR1\0", "IGNORE") }
t("kill nul") { Process.kill("USR1\0", $$) }
