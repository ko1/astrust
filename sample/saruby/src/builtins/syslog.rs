// syslog 0.3.0 (syslog_ext.so): the libc calls; the module itself is prelude/lib/syslog_ext.rb.
#![forbid(unsafe_code)]
use crate::builtins::numeric_methods::num_to_long;
use crate::args::Rooted;
use crate::{cfa, cfa_pairs};
use crate::builtins::sys;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::string::*;
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;

fn cstr(c: &mut Ctx, v: Value, check_nul: bool) -> Result<std::ffi::CString, Esc> {
    // v is read at once by expect_str (to_str may run Ruby code and allocate), the result used with no GC point after
    let s = expect_str(c, v)?;
    let b = c.str_bytes(s);
    let b = match b.iter().position(|&x| x == 0) {
        Some(_) if check_nul => return arg_err(c, "string contains null byte"),
        Some(i) => b[..i].to_vec(),
        None => b.to_vec(),
    };
    Ok(std::ffi::CString::new(b).expect("no NUL"))
}
cfa!(s_openlog, |c, a, _b| {
    let id = cstr(c, a.arg(0).v(c), true)?;
    let o = num_to_long(c, a.arg(1).v(c))? as i32;
    let f = num_to_long(c, a.arg(2).v(c))? as i32;
    sys::openlog(id, o, f);
    Ok(Value::fix(sys::setlogmask(0) as i64))
});
cfa!(s_syslog, |c, a, _b| {
    let p = num_to_long(c, a.arg(0).v(c))? as i32;
    let m = cstr(c, a.arg(1).v(c), false)?;
    sys::syslog(p, &m);
    Ok(NIL)
});
cfa!(s_closelog, |_c, _a, _b| { sys::closelog(); Ok(NIL) });
cfa!(s_setlogmask, |c, a, _b| { let m = num_to_long(c, a.arg(0).v(c))? as i32; Ok(Value::fix(sys::setlogmask(m) as i64)) });
pub fn init(c: &mut Ctx) {
    cfa_pairs!(s_openlog, s_syslog, s_closelog, s_setlogmask);
    let ob = c.vm().c_object.get();
    let m = const_get_at(c, ob, intern(b"Syslog")).unwrap_or_else(|| define_module(c, "Syslog"));
    define_singleton_cfunc(c, m, "__openlog", s_openlog, 3);
    define_singleton_cfunc(c, m, "__syslog", s_syslog, 2);
    define_singleton_cfunc(c, m, "__closelog", s_closelog, 0);
    define_singleton_cfunc(c, m, "__setlogmask", s_setlogmask, 1);
}
