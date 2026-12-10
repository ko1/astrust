# Mutex#lock / #synchronize in a trap handler raise ThreadError; try_lock does not; the context ends with the handler
trap("USR1") { $r = (Mutex.new.synchronize { :locked } rescue [$!.class, $!.message]); $t = Mutex.new.try_lock }
Process.kill("USR1", $$); sleep 0.1
p $r, $t
p Mutex.new.synchronize { :ok }
