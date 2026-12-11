// Exception hierarchy and methods.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::obj_set_klass;
use crate::args::Rooted;
use crate::cfa;
use crate::array::*;
use crate::builtins::kernel::*;
use crate::string::*;
use crate::symbol::{intern, s, sym_str};
use crate::value::*;
use crate::vm::*;

pub fn init_classes(c: &mut Ctx) {
    let vmr = c.vm();
    let ob = vmr.c_object.get();
    let ex = define_class(c, "Exception", ob);
    class_set_alloc(c, ex, AllocKind::Exception);
    vmr.c_exception.set(ex);
    let d = |c: &mut Ctx, n: &str, sup: Value| define_class(c, n, sup);
    vmr.c_no_memory_error.set(d(c, "NoMemoryError", ex));
    vmr.c_script_error.set(d(c, "ScriptError", ex));
    vmr.c_load_error.set(d(c, "LoadError", vmr.c_script_error.get()));
    vmr.c_not_impl_error.set(d(c, "NotImplementedError", vmr.c_script_error.get()));
    vmr.c_syntax_error.set(d(c, "SyntaxError", vmr.c_script_error.get()));
    vmr.c_security_error.set(d(c, "SecurityError", ex));
    vmr.c_signal_exception.set(d(c, "SignalException", ex));
    vmr.c_interrupt.set(d(c, "Interrupt", vmr.c_signal_exception.get()));
    vmr.c_system_exit.set(d(c, "SystemExit", ex));
    vmr.c_system_stack_error.set(d(c, "SystemStackError", ex));
    let se = d(c, "StandardError", ex);
    vmr.c_standard_error.set(se);
    vmr.c_argument_error.set(d(c, "ArgumentError", se));
    vmr.c_uncaught_throw_error.set(d(c, "UncaughtThrowError", vmr.c_argument_error.get()));
    vmr.c_encoding_error.set(d(c, "EncodingError", se));
    vmr.c_fiber_error.set(d(c, "FiberError", se));
    vmr.c_io_error.set(d(c, "IOError", se));
    vmr.c_eof_error.set(d(c, "EOFError", vmr.c_io_error.get()));
    vmr.c_index_error.set(d(c, "IndexError", se));
    vmr.c_key_error.set(d(c, "KeyError", vmr.c_index_error.get()));
    vmr.c_stop_iteration.set(d(c, "StopIteration", vmr.c_index_error.get()));
    vmr.c_closed_queue_error.set(d(c, "ClosedQueueError", vmr.c_stop_iteration.get()));
    vmr.c_local_jump_error.set(d(c, "LocalJumpError", se));
    vmr.c_name_error.set(d(c, "NameError", se));
    vmr.c_no_method_error.set(d(c, "NoMethodError", vmr.c_name_error.get()));
    vmr.c_range_error.set(d(c, "RangeError", se));
    vmr.c_float_domain_error.set(d(c, "FloatDomainError", vmr.c_range_error.get()));
    vmr.c_regexp_error.set(d(c, "RegexpError", se));
    vmr.c_runtime_error.set(d(c, "RuntimeError", se));
    vmr.c_frozen_error.set(d(c, "FrozenError", vmr.c_runtime_error.get()));
    vmr.c_system_call_error.set(d(c, "SystemCallError", se));
    vmr.c_thread_error.set(d(c, "ThreadError", se));
    vmr.c_type_error.set(d(c, "TypeError", se));
    vmr.c_zero_div_error.set(d(c, "ZeroDivisionError", se));
    vmr.c_no_matching_pattern_error.set(d(c, "NoMatchingPatternError", se));
    vmr.c_no_matching_pattern_key_error.set(d(c, "NoMatchingPatternKeyError", vmr.c_no_matching_pattern_error.get()));
    let m = define_module(c, "Math");
    vmr.m_math.set(m);
    vmr.c_math_domain_error.set(define_class_under(c, m, "DomainError", vmr.c_argument_error.get()));
    let enc = define_class(c, "Encoding", ob);
    vmr.c_encoding.set(enc);
    vmr.c_compat_error.set(define_class_under(c, enc, "CompatibilityError", vmr.c_encoding_error.get()));
    vmr.c_invalid_byte_seq_error.set(define_class_under(c, enc, "InvalidByteSequenceError", vmr.c_encoding_error.get()));
    vmr.c_undef_conv_error.set(define_class_under(c, enc, "UndefinedConversionError", vmr.c_encoding_error.get()));
    {
        use crate::builtins::transcode as en;
        for k in [vmr.c_invalid_byte_seq_error.get(), vmr.c_undef_conv_error.get()] {
            define_cfunc(c, k, "source_encoding", en::exc_source_encoding, 0);
            define_cfunc(c, k, "destination_encoding", en::exc_destination_encoding, 0);
            define_cfunc(c, k, "source_encoding_name", en::exc_source_encoding_name, 0);
            define_cfunc(c, k, "destination_encoding_name", en::exc_destination_encoding_name, 0);
        }
        define_cfunc(c, vmr.c_invalid_byte_seq_error.get(), "error_bytes", en::exc_error_bytes, 0);
        define_cfunc(c, vmr.c_invalid_byte_seq_error.get(), "readagain_bytes", en::exc_readagain_bytes, 0);
        define_cfunc(c, vmr.c_invalid_byte_seq_error.get(), "incomplete_input?", en::exc_incomplete_input, 0);
        define_cfunc(c, vmr.c_undef_conv_error.get(), "error_char", en::exc_error_char, 0);
    }
    vmr.c_converter_not_found_error.set(define_class_under(c, enc, "ConverterNotFoundError", vmr.c_encoding_error.get()));
    vmr.m_errno.set(define_module(c, "Errno"));
    // Errno::* classes are built on first use (autoload of an internal feature) to keep boot short
    let names: Vec<&str> = ERRNOS[..BOOT_ERRNOS].iter().map(|e| e.0).chain(ERRNO_ALIASES[..2].iter().map(|a| a.0)).collect();
    crate::builtins::lazy_consts(c, vmr.m_errno.get(), &names, "saruby/errno");
}
/// Entries of ERRNOS (and the first two ERRNO_ALIASES) named at boot; interning the rest costs startup.
const BOOT_ERRNOS: usize = 66;
/// The less common Errno names, made reachable on require "socket" (saruby/errno defines them all).
pub fn register_rare_errnos(c: &mut Ctx) {
    let m = c.vm().m_errno.get();
    let names: Vec<&str> = ERRNOS[BOOT_ERRNOS..].iter().map(|e| e.0).chain(ERRNO_ALIASES[2..].iter().map(|a| a.0))
        .filter(|n| const_get_at(c, m, intern(n.as_bytes())).is_none()).collect();
    crate::builtins::lazy_consts(c, m, &names, "saruby/errno");
}
const ERRNO_ALIASES: &[(&str, &str)] = &[("EOPNOTSUPP", "ENOTSUP"), ("EDEADLOCK", "EDEADLK"),
    // not on Linux: CRuby makes them Errno::NOERROR
    ("EAUTH", "NOERROR"), ("EBADARCH", "NOERROR"), ("EBADEXEC", "NOERROR"), ("EBADMACHO", "NOERROR"), ("EBADRPC", "NOERROR"), ("ECAPMODE", "NOERROR"), ("EDEVERR", "NOERROR"), ("EDOOFUS", "NOERROR"), ("EFTYPE", "NOERROR"), ("EIPSEC", "NOERROR"), ("ELAST", "NOERROR"), ("ENEEDAUTH", "NOERROR"), ("ENOATTR", "NOERROR"), ("ENOPOLICY", "NOERROR"), ("ENOTCAPABLE", "NOERROR"), ("EPROCLIM", "NOERROR"), ("EPROCUNAVAIL", "NOERROR"), ("EPROGMISMATCH", "NOERROR"), ("EPROGUNAVAIL", "NOERROR"), ("EPWROFF", "NOERROR"), ("EQFULL", "NOERROR"), ("ERPCMISMATCH", "NOERROR"), ("ESHLIBVERS", "NOERROR")];
// Errno::X: its number is the constant `Errno`; its message comes from ERRNOS by that number.
fn define_errno(c: &mut Ctx, name: &str, no: i64) -> Value {
    let vmr = c.vm();
    if let Some(k) = const_get_at(c, vmr.m_errno.get(), intern(name.as_bytes())) { return k; }
    let k = define_class_under(c, vmr.m_errno.get(), name, vmr.c_system_call_error.get());
    const_set(c, k, intern(b"Errno"), Value::fix(no));
    k
}
/// strerror text of errno `no`.
pub fn errno_message(no: i64) -> Option<&'static str> { ERRNOS.iter().find(|e| e.1 == no).map(|e| e.2) }
/// Message of SystemCallError for errno `no` (nil: none given).
pub fn errno_text(no: Value) -> String {
    if !no.is_fixnum() { return "unknown error".into(); }
    match errno_message(no.as_fix()) { Some(m) => m.into(), None => format!("Unknown error {}", no.as_fix()) }
}
/// Every Errno class (the "saruby/errno" feature).
pub fn define_all_errnos(c: &mut Ctx) {
    let m = c.vm().m_errno.get();
    for (name, no, _) in ERRNOS { define_errno(c, name, *no); }
    for (alias, name) in ERRNO_ALIASES {
        let k = const_get_at(c, m, intern(name.as_bytes())).unwrap();
        if const_get_at(c, m, intern(alias.as_bytes())).is_none() { const_set(c, m, intern(alias.as_bytes()), k); }
    }
}

