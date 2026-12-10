// Small reflection / system methods that complete the core classes.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::array::*;
use crate::args::Rooted;
use crate::cfa;
use crate::builtins::numeric_methods::num_to_long;
use crate::builtins::object::to_sym_arg;
use crate::builtins::sys;
use crate::string::*;
use crate::symbol::{intern, sym_bytes, sym_str};
use crate::value::*;
use crate::vm::*;

cfa!(m_deprecate_constant, |c, a, _b| {
    let s = crate::args::Fixed::class(a.recv().v(c));   // a Module never moves
    for i in 0..a.len() {
        let n = to_sym_arg(c, a.arg(i).v(c))?;
        if !c.class(s.v(c)).consts.contains_key(&n) {
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("constant {}::{} not defined", class_path(c, s.v(c)), sym_str(n)), Value::sym(n), s.v(c))?;
            return Err(raise_exc(c, e));
        }
        if !c.class(s.v(c)).is_deprecated(n) { c.class_mut(s.v(c)).cx_mut().deprecated.push(n); }
        CONST_VIS.store(true, std::sync::atomic::Ordering::Relaxed);
        c.vm().const_serial.set(c.vm().const_serial.get() + 1);
    }
    Ok(s.v(c))
});
fn cvar_seen_from(c: &Ctx, k: Value, n: Sym) -> bool {
    let cd = c.class(k);
    let base = if cd.is_singleton && is_class_or_module(cd.attached) { cd.attached } else { k };
    crate::rt::cvar_lookup(c, base, n).is_some()
}
cfa!(m_remove_cvar, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    if !sym_bytes(n).starts_with(b"@@") {
        let e = make_name_error(c, c.vm().c_name_error.get(), &format!("wrong class variable name {}", sym_str(n)), a.arg(0).v(c), a.recv().v(c))?;
        return Err(raise_exc(c, e));
    }
    crate::vm::check_frozen(c, a.recv().v(c))?;
    match c.class_mut(a.recv().v(c)).cvars.remove(&n) {
        Some(v) => Ok(v),
        None => {
            // a cvar seen from here but held by an ancestor (or the attached class of a singleton) cannot be removed from here
            let held = cvar_seen_from(c, a.recv().v(c), n);
            let msg = if held { format!("cannot remove {} for {}", sym_str(n), class_path(c, a.recv().v(c))) } else { format!("class variable {} not defined for {}", sym_str(n), class_path(c, a.recv().v(c))) };
            let e = make_name_error(c, c.vm().c_name_error.get(), &msg, Value::sym(n), a.recv().v(c))?; Err(raise_exc(c, e))
        }
    }
});
cfa!(m_undefined_instance_methods, |c, a, _b| {
    let names: Vec<Value> = c.class(a.recv().v(c)).mtbl.iter().filter(|(_, me)| matches!(c.me_ref(**me).map(|m| &m.kind), Some(MKind::Undef))).map(|(n, _)| Value::sym(*n)).collect();
    Ok(c.ary_from_vec(names))
});
cfa!(le_path, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"path"))) });
cfa!(nme_private_call, |c, a, _b| { Ok(Value::bool(a.recv().v(c).is_heap() && crate::heap::obj_flags(a.recv().v(c)) & crate::object::FL_PRIVATE_CALL != 0)) });
cfa!(sig_initialize, |c, a, _b| {
    // esignal_init: a signal number takes a name too, a name alone
    if a.is_empty() || (!a.arg(0).v(c).is_fixnum() && a.len() > 1) { return argc_err(c, a.len(), 1, 1); }
    if a.len() > 2 { return argc_err(c, a.len(), 1, 2); }
    // the exception and the message argument stay in their slots
    let (no, name) = if a.arg(0).v(c).is_fixnum() {
        let n = a.arg(0).v(c).as_fix();
        let nm = match a.get(1) { Some(m) => to_rstring(c, m.v(c))?, None => match crate::builtins::process::signame(n as i32) { Some(x) => format!("SIG{}", x), None => return arg_err(c, format!("invalid signal number ({})", n)) } };
        (n, nm)
    } else {
        if a.len() > 1 { return argc_err(c, a.len(), 1, 1); }
        let n = crate::builtins::process::signo_arg(c, a.arg(0).v(c))?;
        (n as i64, format!("SIG{}", crate::builtins::process::signame(n).unwrap_or("")))
    };
    ivar_set_raw(c, a.recv().v(c), intern(b"signo"), Value::fix(no));
    let m = match a.get(1) { Some(x) if a.arg(0).v(c).is_fixnum() && is_string(x.v(c)) => x.v(c), _ => c.str_new(name.as_bytes()) };
    ivar_set_raw(c, a.recv().v(c), crate::symbol::s::mesg, m);
    Ok(NIL)
});
// interrupt_init: SignalException#initialize(SIGINT, message = "Interrupt").
cfa!(interrupt_init, |c, a, b| {
    a.check_argc(c, 0, 1)?;
    let m = match a.get(0) { Some(m) => m.v(c), None => c.str_new_enc(b"Interrupt", crate::object::ENC_ASCII) };
    // the by-value entry stages the receiver and both arguments at once
    sig_initialize::call(c, a.recv().v(c), &[Value::fix(2), m], b)
});
cfa!(sig_signo, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"signo"))) });
use crate::builtins::math::{num_to_dbl, domain_err};
cfa!(m_expm1, |c, a, _b| { let f = num_to_dbl(c, a.arg(0).v(c))?; Ok(c.float_new(f.exp_m1())) });
cfa!(m_gamma, |c, a, _b| {
    let f = num_to_dbl(c, a.arg(0).v(c))?;
    if f == f64::NEG_INFINITY || (f < 0.0 && f == f.floor()) { return domain_err(c, "gamma"); }
    if f == f.floor() && (1.0..=23.0).contains(&f) { let mut r = 1.0f64; let mut k = 2.0; while k < f { r *= k; k += 1.0; } return Ok(c.float_new(r)); }
    Ok(c.float_new(sys::tgamma(f)))
});
cfa!(m_lgamma, |c, a, _b| {
    let f = num_to_dbl(c, a.arg(0).v(c))?;
    if f == f64::NEG_INFINITY { return domain_err(c, "lgamma"); }
    let (r, sign) = if f == 0.0 { (f64::INFINITY, if f.is_sign_negative() { -1 } else { 1 }) } else { let mut sign = 1i32; let r = sys::lgamma_r(f, &mut sign); (r, if sign < 0 { -1 } else { 1 }) };
    let rv = c.float_new(r);
    Ok(c.ary_new_from(&[rv, Value::fix(sign)]))
});
cfa!(m_erf, |c, a, _b| { let f = num_to_dbl(c, a.arg(0).v(c))?; Ok(c.float_new(sys::erf(f))) });
cfa!(m_erfc, |c, a, _b| { let f = num_to_dbl(c, a.arg(0).v(c))?; Ok(c.float_new(sys::erfc(f))) });
cfa!(m_cbrt, |c, a, _b| { let f = num_to_dbl(c, a.arg(0).v(c))?; let mut r = sys::cbrt(f); if r.is_finite() && !(f == 0.0 && r == 0.0) { r = (2.0 * r + (f / r / r)) / 3.0; } Ok(c.float_new(r)) });
// GC.stat_heap([heap [, key]]): saruby has one heap of fixed-size slots (heap 0).
cfa!(k_global_variables, |c, _a, _b| {
    if crate::builtins::ractor::multi() { crate::builtins::ractor::global_variables_check(c)?; }
    c.park(1, |c, p| {
    p.set(0, c.ary_new());
    // the built-in names first (CRuby's order), then the others by name: the table's own order is a hash order
    let mut user: Vec<Vec<u8>> = c.vm().globals.borrow().keys().map(|k| sym_bytes(*k).to_vec()).collect();
    user.sort();
    let mut names: Vec<Vec<u8>> = vec![];
    for n in ["$0", "$PROGRAM_NAME", "$:", "$LOAD_PATH", "$\"", "$LOADED_FEATURES", "$$", "$*", "$?", "$!", "$@", "$~", "$&", "$`", "$'", "$+", "$VERBOSE", "$DEBUG", "$FILENAME", "$<", "$,", "$;", "$.", "$_", "$-w", "$-v", "$-d", "$-I", "$-0", "$-a", "$-i", "$-l", "$-p", "$stdin", "$stdout", "$stderr", "$>", "$/", "$\\", "$="] {
        names.push(n.as_bytes().to_vec());
    }
    for u in user { if !names.contains(&u) { names.push(u); } }
    for n in names { c.ary_push(p.get(0), Value::sym(intern(&n))); }
    Ok(p.get(0))
    })
});
cfa!(k_test, |c, a, _b| {
    a.check_argc(c, 1, 3)?;
    let cmd = if is_string(a.arg(0).v(c)) { *c.str_bytes(a.arg(0).v(c)).first().unwrap_or(&b'?') } else { num_to_long(c, a.arg(0).v(c))? as u8 };
    let name = match cmd {
        b'e' => "exist?", b'f' => "file?", b'd' => "directory?", b'r' => "readable?", b'R' => "readable_real?", b'w' => "writable?", b'W' => "writable_real?",
        b'x' => "executable?", b'X' => "executable_real?", b's' => "size?", b'z' => "zero?", b'l' => "symlink?", b'p' => "pipe?", b'S' => "socket?",
        b'b' => "blockdev?", b'c' => "chardev?", b'u' => "setuid?", b'g' => "setgid?", b'k' => "sticky?", b'o' => "owned?", b'O' => "owned?", b'G' => "grpowned?",
        b'M' => "mtime", b'A' => "atime", b'C' => "ctime", b'-' => "identical?",
        b'=' | b'<' | b'>' => {
            if a.len() != 3 { return argc_err(c, a.len(), 3, 3); }
            // the first mtime result parked; a[2] is read from its slot after the first mtime call (it collects)
            return c.park(1, |c, p| {
                p.set(0, funcall(c, c.vm().c_file.get(), intern(b"mtime"), &[a.arg(1).v(c)], std::ptr::null())?);
                let t2 = funcall(c, c.vm().c_file.get(), intern(b"mtime"), &[a.arg(2).v(c)], std::ptr::null())?;
                funcall(c, p.get(0), intern(if cmd == b'=' { b"==" } else if cmd == b'<' { b"<" } else { b">" }), &[t2], std::ptr::null())
            });
        }
        _ => return arg_err(c, format!("unknown command '{}'", cmd as char)),
    };
    if a.len() != if cmd == b'-' { 3 } else { 2 } { return argc_err(c, a.len(), if cmd == b'-' { 3 } else { 2 }, if cmd == b'-' { 3 } else { 2 }); }
    funcall(c, c.vm().c_file.get(), intern(name.as_bytes()), &a.from(1).vals(c), std::ptr::null())
});
cfa!(io_wait, |c, a, _b| {
    // wait(events, timeout) or wait(timeout = nil, mode = :read)
    // slot: the timeout (the IO and the arguments are read from their slots)
    c.park(1, |c, p| {
    let (fd, buffered) = { let io = crate::builtins::io::get_io(c, a.recv().v(c))?; (io.fd, io.rpos < io.rbuf.len()) };
    // io.c io_wait: two non-Symbol arguments are (events, timeout); otherwise modes and at most one timeout
    let int_form = a.len() == 2 && !a.arg(0).v(c).is_sym() && !a.arg(1).v(c).is_sym();
    let (mut events, mut timeout) = (0i64, NIL);
    if int_form {
        events = num_to_long(c, a.arg(0).v(c))?;
        if events <= 0 { return arg_err(c, "Events must be positive integer!"); }
        timeout = a.arg(1).v(c);
    } else {
        let mut given = false;
        for i in 0..a.len() {
            if a.arg(i).v(c).is_sym() { events |= match sym_str(a.arg(i).v(c).as_sym()).as_str() { "r" | "read" | "readable" => 1, "w" | "write" | "writable" => 4, "rw" | "read_write" | "readable_writable" => 5, o => return arg_err(c, format!("unsupported mode: {}", o)) }; continue; }
            if given { return arg_err(c, "timeout given more than once"); }
            given = true;
            // rb_time_interval
            if !crate::numeric::is_numeric(a.arg(i).v(c)) { return type_err(c, format!("can't convert {} into time interval", crate::builtins::kernel::class_name_for_err(c, a.arg(i).v(c)))); }
            if crate::builtins::numeric_methods::to_f(c, a.arg(i).v(c))? < 0.0 { return arg_err(c, "time interval must not be negative"); }
            timeout = a.arg(i).v(c);
        }
        if events == 0 { events = 1; }
    }
    p.set(0, timeout);
    if events & 1 != 0 && buffered { return Ok(if int_form { Value::fix(1) } else { a.recv().v(c) }); }
    let dl = crate::builtins::io::wait_deadline(c, if timeout == NIL { None } else { Some(&timeout) })?;
    let ev = (if events & 1 != 0 { sys::POLLIN } else { 0 }) | (if events & 4 != 0 { sys::POLLOUT } else { 0 }) | (if events & 2 != 0 { 2 } else { 0 });
    let Some(rev) = crate::builtins::io::wait_one(c, a.recv().v(c), fd, ev, dl, p.get(0))? else { return Ok(NIL) };
    crate::builtins::io::get_io(c, a.recv().v(c))?;
    if !int_form { return Ok(a.recv().v(c)); }
    let mut r = 0;
    if rev & (sys::POLLIN | sys::POLLHUP) != 0 { r |= 1; }
    if rev & sys::POLLOUT != 0 { r |= 4; }
    Ok(Value::fix(r & events.max(1)))
    })
});
cfa!(io_each_codepoint, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_codepoint"), &a.vals(c), NIL); }
    loop {
        let ch = funcall(c, a.recv().v(c), intern(b"getc"), &[], std::ptr::null())?;
        if ch == NIL { break; }
        let cp = funcall(c, ch, intern(b"ord"), &[], std::ptr::null())?;
        yield1(c, blk, cp)?;
    }
    Ok(a.recv().v(c))
});
cfa!(gc_total_time, |_c, _a, _b| { Ok(Value::fix(crate::gc::total_time().as_nanos() as i64)) });
cfa!(gc_verify_internal_consistency, |_c, _a, _b| { Ok(NIL) });
cfa!(k_gem, |_c, _a, _b| { Ok(TRUE) });
cfa!(p_getsid, |_c, _a, _b| { Ok(Value::fix(sys::getsid(0) as i64)) });
cfa!(p_setpgrp, |_c, _a, _b| { sys::setpgid(0, 0); Ok(Value::fix(0)) });
cfa!(th_ignore_deadlock, |_c, _a, _b| { Ok(Value::bool(crate::builtins::thread::IGNORE_DEADLOCK.load(std::sync::atomic::Ordering::Relaxed))) });
cfa!(th_set_ignore_deadlock, |c, a, _b| { crate::builtins::thread::IGNORE_DEADLOCK.store(a.arg(0).v(c).truthy(), std::sync::atomic::Ordering::Relaxed); Ok(a.arg(0).v(c)) });
pub fn init(c: &mut Ctx) {
    let vmr = c.vm();
    let md = vmr.c_module.get();
    define_cfunc(c, md, "deprecate_constant", m_deprecate_constant, -1);
    define_cfunc(c, md, "remove_class_variable", m_remove_cvar, 1);
    define_cfunc(c, md, "undefined_instance_methods", m_undefined_instance_methods, 0);
    define_cfunc(c, vmr.c_load_error.get(), "path", le_path, 0);
    define_cfunc(c, vmr.c_syntax_error.get(), "path", le_path, 0);
    define_cfunc(c, vmr.c_no_method_error.get(), "private_call?", nme_private_call, 0);
    let se = vmr.c_signal_exception.get();
    define_private_cfunc(c, se, "initialize", sig_initialize, -1);
    define_cfunc(c, se, "signo", sig_signo, 0); crate::builtins::object::alias_builtin(c, se, "signm", "message");
    define_private_cfunc(c, vmr.c_interrupt.get(), "initialize", interrupt_init, -1);
    define_module_function(c, vmr.m_math.get(), "expm1", m_expm1, 1);
    for (n, f) in [("erf", m_erf as CFunc), ("erfc", m_erfc), ("cbrt", m_cbrt), ("gamma", m_gamma), ("lgamma", m_lgamma)] { define_module_function(c, vmr.m_math.get(), n, f, 1); }
    let gc = vmr.m_gc.get();
    define_singleton_cfunc(c, gc, "total_time", gc_total_time, 0);
    define_singleton_cfunc(c, gc, "verify_internal_consistency", gc_verify_internal_consistency, 0);
    let k = vmr.m_kernel.get();
    define_module_function(c, k, "global_variables", k_global_variables, 0);
    define_module_function(c, k, "test", k_test, -1);
    // rubygems: a private instance method only
    define_private_cfunc(c, k, "gem", k_gem, -1);
    define_cfunc(c, vmr.c_io.get(), "wait", io_wait, -1);
    define_cfunc(c, vmr.c_io.get(), "each_codepoint", io_each_codepoint, 0);
    let p = vmr.m_process.get();
    define_module_function(c, p, "getsid", p_getsid, -1);
    define_module_function(c, p, "setpgrp", p_setpgrp, 0);
    define_singleton_cfunc(c, vmr.c_thread.get(), "ignore_deadlock", th_ignore_deadlock, 0);
    define_singleton_cfunc(c, vmr.c_thread.get(), "ignore_deadlock=", th_set_ignore_deadlock, 1);
}