pub const ERRNOS: &[(&str, i64, &str)] = &[
    ("NOERROR", 0, "Success"), ("ENXIO", 6, "No such device or address"), ("E2BIG", 7, "Argument list too long"), ("ENOEXEC", 8, "Exec format error"),
    ("EFAULT", 14, "Bad address"), ("ENOTBLK", 15, "Block device required"), ("EBUSY", 16, "Device or resource busy"), ("ENODEV", 19, "No such device"),
    ("ENFILE", 23, "Too many open files in system"), ("ENOTTY", 25, "Inappropriate ioctl for device"), ("ETXTBSY", 26, "Text file busy"),
    ("EFBIG", 27, "File too large"), ("EROFS", 30, "Read-only file system"), ("EMLINK", 31, "Too many links"), ("EDEADLK", 35, "Resource deadlock avoided"),
    ("ENOLCK", 37, "No locks available"), ("ENOSYS", 38, "Function not implemented"), ("EPROTO", 71, "Protocol error"),
    ("EOVERFLOW", 75, "Value too large for defined data type"), ("EILSEQ", 84, "Invalid or incomplete multibyte or wide character"),
    ("ENOTSOCK", 88, "Socket operation on non-socket"), ("EDESTADDRREQ", 89, "Destination address required"), ("EMSGSIZE", 90, "Message too long"),
    ("EPROTONOSUPPORT", 93, "Protocol not supported"), ("EAFNOSUPPORT", 97, "Address family not supported by protocol"),
    ("EADDRINUSE", 98, "Address already in use"), ("EADDRNOTAVAIL", 99, "Cannot assign requested address"), ("ENETUNREACH", 101, "Network is unreachable"),
    ("ECONNABORTED", 103, "Software caused connection abort"), ("ECONNRESET", 104, "Connection reset by peer"), ("ENOBUFS", 105, "No buffer space available"),
    ("EISCONN", 106, "Transport endpoint is already connected"), ("ENOTCONN", 107, "Transport endpoint is not connected"),
    ("ETIMEDOUT", 110, "Connection timed out"), ("EHOSTUNREACH", 113, "No route to host"), ("EALREADY", 114, "Operation already in progress"),
    ("EINPROGRESS", 115, "Operation now in progress"), ("ESTALE", 116, "Stale file handle"), ("EDQUOT", 122, "Disk quota exceeded"),
    ("ECANCELED", 125, "Operation canceled"),
    ("EPERM", 1, "Operation not permitted"), ("ENOENT", 2, "No such file or directory"), ("ESRCH", 3, "No such process"),
    ("EINTR", 4, "Interrupted system call"), ("EIO", 5, "Input/output error"), ("EBADF", 9, "Bad file descriptor"),
    ("ECHILD", 10, "No child processes"), ("EAGAIN", 11, "Resource temporarily unavailable"), ("ENOMEM", 12, "Cannot allocate memory"),
    ("EACCES", 13, "Permission denied"), ("EEXIST", 17, "File exists"), ("ENOTDIR", 20, "Not a directory"),
    ("EISDIR", 21, "Is a directory"), ("EINVAL", 22, "Invalid argument"), ("EMFILE", 24, "Too many open files"),
    ("ENOSPC", 28, "No space left on device"), ("ESPIPE", 29, "Illegal seek"), ("EPIPE", 32, "Broken pipe"),
    ("EDOM", 33, "Numerical argument out of domain"), ("ERANGE", 34, "Numerical result out of range"),
    ("ENOTEMPTY", 39, "Directory not empty"), ("ECONNREFUSED", 111, "Connection refused"), ("ENOTSUP", 95, "Operation not supported"),
    ("ELOOP", 40, "Too many levels of symbolic links"), ("ENAMETOOLONG", 36, "File name too long"), ("EXDEV", 18, "Invalid cross-device link"),
    // the rest of Linux's, as CRuby defines them
    ("EADV", 68, "Advertise error"), ("EBADE", 52, "Invalid exchange"), ("EBADFD", 77, "File descriptor in bad state"), ("EBADMSG", 74, "Bad message"),
    ("EBADR", 53, "Invalid request descriptor"), ("EBADRQC", 56, "Invalid request code"), ("EBADSLT", 57, "Invalid slot"), ("EBFONT", 59, "Bad font file format"),
    ("ECHRNG", 44, "Channel number out of range"), ("ECOMM", 70, "Communication error on send"), ("EDOTDOT", 73, "RFS specific error"), ("EHOSTDOWN", 112, "Host is down"),
    ("EHWPOISON", 133, "Memory page has hardware error"), ("EIDRM", 43, "Identifier removed"), ("EISNAM", 120, "Is a named type file"), ("EKEYEXPIRED", 127, "Key has expired"),
    ("EKEYREJECTED", 129, "Key was rejected by service"), ("EKEYREVOKED", 128, "Key has been revoked"), ("EL2HLT", 51, "Level 2 halted"), ("EL2NSYNC", 45, "Level 2 not synchronized"),
    ("EL3HLT", 46, "Level 3 halted"), ("EL3RST", 47, "Level 3 reset"), ("ELIBACC", 79, "Can not access a needed shared library"), ("ELIBBAD", 80, "Accessing a corrupted shared library"),
    ("ELIBEXEC", 83, "Cannot exec a shared library directly"), ("ELIBMAX", 82, "Attempting to link in too many shared libraries"), ("ELIBSCN", 81, ".lib section in a.out corrupted"), ("ELNRNG", 48, "Link number out of range"),
    ("EMEDIUMTYPE", 124, "Wrong medium type"), ("EMULTIHOP", 72, "Multihop attempted"), ("ENAVAIL", 119, "No XENIX semaphores available"), ("ENETDOWN", 100, "Network is down"),
    ("ENETRESET", 102, "Network dropped connection on reset"), ("ENOANO", 55, "No anode"), ("ENOCSI", 50, "No CSI structure available"), ("ENODATA", 61, "No data available"),
    ("ENOKEY", 126, "Required key not available"), ("ENOLINK", 67, "Link has been severed"), ("ENOMEDIUM", 123, "No medium found"), ("ENOMSG", 42, "No message of desired type"),
    ("ENONET", 64, "Machine is not on the network"), ("ENOPKG", 65, "Package not installed"), ("ENOPROTOOPT", 92, "Protocol not available"), ("ENOSR", 63, "Out of streams resources"),
    ("ENOSTR", 60, "Device not a stream"), ("ENOTNAM", 118, "Not a XENIX named type file"), ("ENOTRECOVERABLE", 131, "State not recoverable"), ("ENOTUNIQ", 76, "Name not unique on network"),
    ("EOWNERDEAD", 130, "Owner died"), ("EPFNOSUPPORT", 96, "Protocol family not supported"), ("EPROTOTYPE", 91, "Protocol wrong type for socket"), ("EREMCHG", 78, "Remote address changed"),
    ("EREMOTE", 66, "Object is remote"), ("EREMOTEIO", 121, "Remote I/O error"), ("ERESTART", 85, "Interrupted system call should be restarted"), ("ERFKILL", 132, "Operation not possible due to RF-kill"),
    ("ESHUTDOWN", 108, "Cannot send after transport endpoint shutdown"), ("ESOCKTNOSUPPORT", 94, "Socket type not supported"), ("ESRMNT", 69, "Srmount error"), ("ESTRPIPE", 86, "Streams pipe error"),
    ("ETIME", 62, "Timer expired"), ("ETOOMANYREFS", 109, "Too many references: cannot splice"), ("EUCLEAN", 117, "Structure needs cleaning"), ("EUNATCH", 49, "Protocol driver not attached"),
    ("EUSERS", 87, "Too many users"), ("EXFULL", 54, "Exchange full"),
];

/// Errno class of `no`, made on first use (through vm.rs: no payload is touched here).
pub fn errno_class(c: &mut Ctx, no: i64) -> Value {
    let vmr = c.vm();
    // ENOTSUP and friends share numbers: the first table entry names the class
    for (name, n, _) in ERRNOS { if *n == no { return define_errno(c, name, *n); } }
    vmr.c_system_call_error.get()
}

pub fn raise_errno(c: &mut Ctx, no: i64, detail: &str) -> Esc {
    let base = errno_text(Value::fix(no));
    let msg = if detail.is_empty() { base } else { format!("{} @ {}", base, detail) };
    errno_exc(c, no, &msg)
}

// the message made first: make_exception_with parks it while the exception is allocated
fn errno_exc(c: &mut Ctx, no: i64, msg: &str) -> Esc {
    let m = c.str_new_enc(msg.as_bytes(), crate::builtins::io::errno_msg_enc(msg.as_bytes(), ENC_UTF8));
    // the class lookup can define it (allocate): the message is parked meanwhile
    let e = c.park_low(1, |c, p| { p.set(0, m); let k = errno_class(c, no); crate::vm::make_exception_with(c, k, p.get(0)) });
    ivar_set_raw(c, e, s::errno, Value::fix(no));
    raise_exc(c, e)
}

/// Errno with CRuby's rb_sys_fail text: "<strerror> - <detail>".
pub fn raise_errno_plain(c: &mut Ctx, no: i64, detail: &str) -> Esc {
    let base = errno_text(Value::fix(no));
    let msg = format!("{} - {}", base, detail);
    errno_exc(c, no, &msg)
}

pub fn io_err_to_errno(e: &std::io::Error) -> i64 { e.raw_os_error().map(|x| x as i64).unwrap_or(5) }

cfa!(exc_initialize, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    ivar_set_raw(c, a.recv().v(c), s::mesg, if a.is_empty() { NIL } else { a.arg(0).v(c) });
    Ok(NIL)
});
cfa!(exc_s_exception, |c, a, b| crate::builtins::object::c_new::slots(c, a.recv_slot(), a.slots(), b));
cfa!(exc_exception, |c, a, _b| { a.check_argc(c, 0, 1)?;
    if a.is_empty() || a.arg(0).v(c) == a.recv().v(c) { return Ok(a.recv().v(c)); }
    exc_copy_with(c, a.recv().v(c), a.arg(0).v(c))
});
/// The message and the copy parked: the copy allocates.  (Its caller reads both just before the call.)
#[inline(never)]
fn exc_copy_with(c: &mut Ctx, slf: Value, m: Value) -> RV {
    c.park(2, |c, p| {
        p.set(0, m);
        let e = crate::builtins::object::obj_dup(c, slf, true, None)?;
        p.set(1, e);
        ivar_set_raw(c, p.get(1), s::mesg, p.get(0));
        ivar_set_raw(c, p.get(1), s::bt, NIL);
        Ok(p.get(1))
    })
}
pub fn exc_message_str(c: &mut Ctx, e: Value) -> Result<String, Esc> {
    let m = funcall(c, e, s::message, &[], std::ptr::null())?;
    if is_string(m) { Ok(String::from_utf8_lossy(c.str_bytes(m)).into_owned()) } else { to_rstring(c, m) }
}
cfa!(exc_to_s, |c, a, _b| {
    let m = ivar_get(c, a.recv().v(c), s::mesg);
    if m == NIL { let n = class_path(c, real_class_of(c, a.recv().v(c))); return Ok(c.str_new_enc(n.as_bytes(), if n.is_ascii() { ENC_ASCII } else { ENC_UTF8 })); }
    if is_string(m) { return Ok(m); }
    to_s_value(c, m)
});
cfa!(exc_message, |c, a, _b| { funcall(c, a.recv().v(c), s::to_s, &[], std::ptr::null()) });
/// rb_check_string_type
fn check_str(c: &mut Ctx, v: Value) -> RV {
    if is_string(v) { return Ok(v); }
    if !v.is_heap() { return Ok(NIL); }
    // v parked: respond_to? may run Ruby code
    c.park(1, |c, p| {
        p.set(0, v);
        if respond_to(c, p.get(0), s::to_str, true) { let r = funcall(c, p.get(0), s::to_str, &[], std::ptr::null())?; if is_string(r) { return Ok(r); } }
        Ok(NIL)
    })
}
/// check_highlight_keyword: nil when not given.
fn highlight_kw(c: &mut Ctx, opt: Option<Value>) -> RV {
    let Some(h) = opt else { return Ok(NIL) };
    let v = crate::hash::hash_get_opt(c, h, sym_value("highlight"))?.unwrap_or(NIL);
    if v != TRUE && v != FALSE && v != NIL { let ins = inspect_str(c, v)?; return arg_err(c, format!("expected true or false as highlight: {}", ins)); }
    Ok(v)
}
fn stderr_tty() -> bool { crate::builtins::sys::isatty(2) == 1 }
const BOLD: &[u8] = b"\x1b[1m";
const UNDERLINE: &[u8] = b"\x1b[1;4m";
const RESET: &[u8] = b"\x1b[m";
fn underlined(o: &mut Vec<u8>, t: &[u8], highlight: bool) { if highlight { o.extend_from_slice(UNDERLINE); } o.extend_from_slice(t); if highlight { o.extend_from_slice(RESET); } }
/// rb_decorate_message (eval_error.c)
fn decorate_message(c: &mut Ctx, e: Value, emesg: Value, highlight: bool) -> Vec<u8> {
    let msg: Vec<u8> = if is_string(emesg) && crate::builtins::encoding::ascii_compat(c.str_enc(emesg)) { c.str_bytes(emesg).to_vec() } else { vec![] };
    let klass = real_class_of(c, e);
    let mut o = vec![];
    if klass == c.vm().c_runtime_error.get() && msg.is_empty() { underlined(&mut o, b"unhandled exception", highlight); return o; }
    let epath = class_path(c, klass);
    if msg.is_empty() { underlined(&mut o, epath.as_bytes(), highlight); return o; }
    if highlight { o.extend_from_slice(BOLD); }
    let nl = msg.iter().position(|&b| b == b'\n');
    o.extend_from_slice(&msg[..nl.unwrap_or(msg.len())]);
    if !epath.starts_with('#') {
        o.extend_from_slice(b" (");
        if highlight { o.extend_from_slice(UNDERLINE); }
        o.extend_from_slice(epath.as_bytes());
        if highlight { o.extend_from_slice(RESET); o.extend_from_slice(BOLD); }
        o.push(b')');
        if highlight { o.extend_from_slice(RESET); }
    }
    let Some(nl) = nl else { return o };
    let tail = &msg[nl + 1..];
    if tail.is_empty() { return o; }
    o.push(b'\n');
    if !highlight { o.extend_from_slice(tail); return o; }
    // each line bold, the newlines outside
    let mut t = tail;
    while !t.is_empty() {
        let n = t.iter().position(|&b| b == b'\n').unwrap_or(t.len());
        if n > 0 { o.extend_from_slice(BOLD); o.extend_from_slice(&t[..n]); o.extend_from_slice(RESET); }
        let m = t[n..].iter().take_while(|&&b| b == b'\n').count();
        o.extend_from_slice(&t[n..n + m]);
        t = &t[n + m..];
    }
    o
}
cfa!(exc_detailed_message, |c, a, _b| { let kw = a.kw(c); { let n = a.len() - kw.is_some() as usize; if n > 0 { return argc_err(c, n, 0, 0); } }
    let highlight = highlight_kw(c, kw.map(|k| k.v(c)))?.truthy();
    // `message` runs Ruby code: the receiver is read again from its slot afterwards
    let m = funcall(c, a.recv().v(c), s::message, &[], std::ptr::null())?;
    let m = check_str(c, m)?;
    let o = decorate_message(c, a.recv().v(c), m, highlight);
    Ok(c.str_new(&o))
});
cfa!(syntax_err_init, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    // the default message is allocated: the receiver is read from its slot at the store
    let m = match a.get(0) { Some(m) => m.v(c), None => c.str_new(b"compile error") };
    ivar_set_raw(c, a.recv().v(c), s::mesg, m);
    Ok(NIL)
});
/// syntax_suggest's SyntaxError#detailed_message(highlight: true, syntax_suggest: true, **kwargs), in a module
/// prepended to SyntaxError at boot as the default gem's core_ext; the search itself is loaded on the first use.
static SS_MOD: crate::heap::Global = crate::heap::Global::new();
cfa!(syntax_err_detailed_message, |c, a, b| {
    let kw = a.kw(c);
    if crate::builtins::syntax_suggest::disabled() { return super_from_ss(c, a.recv().v(c), &a.vals(c), b, kw.is_some()); }
    // `super` passes highlight:, syntax_suggest: and the rest as keywords
    // parked: 0 the keywords Hash, 1 highlight:, 2 the message (path and annotate may collect), 3 / 4 the saved $! and esc_tag_v
    c.park(5, |c, q| {
    let h = c.hash_new();
    q.set(0, h);
    if let Some(k) = kw { crate::hash::hash_each(c, k.v(c), |c, x, v| crate::hash::hash_set(c, q.get(0), x, v))?; }
    let highlight = match crate::hash::hash_get_opt(c, q.get(0), sym_value("highlight"))? { Some(v) => v, None => { crate::hash::hash_set(c, q.get(0), sym_value("highlight"), TRUE)?; TRUE } };
    q.set(1, highlight);
    let ss = match crate::hash::hash_get_opt(c, q.get(0), sym_value("syntax_suggest"))? { Some(v) => v, None => { crate::hash::hash_set(c, q.get(0), sym_value("syntax_suggest"), TRUE)?; TRUE } }.truthy();
    q.set(3, c.errinfo); q.set(4, c.esc_tag_v);
    let saved = c.esc_tag;
    // its `rescue => e` returns `message`, still nil when `super` raised
    let msg = match super_from_ss(c, a.recv().v(c), &[q.get(0)], b, true) {
        Ok(m) => m,
        Err(e) if c.esc == EscKind::Raise && is_kind_of(c, c.esc_val, c.vm().c_standard_error.get()) => { let _ = e; c.esc = EscKind::None; c.esc_tag = saved; c.errinfo = q.get(3); c.esc_tag_v = q.get(4); return Ok(NIL); }
        Err(e) => return Err(e),
    };
    q.set(2, msg);
    if !ss { return Ok(msg); }
    let path = funcall(c, a.recv().v(c), intern(b"path"), &[], std::ptr::null())?;
    let msg = q.get(2);
    if path == NIL || !is_string(msg) { return Ok(msg); }
    crate::builtins::syntax_suggest::annotate(c, path, q.get(1).truthy(), msg)
    })
});
/// `super` from the prepended module's #detailed_message.  (Its callers read slf and a just before; it stages them at once.)
fn super_from_ss(c: &mut Ctx, slf: Value, a: &[Value], b: Blk, kw: bool) -> RV {
    let mid = s::detailed_message;
    let me = super_method(c, class_of(slf), SS_MOD.get(c), mid);
    if me.is_null() { return exc_detailed_message::call(c, slf, a, b); }
    let base = c.top();
    stack_check(c, a.len() + 4)?;
    base[0].set(slf); base[1].set(NIL);
    for (i, x) in a.iter().enumerate() { base[2 + i].set(*x); }
    c.set_sp(base, 2 + a.len());
    let r = invoke(c, me, slf, base, a.len() as u32, b, CF_FCALL | if kw { CF_KW } else { 0 });
    c.set_sp(base, 0);
    r
}
fn hash_has(c: &mut Ctx, h: Option<Value>, k: &str) -> Result<bool, Esc> {
    match h { Some(h) => Ok(crate::hash::hash_get_opt(c, h, sym_value(k))?.is_some()), None => Ok(false) }
}
cfa!(exc_inspect, |c, a, _b| {
    let cls = class_path(c, real_class_of(c, a.recv().v(c)));
    // rb_obj_as_string(exc): #to_s, not #message
    let sv = to_s_value(c, a.recv().v(c))?;
    if c.str_bytes(sv).is_empty() { return Ok(c.str_new_enc(cls.as_bytes(), if cls.is_ascii() { crate::object::ENC_ASCII } else { ENC_UTF8 })); }
    // the #to_s result and the result parked while the parts are made
    c.park(2, |c, p| {
        p.set(0, sv);
        // rb_str_buf_new2("#<") + appends: the encodings follow the parts
        p.set(1, c.str_new_enc(b"#<", ENC_BINARY));
        let cs = c.str_new_enc(cls.as_bytes(), if cls.is_ascii() { crate::object::ENC_ASCII } else { ENC_UTF8 });
        crate::string::str_append_str(c, p.get(1), cs)?;
        let (sv, acc) = (p.get(0), p.get(1));
        let part = if c.str_bytes(sv).contains(&b'\n') {
            c.rstring_mut(acc).b.push(b':');
            let r = crate::string::inspect_resenc();
            let r = if crate::builtins::encoding::ascii_compat(r) { r } else { crate::object::ENC_ASCII };
            let v = crate::string::inspect_vec(c.str_bytes(sv), c.str_enc(sv));
            c.str_new_enc(&v, r)
        } else { c.rstring_mut(acc).b.extend_from_slice(b": "); sv };
        crate::string::str_append_str(c, p.get(1), part)?;
        c.rstring_mut(p.get(1)).b.push(b'>');
        Ok(p.get(1))
    })
});
cfa!(exc_backtrace, |c, a, _b| { Ok(exc_bt(c, a.recv().v(c))) });
cfa!(exc_set_backtrace, |c, a, _b| {
    // a captured backtrace still tells NameError#local_variables where it was raised
    let old = ivar_get(c, a.recv().v(c), s::bt);
    if c.data::<RawBt>(old).is_some() { keep_raw_bt(c, a.recv().v(c), old); }
    let bt = match a.arg(0).v(c) {
        v if is_string(v) => c.ary_new_from(&[v]),
        v if v == NIL || is_array(v) => v,
        _ => return type_err(c, "backtrace must be an Array of String or an Array of Thread::Backtrace::Location"),
    };
    let loc = c.vm().c_location.get();
    if is_array(bt) && !c.ary(bt).iter().all(|&x| is_string(x)) && !c.ary(bt).iter().all(|&x| x.is_heap() && is_kind_of(c, x, loc)) {
        return type_err(c, "backtrace must be an Array of String or an Array of Thread::Backtrace::Location");
    }
    // the backtrace and the Strings' Array parked; the exception is read from its slot at each use
    c.park(2, |c, p| {
        p.set(0, bt);
        if is_array(bt) && c.ary_len(bt) > 0 && c.ary(bt).iter().all(|&x| x.is_heap() && is_kind_of(c, x, loc)) {
            p.set(1, c.ary_new());
            let mut i = 0;
            while let Some(&x) = c.ary(p.get(0)).get(i) { let s = funcall(c, x, s::to_s, &[], std::ptr::null())?; c.ary_push(p.get(1), s); i += 1; }
            ivar_set_raw(c, a.recv().v(c), s::bt, p.get(1));
            ivar_set_raw(c, a.recv().v(c), intern(b"__bt_locs"), p.get(0));
            return Ok(p.get(0));
        }
        ivar_set_raw(c, a.recv().v(c), s::bt, p.get(0));
        ivar_set_raw(c, a.recv().v(c), intern(b"__bt_locs"), NIL);
        ivar_set_raw(c, a.recv().v(c), intern(b"__bt_set"), TRUE);
        Ok(p.get(0))
    })
});
pub fn exc_locations(c: &mut Ctx, slf: Value) -> Value { exc_backtrace_locations::call(c, slf, &[], Blk::NONE).unwrap_or(NIL) }
cfa!(exc_backtrace_locations, |c, a, _b| {
    let locs = ivar_get(c, a.recv().v(c), intern(b"__bt_locs"));
    if locs != NIL { return Ok(locs); }
    // the result, the lines, their node ids and the exception parked while the lines and each Location are made
    c.park(4, |c, p| {
        p.set(3, a.recv().v(c));
        let bt = exc_bt(c, a.recv().v(c));
        if bt == NIL || ivar_get(c, p.get(3), intern(b"__bt_set")) == TRUE { return Ok(NIL); }
        p.set(1, bt);
        p.set(2, ivar_get(c, p.get(3), intern(b"__bt_nids")));
        p.set(0, c.ary_new());
        let mut i = 0;
        while let Some(&l) = c.ary(p.get(1)).get(i) {
            if is_string(l) {
                let s = String::from_utf8_lossy(c.str_bytes(l)).into_owned();
                let loc = location_from_str(c, &s);
                let nids = p.get(2);
                if is_array(nids) { let n = c.ary_get(nids, i); ivar_set_raw(c, loc, intern(b"__nid"), n); }
                c.ary_push(p.get(0), loc);
            }
            else { c.ary_push(p.get(0), l); }
            i += 1;
        }
        ivar_set_raw(c, p.get(3), intern(b"__bt_locs"), p.get(0));
        Ok(p.get(0))
    })
});

// ---- Thread::Backtrace::Location ----------------------------------------------------------

/// "path:line:in 'label'" -> Location
pub fn location_from_str(c: &mut Ctx, s: &str) -> Value {
    let (head, label) = match s.rfind(":in '") { Some(p) => (&s[..p], s[p + 5..].trim_end_matches('\'')), None => (s, "") };
    let (path, line) = match head.rsplit_once(':') { Some((p, l)) if l.parse::<i64>().is_ok() => (p, l.parse::<i64>().unwrap()), _ => (head, 0) };
    location_new(c, path, line, label, NIL)
}
/// A Location of its parts; nid its prism node id (nil: unknown, false: code from eval).
fn location_new(c: &mut Ctx, path: &str, line: i64, label: &str, nid: Value) -> Value {
    static SYMS: std::sync::OnceLock<[crate::value::Sym; 4]> = std::sync::OnceLock::new();
    let [sp, sl, sb, sn] = *SYMS.get_or_init(|| [intern(b"path"), intern(b"lineno"), intern(b"label"), intern(b"__nid")]);
    // the Location parked while its Strings are made (nid is a Fixnum or false)
    c.park_low(1, |c, q| {
        q.set(0, new_object(c, c.vm().c_location.get()));
        let p = c.str_new_enc(path.as_bytes(), crate::compile::file_enc(path));
        ivar_set_raw(c, q.get(0), sp, p);
        ivar_set_raw(c, q.get(0), sl, Value::fix(line));
        let l = c.str_new(label.as_bytes());
        ivar_set_raw(c, q.get(0), sb, l);
        if nid != NIL { ivar_set_raw(c, q.get(0), sn, nid); }
        q.get(0)
    })
}
// the result parked while each Location is made
pub fn locations_from_lines(c: &mut Ctx, lines: Vec<String>) -> Value {
    c.park_low(1, |c, p| {
        p.set(0, c.ary_new());
        for l in lines { let v = location_from_str(c, &l); c.ary_push(p.get(0), v); }
        p.get(0)
    })
}
/// Locations with their prism node ids (error_highlight).
pub fn locations_from_locs(c: &mut Ctx, locs: Vec<BtLine>) -> Value {
    c.park_low(1, |c, p| {
        p.set(0, c.ary_new_capa(locs.len()));
        for l in locs { let v = location_new(c, l.file, l.line as i32 as i64, &l.label, nid_value(l.nid)); c.ary_push(p.get(0), v); }
        p.get(0)
    })
}
cfa!(loc_path, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"path"))) });
/// Real paths of the files loaded from disk, taken when they were read (an iseq's realpath).
static REALPATHS: std::sync::Mutex<Vec<(String, Option<String>)>> = std::sync::Mutex::new(vec![]);
pub fn note_realpath(file: &str) {
    let rp = std::fs::canonicalize(file).ok().map(|p| p.to_string_lossy().into_owned());
    let mut t = REALPATHS.lock().unwrap_or_else(|e| e.into_inner());
    match t.iter_mut().find(|e| e.0 == file) { Some(e) => e.1 = rp, None => t.push((file.to_string(), rp)) }
}
/// A loaded file's real path as of its load (else as of now).
pub fn realpath(file: &str) -> Option<String> {
    let known = REALPATHS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|e| e.0 == file).map(|e| e.1.clone());
    known.unwrap_or_else(|| std::fs::canonicalize(file).ok().map(|p| p.to_string_lossy().into_owned()))
}
cfa!(loc_abs_path, |c, a, _b| {
    let p = ivar_get(c, a.recv().v(c), intern(b"path"));
    let ps = String::from_utf8_lossy(c.str_bytes(p)).into_owned();
    if ps.starts_with('<') || ps.starts_with('(') || ps == "-e" || ivar_get(c, a.recv().v(c), intern(b"__nid")) == FALSE { return Ok(NIL); }
    let known = REALPATHS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|e| e.0 == ps).map(|e| e.1.clone());
    if let Some(rp) = known { return Ok(match rp { Some(r) => c.str_new(r.as_bytes()), None => p }); }
    match std::fs::canonicalize(&ps) { Ok(a) => Ok(c.str_new(a.to_string_lossy().as_bytes())), Err(_) => Ok(p) }
});
cfa!(loc_lineno, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"lineno"))) });
cfa!(loc_label, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"label"))) });
cfa!(loc_base_label, |c, a, _b| {
    let l = ivar_get(c, a.recv().v(c), intern(b"label"));
    let mut s = String::from_utf8_lossy(c.str_bytes(l)).into_owned();
    if let Some(p) = s.find(" in ") { if s.starts_with("block") || s.starts_with("rescue") || s.starts_with("ensure") { s = s[p + 4..].to_string(); } }
    if !s.starts_with('<') { if let Some(p) = s.rfind(['#', '.']) { s = s[p + 1..].to_string(); } }
    Ok(c.str_new(s.as_bytes()))
});
cfa!(loc_to_s, |c, a, _b| {
    let p = ivar_get(c, a.recv().v(c), intern(b"path")); let l = ivar_get(c, a.recv().v(c), intern(b"label"));
    let mut s = String::from_utf8_lossy(c.str_bytes(p)).into_owned();
    s.push_str(&format!(":{}:in '{}'", ivar_get(c, a.recv().v(c), intern(b"lineno")).as_fix(), String::from_utf8_lossy(c.str_bytes(l))));
    Ok(c.str_new(s.as_bytes()))
});
cfa!(loc_inspect, |c, a, b| {
    let s = loc_to_s::call(c, a.recv().v(c), &a.vals(c), b)?;
    funcall(c, s, intern(b"inspect"), &[], std::ptr::null())
});
cfa!(k_caller_locations, |c, args, _b| {
    let Some((start, len)) = caller_range_a(c, args, |c| backtrace_locs_n(c, 1, None).map_or(0, |v| v.len()))? else { return Ok(NIL) };
    let Some(locs) = backtrace_locs_n(c, 1 + start, len) else { return Ok(NIL) };
    Ok(locations_from_locs(c, locs))
});
// Thread.each_caller_location(start = 1, length = nil) { |loc| }
cfa!(th_each_caller_location, |c, args, b| {
    if let Some(h) = args.kw(c) {
        let k = c.hash_pairs(h.v(c)).first().map(|p| p.0).unwrap_or(NIL);
        let ks = inspect_str(c, k)?;
        return arg_err(c, format!("unknown keyword: {}", ks));
    }
    let Some((start, len)) = caller_range_a(c, args, |c| backtrace_locs_n(c, 1, None).map_or(0, |v| v.len()))? else { return Ok(NIL) };
    let Some(locs) = backtrace_locs_n(c, 1 + start, len) else { return Ok(NIL) };
    let a = locations_from_locs(c, locs);
    // the missing block is found at the first yield (nothing to yield: no error)
    if b.is_null() && c.ary_len(a) > 0 { return err(c, c.vm().c_local_jump_error.get(), "no block given"); }
    // the Array is parked: each yield may move it
    c.park(1, |c, p| {
        p.set(0, a);
        let mut i = 0;
        while let Some(&l) = c.ary(p.get(0)).get(i) { i += 1; yield1(c, b, l)?; }
        Ok(NIL)
    })
});
/// caller / caller_locations arguments: (start = 1, length = nil) or (range, resolved against `size()` frames
/// like rb_range_beg_len); None: the range starts past the frames.
pub fn caller_range_a(c: &mut Ctx, args: crate::args::Args<'_>, size: impl FnOnce(&mut Ctx) -> usize) -> Result<Option<(usize, Option<usize>)>, Esc> {
    args.check_argc(c, 0, 2)?;
    if args.is_empty() { return Ok(Some((1, None))); }
    let long =crate::builtins::numeric_methods::num_to_long;
    if args.len() == 1 && is_kind_of(c, args.arg(0).v(c), c.vm().c_range.get()) {
        let n = size(c) as i64;
        return Ok(crate::range::range_beg_len(c, args.arg(0).v(c), n, 0)?.map(|(b, l)| (b as usize, Some(l as usize))));
    }
    let lev = long(c, args.arg(0).v(c))?;
    if lev < 0 { return arg_err(c, format!("negative level ({})", lev)); }
    // the length is read after #to_int of the level ran
    let len = match args.get(1) {
        Some(l) if l.v(c) != NIL => { let n = long(c, l.v(c))?; if n < 0 { return arg_err(c, format!("negative size ({})", n)); } Some(n as usize) }
        _ => None,
    };
    Ok(Some((lev as usize, len)))
}
/// caller_range for a caller that holds only Values (fiber.rs, thread.rs): the arguments are staged first.
pub fn caller_range(c: &mut Ctx, args: &[Value], size: impl FnOnce(&mut Ctx) -> usize) -> Result<Option<(usize, Option<usize>)>, Esc> {
    c.park(1 + args.len(), |c, p| {
        for (i, &x) in args.iter().enumerate() { p.set(1 + i, x); }
        let s = p.slots(1 + args.len());
        caller_range_a(c, crate::args::Args::of_slots(&s[0], &s[1..]), size)
    })
}

// no allocator: dup / clone / Marshal.dump refuse as CRuby's T_DATA does
cfa!(loc_dup, |c, a, _b| { let k = real_class_of(c, a.recv().v(c)); let n = class_path(c, k); type_err(c, format!("allocator undefined for {}", n)) });
cfa!(loc_marshal_dump, |c, a, _b| { let k = real_class_of(c, a.recv().v(c)); let n = class_path(c, k); type_err(c, format!("no _dump_data is defined for class {}", n)) });
cfa!(bt_limit, |c, a, _b| { Ok(Value::fix(BT_LIMIT.load(std::sync::atomic::Ordering::Relaxed))) });
cfa!(lje_reason, |c, a, _b| { let r = ivar_get(c, a.recv().v(c), intern(b"__reason")); Ok(if r == NIL { sym_value("noreason") } else { r }) });
cfa!(lje_exit_value, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"__exit_value"))) });

/// Thread::Backtrace::Location; returns the class.
pub fn init_location(c: &mut Ctx) -> Value {
    let vmr = c.vm();
    let bt = define_class_under(c, vmr.c_thread.get(), "Backtrace", vmr.c_object.get());
    let k = define_class_under(c, bt, "Location", vmr.c_object.get());
    // CRuby: rb_undef_alloc_func + undef new (a bare Location has no path)
    class_set_alloc(c, k, AllocKind::None);
    let sk = singleton_class(c, k);
    crate::builtins::object::undef_method(c, sk, intern(b"new")).expect("Location.new");
    // no allocator: dup / clone / Marshal.dump refuse as CRuby's T_DATA does
    define_cfunc(c, k, "dup", loc_dup, 0);
    define_cfunc(c, k, "clone", loc_dup, -1);
    define_private_cfunc(c, k, "marshal_dump", loc_marshal_dump, 0);
    define_cfunc(c, k, "path", loc_path, 0);
    define_cfunc(c, k, "absolute_path", loc_abs_path, 0);
    define_cfunc(c, k, "lineno", loc_lineno, 0);
    define_cfunc(c, k, "label", loc_label, 0);
    define_cfunc(c, k, "base_label", loc_base_label, 0);
    define_cfunc(c, k, "to_s", loc_to_s, 0);
    define_cfunc(c, k, "inspect", loc_inspect, 0);
    define_module_function(c, vmr.m_kernel.get(), "caller_locations", k_caller_locations, -1);
    define_singleton_cfunc(c, vmr.c_thread.get(), "each_caller_location", th_each_caller_location, -1);
    define_singleton_cfunc(c, bt, "limit", bt_limit, 0);
    k
}
cfa!(exc_cause, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), s::cause)) });
cfa!(exc_eq, |c, a, _b| {
    let o = a.arg(0);
    if a.recv().v(c) == o.v(c) { return Ok(TRUE); }
    // each step runs Ruby code: 0 self, 1 other, 2 / 3 the pair being compared
    c.park(4, |c, p| {
        p.set(0, a.recv().v(c)); p.set(1, o.v(c));
        if real_class_of(c, p.get(0)) != real_class_of(c, p.get(1)) {
            // another class: its #exception result is compared instead; a StandardError there is false
            match crate::string::check_funcall(c, p.get(1), intern(b"exception")) {
                Ok(Some(x)) => p.set(1, x),
                Ok(None) => return Ok(FALSE),
                Err(e) => { if c.esc == EscKind::Raise && crate::rt::srb_is_standard_error(c, c.esc_val) { c.esc = EscKind::None; c.esc_val = NIL; return Ok(FALSE); } return Err(e); }
            }
            if real_class_of(c, p.get(0)) != real_class_of(c, p.get(1)) { return Ok(FALSE); }
        }
        p.set(2, funcall(c, p.get(0), s::message, &[], std::ptr::null())?);
        p.set(3, funcall(c, p.get(1), s::message, &[], std::ptr::null())?);
        let e = funcall(c, p.get(2), s::eq, &[p.get(3)], std::ptr::null())?;
        if !e.truthy() { return Ok(FALSE); }
        p.set(2, exc_bt(c, p.get(0))); p.set(3, exc_bt(c, p.get(1)));
        let e2 = funcall(c, p.get(2), s::eq, &[p.get(3)], std::ptr::null())?;
        Ok(Value::bool(e2.truthy()))
    })
});

/// error_pos (eval_error.c): the caller's position and the running method.
fn error_pos(c: &Ctx) -> String {
    let callee = c.cur_frame().and_then(|f| c.me_ref(f.me)).map(|m| m.name);
    let mut f = c.cur_frame();
    while let Some(x) = f { if x.kind != FK_CFUNC && !x.iseq().is_null() { break; } f = c.prev_frame(x); }
    let Some(x) = f else { return format!("{}: ", c.vm().main_file.borrow()) };
    match (x.line(), callee) {
        (0, _) => format!("{}: ", frame_file(x)),
        (l, Some(n)) => format!("{}:{}:in '{}': ", frame_file(x), l, sym_str(n)),
        (l, None) => format!("{}:{}: ", frame_file(x), l),
    }
}
/// print_errinfo
fn print_errinfo(c: &mut Ctx, o: &mut Vec<u8>, e: Value, bt: &[Vec<u8>], emesg: Value, highlight: bool) {
    match bt.first() { Some(l) => { o.extend_from_slice(l); o.extend_from_slice(b": "); } None => o.extend_from_slice(error_pos(c).as_bytes()) }
    let msg_empty = !is_string(emesg) || c.str_bytes(emesg).is_empty();
    let klass = real_class_of(c, e);
    // (4.0.2 has no "unhandled exception" here, only in decorate_message)
    if msg_empty { let p = class_path(c, klass); underlined(o, p.as_bytes(), highlight); }
    else { o.extend_from_slice(c.str_bytes(emesg)); }
    o.push(b'\n');
}
/// print_backtrace
/// --backtrace-limit (-1: none)
pub static BT_LIMIT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);
fn print_backtrace(c: &Ctx, o: &mut Vec<u8>, e: Value, bt: &[Vec<u8>], reverse: bool) {
    let len = bt.len();
    let width = if len <= 1 { 0 } else { (len - 1).to_string().len() };
    let (mut skip_start, mut skip_len) = (usize::MAX, 0);
    if is_kind_of(c, e, c.vm().c_system_stack_error.get()) && len > 9 + 4 + 5 { skip_start = 9; skip_len = len - (9 + 4 + 5) + 5; }
    let lim = BT_LIMIT.load(std::sync::atomic::Ordering::Relaxed);
    if lim >= 0 && len as i64 > lim + 2 { skip_start = lim as usize + 1; skip_len = len - skip_start; }
    let mut i = 1;
    while i < len {
        if i == skip_start {
            o.extend_from_slice(format!("\t ... {} levels...\n", skip_len).as_bytes());
            i += skip_len;
            if i >= len { break; }
        }
        let l = &bt[if reverse { len - i } else { i }];
        o.push(b'\t');
        if reverse { o.extend_from_slice(format!("{:>w$}: ", len - i, w = width).as_bytes()); }
        o.extend_from_slice(b"from "); o.extend_from_slice(l); o.push(b'\n');
        i += 1;
    }
}
/// rb_check_backtrace on what an overridden `backtrace` returned: nil, or an Array of Strings / of Locations.
#[cold] #[inline(never)]
pub fn check_backtrace_value(c: &mut Ctx, bt: Value) -> Result<(), Esc> {
    if bt == NIL { return Ok(()); }
    if is_array(bt) {
        let items = c.ary(bt).to_vec();
        if items.iter().all(|&l| is_string(l)) { return Ok(()); }
        let loc = c.vm().c_location.get();
        if items.iter().all(|&l| is_kind_of(c, l, loc)) { return Ok(()); }
    }
    type_err(c, "backtrace must be an Array of String or an Array of Thread::Backtrace::Location")
}
fn bt_lines(c: &mut Ctx, e: Value) -> Result<Vec<Vec<u8>>, Esc> {
    let bt = funcall(c, e, s::backtrace, &[], std::ptr::null())?;
    check_backtrace_value(c, bt)?;
    if !is_array(bt) { return Ok(vec![]); }
    Ok(c.ary(bt).iter().map_while(|&l| if is_string(l) { Some(c.str_bytes(l).to_vec()) } else { None }).collect())
}
/// rb_get_detailed_message
// e and opt parked: respond_to? may run respond_to_missing?
fn get_detailed_message(c: &mut Ctx, e: Value, opt: Value) -> RV {
    c.park(2, |c, q| {
        q.set(0, e); q.set(1, opt);
        if !respond_to(c, q.get(0), s::detailed_message, true) { return Ok(NIL); }
        let m = funcall_kw(c, q.get(0), s::detailed_message, &[q.get(1)], std::ptr::null(), true)?;
        check_str(c, m)
    })
}
/// show_cause
/// `shown`: slot 0 of a park holds the Array of the exceptions printed so far (compared by identity).
/// Parked: p0 the cause, p1 the options, p2 its message (each step runs Ruby code).
fn show_cause(c: &mut Ctx, o: &mut Vec<u8>, e: Value, opt: Value, highlight: bool, reverse: bool, shown: &crate::gc::Park<'_>) -> Result<(), Esc> {
    let cause = ivar_get(c, e, s::cause);
    if cause == NIL || !is_exception(c, cause) || c.ary(shown.get(0)).contains(&cause) { return Ok(()); }
    c.park(3, |c, p| {
        p.set(0, cause); p.set(1, opt);
        c.ary_push(shown.get(0), p.get(0));
        let bt = bt_lines(c, p.get(0))?;
        p.set(2, get_detailed_message(c, p.get(0), p.get(1))?);
        if reverse {
            show_cause(c, o, p.get(0), p.get(1), highlight, reverse, shown)?;
            print_backtrace(c, o, p.get(0), &bt, true);
            print_errinfo(c, o, p.get(0), &bt, p.get(2), highlight);
        } else {
            print_errinfo(c, o, p.get(0), &bt, p.get(2), highlight);
            print_backtrace(c, o, p.get(0), &bt, false);
            show_cause(c, o, p.get(0), p.get(1), highlight, reverse, shown)?;
        }
        Ok(())
    })
}
/// rb_error_write
// slots: the Array of shown exceptions, e, opt, the message (e and opt may be held only by the caller's locals)
fn error_write(c: &mut Ctx, e: Value, opt: Value, highlight: bool, reverse: bool, protect: bool) -> Result<Vec<u8>, Esc> {
    c.park(4, |c, shown| {
        shown.set(1, e); shown.set(2, opt);
        error_write_p(c, highlight, reverse, protect, shown)
    })
}
// the exception is slot 1 of `shown`, the options slot 2: read at each use (every step here may collect)
fn error_write_p(c: &mut Ctx, highlight: bool, reverse: bool, protect: bool, shown: crate::gc::Park<'_>) -> Result<Vec<u8>, Esc> {
    let bt = bt_lines(c, shown.get(1))?;
    let m = crate::vm::with_esc_saved(c, |c, sv| match get_detailed_message(c, shown.get(1), shown.get(2)) {
        // the uncaught report falls back to the class name (rb_ec_error_print's EC_PUSH_TAG)
        Err(_) if protect => { sv.restore(c); Ok(NIL) }
        r => r,
    })?;
    shown.set(3, m);
    let mut o = vec![];
    {
        let l = c.ary_new_from(&[shown.get(1)]);
        shown.set(0, l);
        let m = shown.get(3);
        if reverse {
            if highlight { o.extend_from_slice(BOLD); o.extend_from_slice(b"Traceback"); o.extend_from_slice(RESET); } else { o.extend_from_slice(b"Traceback"); }
            o.extend_from_slice(b" (most recent call last):\n");
            show_cause(c, &mut o, shown.get(1), shown.get(2), highlight, reverse, &shown)?;
            print_backtrace(c, &mut o, shown.get(1), &bt, true);
            print_errinfo(c, &mut o, shown.get(1), &bt, shown.get(3), highlight);
        } else {
            print_errinfo(c, &mut o, shown.get(1), &bt, m, highlight);
            print_backtrace(c, &mut o, shown.get(1), &bt, false);
            show_cause(c, &mut o, shown.get(1), shown.get(2), highlight, reverse, &shown)?;
        }
    }
    Ok(o)
}
/// The report of an uncaught exception (rb_ec_error_print): highlighted when stderr is a tty.
pub fn full_message(c: &mut Ctx, e: Value) -> Result<String, Esc> {
    let hl = stderr_tty();
    // e (the caller's local) parked while opt is made
    let o = c.park(2, |c, p| {
        p.set(0, e);
        p.set(1, c.hash_new());
        crate::hash::hash_set(c, p.get(1), sym_value("highlight"), Value::bool(hl))?;
        error_write(c, p.get(0), p.get(1), hl, false, true)
    })?;
    Ok(String::from_utf8_lossy(&o).into_owned())
}
cfa!(exc_full_message, |c, a, _b| {
    let kw = a.kw(c);
    { let n = a.len() - kw.is_some() as usize; if n > 0 { return argc_err(c, n, 0, 0); } }
    // highlight: is true / false / nil (immediates); the keywords and the receiver read from their slots
    let mut hl = highlight_kw(c, kw.map(|k| k.v(c)))?;
    if hl == NIL { hl = Value::bool(stderr_tty()); }
    let mut reverse = false;
    if let Some(h) = kw {
        let ord = crate::hash::hash_get_opt(c, h.v(c), sym_value("order"))?.unwrap_or(NIL);
        if ord != NIL {
            let id = if ord.is_sym() { Some(ord) } else if is_string(ord) { Some(Value::sym(intern(c.str_bytes(ord)))) } else { None };
            if id == Some(sym_value("bottom")) { reverse = true; }
            else if id != Some(sym_value("top")) { let ins = inspect_str(c, ord)?; return arg_err(c, format!("expected :top or :bottom as order: {}", ins)); }
        }
    }
    // opt parked while the keywords are copied into it (hash_set dups String keys)
    let o = c.park(1, |c, p| {
        p.set(0, c.hash_new());
        if let Some(h) = kw { crate::hash::hash_each(c, h.v(c), |c, k, v| crate::hash::hash_set(c, p.get(0), k, v))?; }
        crate::hash::hash_set(c, p.get(0), sym_value("highlight"), hl)?;
        error_write(c, a.recv().v(c), p.get(0), hl.truthy(), reverse, false)
    })?;
    Ok(c.str_new(&o))
});
cfa!(exc_s_to_tty, |_c, a, _b| { Ok(Value::bool(stderr_tty())) });

// NameError / NoMethodError / KeyError / FrozenError / StopIteration / SystemExit / etc.
cfa!(name_err_init, |c, a, _b| {
    let kw = a.kw(c);
    let pos = if kw.is_some() { a.first_n(a.len() - 1) } else { a };
    let slf = a.recv();
    // each value read from its slot at its store: ary_new / alloc and the keyword lookup collect
    ivar_set_raw(c, slf.v(c), s::mesg, pos.get(0).map_or(NIL, |x| x.v(c)));
    ivar_set_raw(c, slf.v(c), s::name, pos.get(1).map_or(NIL, |x| x.v(c)));
    let nme = c.vm().c_no_method_error.get();
    if real_class_of(c, slf.v(c)) == nme || is_kind_of(c, slf.v(c), nme) {
        let args = match pos.get(2) { Some(x) => x.v(c), None => c.ary_new() };
        ivar_set_raw(c, slf.v(c), intern(b"args"), args);
        if pos.get(3).is_some_and(|p| p.v(c).truthy()) { crate::heap::obj_set_flags(slf.v(c), crate::object::FL_PRIVATE_CALL); }
    }
    if let Some(h) = kw {
        if let Some(r) = crate::hash::hash_get_opt(c, h.v(c), sym_value("receiver"))? { ivar_set_raw(c, slf.v(c), s::receiver, r); ivar_set_raw(c, slf.v(c), intern(b"__has_recv"), TRUE); }
    }
    let is = ruby_level_iseq(c);
    if !is.is_null() { let at = c.alloc(c.vm().c_object.get(), Body::Data(Box::new(LvAt(is)))); ivar_set_raw(c, slf.v(c), intern(b"__lv_at"), at); }
    Ok(NIL)
});
cfa!(name_err_name, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), s::name)) });

/// The iseq of the Ruby-level frame a NameError was made in (CRuby keeps it at NameError.new).
struct LvAt(*const Iseq);
impl RData for LvAt {
    fn visit(&mut self, _m: &mut crate::gc::Visitor) {}
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
fn ruby_level_iseq(c: &Ctx) -> *const Iseq {
    let mut f = c.cur_frame();
    while let Some(x) = f { if x.kind != FK_CFUNC && !x.iseq().is_null() { return x.iseq(); } f = c.prev_frame(x); }
    std::ptr::null()
}
// NameError#local_variables: the locals where it was made (`__lv_at`: NameError.new's LvAt, or the captured backtrace
// of a raise by the VM once it is formatted); one raised by the VM and not formatted: its backtrace's top Ruby frame.
cfa!(name_err_local_variables, |c, a, _b| {
    let at = ivar_get(c, a.recv().v(c), intern(b"__lv_at"));
    let is = match c.data::<LvAt>(at) {
        Some(l) => l.0,
        None => { let r = raw_bt_ruby_iseq(c, at); if r.is_null() { raw_bt_ruby_iseq(c, ivar_get(c, a.recv().v(c), s::bt)) } else { r } }
    };
    let names = crate::builtins::binding::iseq_var_names(c, is);
    let a = c.ary_new_capa(names.len());
    for n in names { c.ary_push(a, Value::sym(n)); }
    Ok(a)
});
/// A NameError's captured backtrace about to be replaced: kept for local_variables unless NameError.new kept the place.
pub fn keep_raw_bt(c: &mut Ctx, e: Value, raw: Value) {
    let k = intern(b"__lv_at");
    if ivar_get(c, e, k) == NIL && is_kind_of(c, e, c.vm().c_name_error.get()) { ivar_set_raw(c, e, k, raw); }
}
cfa!(name_err_receiver, |c, a, _b| {
    if !ivar_defined(c, a.recv().v(c), s::receiver) { return arg_err(c, "no receiver is available"); }
    Ok(ivar_get(c, a.recv().v(c), s::receiver))
});
cfa!(nm_err_args, |c, a, _b| { let v = ivar_get(c, a.recv().v(c), intern(b"args")); Ok(if v == NIL { c.ary_new() } else { v }) });
cfa!(key_err_init, |c, a, _b| {
    let (pos, kw) = a.kw_split(c);
    ivar_set_raw(c, a.recv().v(c), s::mesg, pos.get(0).map_or(NIL, |x| x.v(c)));
    if let Some(h) = kw {
        if let Some(r) = crate::hash::hash_get_opt(c, h.v(c), sym_value("receiver"))? { ivar_set_raw(c, a.recv().v(c), s::receiver, r); }
        if let Some(k) = crate::hash::hash_get_opt(c, h.v(c), sym_value("key"))? { ivar_set_raw(c, a.recv().v(c), s::key, k); }
    }
    Ok(NIL)
});
// NoMatchingPatternKeyError.new(msg = nil, matchee: , key: )
cfa!(nmpk_err_init, |c, a, _b| {
    let (pos, kw) = a.kw_split(c);
    pos.check_argc(c, 0, 1)?;
    ivar_set_raw(c, a.recv().v(c), s::mesg, pos.get(0).map_or(NIL, |x| x.v(c)));
    if let Some(h) = kw {
        if let Some(r) = crate::hash::hash_get_opt(c, h.v(c), sym_value("matchee"))? { ivar_set_raw(c, a.recv().v(c), s::receiver, r); }
        if let Some(k) = crate::hash::hash_get_opt(c, h.v(c), sym_value("key"))? { ivar_set_raw(c, a.recv().v(c), s::key, k); }
    }
    Ok(NIL)
});
cfa!(nmpk_err_matchee, |c, a, _b| {
    if !ivar_defined(c, a.recv().v(c), s::receiver) { return arg_err(c, "no matchee is available"); }
    Ok(ivar_get(c, a.recv().v(c), s::receiver))
});
cfa!(key_err_key, |c, a, _b| {
    if !ivar_defined(c, a.recv().v(c), s::key) { return arg_err(c, "no key is available"); }
    Ok(ivar_get(c, a.recv().v(c), s::key))
});
cfa!(frozen_err_init, |c, a, _b| {
    let (pos, kw) = a.kw_split(c);
    ivar_set_raw(c, a.recv().v(c), s::mesg, pos.get(0).map_or(NIL, |x| x.v(c)));
    if let Some(h) = kw { if let Some(r) = crate::hash::hash_get_opt(c, h.v(c), sym_value("receiver"))? { ivar_set_raw(c, a.recv().v(c), s::receiver, r); } }
    Ok(NIL)
});
cfa!(stop_iter_result, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"result"))) });
// rb_check_to_int on the status candidate: None when it does not convert
fn sysexit_status_arg(c: &mut Ctx, x: Value) -> Result<Option<Value>, Esc> {
    if is_integer(x) { return Ok(Some(x)); }
    if is_float(x) { return crate::builtins::numeric_methods::rb_to_int(c, x).map(Some); }
    if !x.is_heap() { return Ok(None); }
    c.park(1, |c, p| {
        p.set(0, x);
        Ok(match crate::string::check_funcall(c, p.get(0), s::to_int)? { Some(r) if is_integer(r) => Some(r), _ => None })
    })
}
cfa!(sysexit_init, |c, a, _b| {
    let mut st = 0;
    let mut i = 0;
    if let Some(x) = a.get(0) {
        if x.v(c) == TRUE { i = 1; } else if x.v(c) == FALSE { st = 1; i = 1; }
        else if let Some(n) = sysexit_status_arg(c, x.v(c))? { st = crate::builtins::numeric_methods::num_to_int32(c, n)?; i = 1; }
    }
    a.from(i).check_argc(c, 0, 1)?;
    // none: the message is the class name, as CRuby
    ivar_set_raw(c, a.recv().v(c), s::mesg, a.get(i).map_or(NIL, |m| m.v(c)));
    ivar_set_raw(c, a.recv().v(c), s::status, Value::fix(st));
    Ok(NIL)
});
cfa!(sysexit_status, |c, a, _b| { let v = ivar_get(c, a.recv().v(c), s::status); Ok(if v == NIL { Value::fix(0) } else { v }) });
cfa!(sysexit_success, |c, a, _b| { let v = ivar_get(c, a.recv().v(c), s::status); Ok(Value::bool(v == NIL || (v.is_fixnum() && v.as_fix() as i32 & 0xff7f == 0))) });
// CRuby's exit_success_p reads the status as a wait status: WIFEXITED && WEXITSTATUS == 0, so 128, 65536 and INT_MIN count as success
// uncaught_throw_init: (tag, value, *exception's arguments)
cfa!(uncaught_init, |c, a, b| {
    a.check_argc(c, 2, usize::MAX)?;
    exc_initialize::call(c, a.recv().v(c), &a.from(2).vals(c), b)?;
    ivar_set_raw(c, a.recv().v(c), intern(b"tag"), a.arg(0).v(c));
    ivar_set_raw(c, a.recv().v(c), intern(b"value"), a.arg(1).v(c));
    Ok(NIL)
});
// uncaught_throw_to_s: the message is a format string given the tag
cfa!(uncaught_to_s, |c, a, _b| {
    let m = ivar_get(c, a.recv().v(c), s::mesg);
    // a nil message goes to format too: TypeError, as in CRuby
    let tag = ivar_get(c, a.recv().v(c), intern(b"tag"));
    funcall(c, a.recv().v(c), intern(b"format"), &[m, tag], std::ptr::null())
});
cfa!(uncaught_tag, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"tag"))) });
cfa!(uncaught_value, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), intern(b"value"))) });
// syserr_eqq: a SystemCallError (or anything with #errno) whose errno is the class's Errno
cfa!(syserr_eqq, |c, a, _b| {
    let sce = c.vm().c_system_call_error.get();
    if !is_kind_of(c, a.arg(0).v(c), sce) {
        if !respond_to(c, a.arg(0).v(c), intern(b"errno"), false) { return Ok(FALSE); }
    } else if a.recv().v(c) == sce { return Ok(TRUE); }
    // parked: the errno and the class's Errno (each call runs Ruby code)
    c.park(2, |c, p| {
        p.set(0, funcall(c, a.arg(0).v(c), intern(b"errno"), &[], std::ptr::null())?);
        p.set(1, funcall(c, a.recv().v(c), intern(b"const_get"), &[Value::sym(intern(b"Errno"))], std::ptr::null())?);
        let (num, e) = (p.get(0), p.get(1));
        Ok(Value::bool(if num.is_fixnum() { num == e } else { crate::builtins::array_methods::rb_eq(c, num, e)? }))
    })
});
cfa!(syscallerr_init, |c, a, _b| {
    // syserr_initialize; the message / errno / func arguments by their slots, a class's Errno constant in a park slot
    let k = real_class_of(c, a.recv().v(c));
    c.park(1, |c, q| {
    let (mut mesg, mut error, func): (Option<&crate::slots::Slot>, Option<&crate::slots::Slot>, Option<&crate::slots::Slot>);
    let sl = a.slots();
    if k == c.vm().c_system_call_error.get() {
        a.check_argc(c, 1, 3)?;
        (mesg, error, func) = (sl.first(), sl.get(1), sl.get(2));
        if sl.len() == 1 && sl[0].get().is_fixnum() { error = mesg; mesg = None; }
        if let Some(e) = error.filter(|e| e.get() != NIL) {
            // a known errno turns the instance into Errno::X
            let n = crate::builtins::numeric_methods::num_to_long(c, e.get())?;
            if errno_message(n).is_some() { let ek = errno_class(c, n); obj_set_klass(a.recv().v(c), ek); }
        }
    } else {
        a.check_argc(c, 0, 2)?;
        (mesg, func) = (sl.first(), sl.get(1));
        error = None;
        for &kk in ancestors(c, k).iter() { if let Some(v) = const_get_at(c, kk, intern(b"Errno")) { q.set(0, v); error = Some(q.slot(0)); break; } }
    }
    let ev = |e: Option<&crate::slots::Slot>| e.map_or(NIL, |x| x.get());
    let msg = if ev(error) == NIL { "unknown error".to_string() } else { let n = crate::builtins::numeric_methods::num_to_long(c, ev(error))?; errno_text(Value::fix(n)) };
    // the strerror text in the locale; a non-ASCII func / mesg brings its encoding (rb_str_catf)
    let mut msg = msg.into_bytes();
    let mut enc = crate::builtins::encoding::locale_enc();
    if ev(mesg) != NIL {
        // #to_str's bytes are copied before func's #to_s runs
        let s = expect_str(c, ev(mesg))?;
        let (sb, se) = (c.str_bytes(s).to_vec(), c.str_enc(s));
        if ev(func) != NIL {
            let f = crate::rt::srb_tostr(c, ev(func))?;
            msg.extend_from_slice(b" @ "); msg.extend_from_slice(c.str_bytes(f));
            enc = crate::builtins::io::errno_msg_enc(c.str_bytes(f), c.str_enc(f));
        }
        msg.extend_from_slice(b" - "); msg.extend_from_slice(&sb);
        if !is_ascii(&sb) || !crate::builtins::encoding::ascii_compat(se) { enc = se; }
    }
    let m = c.str_new_enc(&msg, enc);
    ivar_set_raw(c, a.recv().v(c), s::mesg, m);
    ivar_set_raw(c, a.recv().v(c), s::errno, ev(error));
    Ok(NIL)
    })
});
cfa!(syscallerr_errno, |c, a, _b| { Ok(ivar_get(c, a.recv().v(c), s::errno)) });

pub fn init(c: &mut Ctx) {
    let vmr = c.vm();
    let e = vmr.c_exception.get();
    define_private_cfunc(c, e, "initialize", exc_initialize, -1);
    define_singleton_cfunc(c, e, "exception", exc_s_exception, -1);
    define_singleton_cfunc(c, e, "to_tty?", exc_s_to_tty, 0);
    define_cfunc(c, e, "exception", exc_exception, -1);
    define_cfunc(c, e, "to_s", exc_to_s, 0);
    define_cfunc(c, e, "message", exc_message, 0);
    // CRuby defines these on Exception itself (same bodies as Kernel / BasicObject)
    define_cfunc(c, e, "respond_to?", crate::builtins::object::k_respond_to, -1);
    define_private_cfunc(c, e, "method_missing", crate::builtins::object::bo_method_missing, -1);
    define_private_cfunc(c, e, "respond_to_missing?", crate::builtins::object::k_respond_to_missing, 2);
    define_cfunc(c, e, "detailed_message", exc_detailed_message, -1);
    let se = vmr.c_syntax_error.get();
    define_private_cfunc(c, se, "initialize", syntax_err_init, -1);
    let m = new_module(c);
    define_cfunc(c, m, "detailed_message", syntax_err_detailed_message, -1);
    prepend_module(c, se, m);
    SS_MOD.set(c, m);
    define_cfunc(c, e, "inspect", exc_inspect, 0);
    define_cfunc(c, e, "backtrace", exc_backtrace, 0);
    define_cfunc(c, e, "set_backtrace", exc_set_backtrace, 1);
    define_cfunc(c, e, "backtrace_locations", exc_backtrace_locations, 0);
    define_cfunc(c, e, "cause", exc_cause, 0);
    define_cfunc(c, e, "==", exc_eq, 1);
    define_cfunc(c, e, "full_message", exc_full_message, -1);
    let ne = vmr.c_name_error.get();
    define_private_cfunc(c, ne, "initialize", name_err_init, -1);
    define_cfunc(c, ne, "name", name_err_name, 0);
    define_cfunc(c, ne, "receiver", name_err_receiver, 0);
    define_cfunc(c, ne, "local_variables", name_err_local_variables, 0);
    define_cfunc(c, vmr.c_no_method_error.get(), "args", nm_err_args, 0);
    define_private_cfunc(c, vmr.c_no_method_error.get(), "initialize", name_err_init, -1);
    define_cfunc(c, vmr.c_load_error.get(), "message", exc_message, 0);
    define_cfunc(c, vmr.c_uncaught_throw_error.get(), "to_s", uncaught_to_s, 0);
    define_private_cfunc(c, vmr.c_uncaught_throw_error.get(), "initialize", uncaught_init, -1);
    define_private_cfunc(c, vmr.c_key_error.get(), "initialize", key_err_init, -1);
    define_cfunc(c, vmr.c_key_error.get(), "key", key_err_key, 0);
    define_cfunc(c, vmr.c_key_error.get(), "receiver", name_err_receiver, 0);
    define_private_cfunc(c, vmr.c_frozen_error.get(), "initialize", frozen_err_init, -1);
    define_cfunc(c, vmr.c_frozen_error.get(), "receiver", name_err_receiver, 0);
    define_cfunc(c, vmr.c_no_matching_pattern_key_error.get(), "key", key_err_key, 0);
    define_private_cfunc(c, vmr.c_no_matching_pattern_key_error.get(), "initialize", nmpk_err_init, -1);
    define_cfunc(c, vmr.c_no_matching_pattern_key_error.get(), "matchee", nmpk_err_matchee, 0);
    define_cfunc(c, vmr.c_stop_iteration.get(), "result", stop_iter_result, 0);
    define_private_cfunc(c, vmr.c_system_exit.get(), "initialize", sysexit_init, -1);
    define_cfunc(c, vmr.c_system_exit.get(), "status", sysexit_status, 0);
    define_cfunc(c, vmr.c_system_exit.get(), "success?", sysexit_success, 0);
    define_cfunc(c, vmr.c_uncaught_throw_error.get(), "tag", uncaught_tag, 0);
    define_cfunc(c, vmr.c_uncaught_throw_error.get(), "value", uncaught_value, 0);
    define_private_cfunc(c, vmr.c_system_call_error.get(), "initialize", syscallerr_init, -1);
    define_singleton_cfunc(c, vmr.c_system_call_error.get(), "===", syserr_eqq, 1);
    define_cfunc(c, vmr.c_system_call_error.get(), "errno", syscallerr_errno, 0);
    define_cfunc(c, vmr.c_local_jump_error.get(), "reason", lje_reason, 0);
    define_cfunc(c, vmr.c_local_jump_error.get(), "exit_value", lje_exit_value, 0);
    let _ = sym_str;
}
