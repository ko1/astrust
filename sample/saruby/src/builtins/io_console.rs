// io/console: console.c of io-console 0.9.5 (the gem CRuby 4.0.10 activates), its termios part.
// Terminal modes are the kernel's struct termios through ioctl(TCGETS / TCSETS) (sys::ioctl_buf),
// IO::Console::Mode keeps one as a hidden 36-byte String.
#![forbid(unsafe_code)]
use crate::array::*;
use crate::builtins::io::{self, RIo};
use crate::builtins::numeric_methods::{num_to_int32, num_to_long};
use crate::builtins::sys;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::string::*;
use crate::symbol::intern;
use crate::value::*;
use crate::{cfa, cfa_pairs};
use crate::args::Rooted;
use crate::vm::*;

const TCGETS: u64 = 0x5401;
const TCSETS: u64 = 0x5402;
const TCFLSH: u64 = 0x540b;
const TIOCGWINSZ: u64 = 0x5413;
const TIOCSWINSZ: u64 = 0x5414;
/// sizeof(struct termios) of the kernel: 4 flag words, c_line, c_cc[19]
const TLEN: usize = 36;
type Term = [u8; TLEN];
const IFLAG: usize = 0; const OFLAG: usize = 1; const CFLAG: usize = 2; const LFLAG: usize = 3;
const CC: usize = 17;
const VTIME: usize = 5; const VMIN: usize = 6;
const IGNBRK: u32 = 0o1; const BRKINT: u32 = 0o2; const PARMRK: u32 = 0o10; const ISTRIP: u32 = 0o40; const INLCR: u32 = 0o100; const IGNCR: u32 = 0o200; const ICRNL: u32 = 0o400; const IXON: u32 = 0o2000;
const OPOST: u32 = 0o1;
const ISIG: u32 = 0o1; const ICANON: u32 = 0o2; const ECHO: u32 = 0o10; const ECHOE: u32 = 0o20; const ECHOK: u32 = 0o40; const ECHONL: u32 = 0o100; const IEXTEN: u32 = 0o100000;
const CSIZE: u32 = 0o60; const CS8: u32 = 0o60; const PARENB: u32 = 0o400;
const CSI: &str = "\x1b[";

fn fl(t: &Term, i: usize) -> u32 { u32::from_ne_bytes([t[i * 4], t[i * 4 + 1], t[i * 4 + 2], t[i * 4 + 3]]) }
fn set_fl(t: &mut Term, i: usize, f: impl Fn(u32) -> u32) { let v = f(fl(t, i)); t[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes()); }

// ioctl_buf: TCGETS / TCSETS move 36 bytes, TIOC[GS]WINSZ 8: every buffer here is 64
fn getattr(fd: i32) -> Result<Term, i64> {
    let mut b = [0u8; 64];
    if sys::ioctl_buf(fd, TCGETS, &mut b) < 0 { return Err(sys::errno()); }
    let mut t = [0u8; TLEN];
    t.copy_from_slice(&b[..TLEN]);
    Ok(t)
}
/// tcsetattr(TCSANOW), retried on EINTR.
fn setattr(fd: i32, t: &Term) -> Result<(), i64> {
    loop {
        let mut b = [0u8; 64];
        b[..TLEN].copy_from_slice(t);
        if sys::ioctl_buf(fd, TCSETS, &mut b) == 0 { return Ok(()); }
        let e = sys::errno();
        if e != sys::EINTR { return Err(e); }
    }
}

#[derive(Clone, Copy)]
struct RawOpts { vmin: u8, vtime: u8, intr: bool }
#[derive(Clone, Copy)]
enum Setter { Raw(Option<RawOpts>), Cooked, NoEcho, Echo }
fn apply(t: &mut Term, s: Setter) {
    match s {
        Setter::Raw(o) => {
            // cfmakeraw, then ECHOE / ECHOK off
            set_fl(t, IFLAG, |x| x & !(IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON));
            set_fl(t, OFLAG, |x| x & !OPOST);
            set_fl(t, LFLAG, |x| x & !(ECHO | ECHONL | ICANON | ISIG | IEXTEN | ECHOE | ECHOK));
            set_fl(t, CFLAG, |x| (x & !(CSIZE | PARENB)) | CS8);
            t[CC + VMIN] = 1; t[CC + VTIME] = 0;
            if let Some(r) = o {
                t[CC + VMIN] = r.vmin; t[CC + VTIME] = r.vtime;
                if r.intr { set_fl(t, IFLAG, |x| x | BRKINT); set_fl(t, LFLAG, |x| x | ISIG); set_fl(t, OFLAG, |x| x | OPOST); }
            }
        }
        Setter::Cooked => {
            set_fl(t, IFLAG, |x| x | BRKINT | ISTRIP | ICRNL | IXON);
            set_fl(t, OFLAG, |x| x | OPOST);
            set_fl(t, LFLAG, |x| x | ECHO | ECHOE | ECHOK | ECHONL | ICANON | ISIG | IEXTEN);
        }
        Setter::NoEcho => set_fl(t, LFLAG, |x| x & !(ECHO | ECHOE | ECHOK | ECHONL)),
        Setter::Echo => set_fl(t, LFLAG, |x| x | ECHO | ECHOE | ECHOK | ECHONL),
    }
}
fn echo_p(t: &Term) -> bool { fl(t, LFLAG) & (ECHO | ECHONL) != 0 }

fn clamp_uchar(n: i64) -> u8 { n.clamp(0, 255) as u8 }
/// (vtime * 10) as NUM2INT does
fn to_vtime(c: &mut Ctx, v: Value) -> Result<i64, Esc> { let x = funcall(c, v, intern(b"*"), &[Value::fix(10)], Blk::NONE)?; num_to_int32(c, x) }
/// rawmode_opt: min: / time: / intr: (no positional argument).
fn rawmode_opt(c: &mut Ctx, a: &[Value], max: usize) -> Result<(Option<RawOpts>, usize), Esc> {
    let (pos, kw) = kw_split(c, a);
    check_argc(c, pos, 0, max)?;
    let n = pos.len();
    let Some(h) = kw else { return Ok((None, n)) };
    // slots: the options Hash, then the three values (each lookup may run Ruby code)
    c.park(4, |c, p| {
        p.set(0, h);
        kw_unknown(c, p.get(0), &["min", "time", "intr"])?;
        let get = |c: &mut Ctx, k: &str| -> Result<Value, Esc> { Ok(crate::hash::hash_get_opt(c, p.get(0), sym_value(k))?.unwrap_or(NIL)) };
        for (i, k) in ["min", "time", "intr"].into_iter().enumerate() { let v = get(c, k)?; p.set(1 + i, v); }
        let mut o = RawOpts { vmin: 1, vtime: 0, intr: false };
        let mut set = false;
        if p.get(1) != NIL { o.vmin = clamp_uchar(num_to_int32(c, p.get(1))?); set = true; }
        if p.get(2) != NIL { let t = to_vtime(c, p.get(2))?; o.vtime = clamp_uchar(t); set = true; }
        let intr = p.get(3);
        if intr == TRUE { o.intr = true; set = true; } else if intr == FALSE { set = true; } else if intr != NIL {
            let s = crate::rt::srb_tostr(c, p.get(3))?;
            let m = format!("true or false expected as intr: {}", String::from_utf8_lossy(c.str_bytes(s)));
            return arg_err(c, m);
        }
        Ok((if set { Some(o) } else { None }, n))
    })
}

/// (read fd, write fd): rb_io_descriptor of the IO and of its write IO.
fn fds(c: &mut Ctx, v: Value) -> Result<(i32, i32), Esc> {
    let io: &mut RIo = io::get_io(c, v)?;
    Ok((io.fd, if io.wfd >= 0 { io.wfd } else { io.fd }))
}
fn rfd(c: &mut Ctx, v: Value) -> Result<i32, Esc> { Ok(fds(c, v)?.0) }
fn wfd(c: &mut Ctx, v: Value) -> Result<i32, Esc> { Ok(fds(c, v)?.1) }
/// sys_fail(io): rb_sys_fail_str(rb_io_path(io)).
fn sys_fail(c: &mut Ctx, v: Value, e: i64) -> Esc {
    let p = io::rio(c, v).filter(|i| i.has_path).map(|i| String::from_utf8_lossy(&i.path).into_owned());
    match p { Some(p) => crate::builtins::exception::raise_errno_plain(c, e, &p), None => crate::builtins::exception::raise_errno(c, e, "") }
}

/// ttymode: both descriptors in the mode while `f` runs, then back (a failure to restore wins).
fn ttymode(c: &mut Ctx, v: impl Rooted, s: Setter, f: impl FnOnce(&mut Ctx) -> RV) -> RV {
    let (r, w) = fds(c, v.v(c))?;
    let (mut saved, mut ok, mut error): ([Option<(i32, Term)>; 2], bool, i64) = ([None, None], false, 0);
    for (i, fd) in [r, w].into_iter().enumerate() {
        if fd == -1 || (i == 1 && fd == r) { continue; }
        match getattr(fd) {
            Ok(t) => { let mut n = t; apply(&mut n, s); match setattr(fd, &n) { Ok(()) => { saved[i] = Some((fd, t)); ok = true; } Err(e) => error = e } }
            Err(e) => error = e,
        }
    }
    let res = if ok { Some(f(c)) } else { None };
    let mut failed = !ok;
    for (i, sv) in saved.iter().enumerate() {
        let Some((fd, t)) = sv else { continue };
        let now = fds(c, v.v(c))?;
        if *fd != if i == 0 { now.0 } else { now.1 } { continue; }
        if let Err(e) = setattr(*fd, t) { error = e; failed = true; }
    }
    if failed { return Err(crate::builtins::exception::raise_errno(c, error, "")); }
    res.unwrap_or(Ok(NIL))
}

cfa!(m_raw, |c, a, b| {
    let (o, _) = rawmode_opt(c, &a.vals(c), 0)?;
    ttymode(c, a.recv(), Setter::Raw(o), |c| yield1(c, b, a.recv().v(c)))
});
fn set_mode_now(c: &mut Ctx, slf: Value, s: Setter) -> RV {
    let fd = rfd(c, slf)?;
    let mut t = match getattr(fd) { Ok(t) => t, Err(e) => return Err(sys_fail(c, slf, e)) };
    apply(&mut t, s);
    if let Err(e) = setattr(fd, &t) { return Err(sys_fail(c, slf, e)); }
    Ok(slf)
}
cfa!(m_set_raw, |c, a, _b| { let (o, _) = rawmode_opt(c, &a.vals(c), 0)?; set_mode_now(c, a.recv().v(c), Setter::Raw(o)) });
cfa!(m_cooked, |c, _a, b| ttymode(c, _a.recv(), Setter::Cooked, |c| yield1(c, b, _a.recv().v(c))));
cfa!(m_set_cooked, |c, _a, _b| set_mode_now(c, _a.recv().v(c), Setter::Cooked));
cfa!(m_getch, |c, a, _b| {
    let (o, _) = rawmode_opt(c, &a.vals(c), 0)?;
    ttymode(c, a.recv(), Setter::Raw(o), |c| funcall(c, a.recv().v(c), intern(b"getc"), &[], Blk::NONE))
});
cfa!(m_input_pending, |c, _a, _b| {
    let io = io::get_io(c, _a.recv().v(c))?;
    if io.rpos < io.rbuf.len() { return Ok(TRUE); }
    let fd = io.fd;
    let r = io::wait_one(c, _a.recv().v(c), fd, sys::POLLIN, Some(std::time::Instant::now()), Value::fix(0))?;
    Ok(Value::bool(r.is_some()))
});
cfa!(m_noecho, |c, _a, b| ttymode(c, _a.recv(), Setter::NoEcho, |c| yield1(c, b, _a.recv().v(c))));
cfa!(m_set_echo, |c, a, _b| {
    let fd = rfd(c, a.recv().v(c))?;
    let mut t = match getattr(fd) { Ok(t) => t, Err(e) => return Err(sys_fail(c, a.recv().v(c), e)) };
    apply(&mut t, if a.arg(0).v(c).truthy() { Setter::Echo } else { Setter::NoEcho });
    if let Err(e) = setattr(fd, &t) { return Err(sys_fail(c, a.recv().v(c), e)); }
    Ok(a.recv().v(c))
});
cfa!(m_echo_p, |c, _a, _b| {
    let fd = rfd(c, _a.recv().v(c))?;
    match getattr(fd) { Ok(t) => Ok(Value::bool(echo_p(&t))), Err(e) => Err(sys_fail(c, _a.recv().v(c), e)) }
});

// ---- IO::Console::Mode ----------------------------------------------------------------------

fn term_sym() -> Sym { intern(b"__termios") }
fn mode_class(c: &Ctx) -> Option<Value> {
    let con = const_get_at(c, c.vm().c_io.get(), intern(b"Console"))?;
    const_get_at(c, con, intern(b"Mode"))
}
fn is_mode(c: &Ctx, v: Value) -> bool { mode_class(c).is_some_and(|k| v.is_heap() && crate::builtins::inherits(c, real_class_of(c, v), k)) }
/// rb_check_typeddata of a Mode (an allocated, never-set one is zeroed).
fn mode_get(c: &mut Ctx, v: Value) -> Result<Term, Esc> {
    if !is_mode(c, v) { return type_err(c, format!("wrong argument type {} (expected console-mode)", crate::builtins::kernel::class_name_for_err(c, v))); }
    let s = ivar_get(c, v, term_sym());
    let mut t = [0u8; TLEN];
    if is_string(s) && c.str_bytes(s).len() == TLEN { t.copy_from_slice(c.str_bytes(s)); }
    Ok(t)
}
/// Returns the object (the String allocation may move it).
fn mode_put(c: &mut Ctx, v: Value, t: &Term) -> Value {
    // the object in a slot: the String is allocated first
    c.park(1, |c, p| { p.set(0, v); let s = c.str_new_enc(t, crate::object::ENC_BINARY); ivar_set_raw(c, p.get(0), term_sym(), s); Ok(p.get(0)) }).unwrap_or(v)
}
fn mode_new(c: &mut Ctx, k: Value, t: &Term) -> RV { let v = crate::builtins::object::alloc_instance(c, k)?; Ok(mode_put(c, v, t)) }
cfa!(mode_init_copy, |c, a, _b| { mode_get(c, a.recv().v(c))?; let t = mode_get(c, a.arg(0).v(c))?; mode_put(c, a.recv().v(c), &t); Ok(a.recv().v(c)) });
cfa!(mode_echo, |c, _a, _b| { let t = mode_get(c, _a.recv().v(c))?; Ok(Value::bool(echo_p(&t))) });
cfa!(mode_set_echo, |c, a, _b| {
    let mut t = mode_get(c, a.recv().v(c))?;
    apply(&mut t, if a.arg(0).v(c).truthy() { Setter::Echo } else { Setter::NoEcho });
    mode_put(c, a.recv().v(c), &t);
    Ok(a.recv().v(c))
});
cfa!(mode_set_raw, |c, a, _b| {
    let mut t = mode_get(c, a.recv().v(c))?;
    let (o, _) = rawmode_opt(c, &a.vals(c), 0)?;
    apply(&mut t, Setter::Raw(o));
    mode_put(c, a.recv().v(c), &t);
    Ok(a.recv().v(c))
});
cfa!(mode_raw, |c, a, _b| {
    let mut t = mode_get(c, a.recv().v(c))?;
    let (o, _) = rawmode_opt(c, &a.vals(c), 0)?;
    apply(&mut t, Setter::Raw(o));
    let k = real_class_of(c, a.recv().v(c));
    mode_new(c, k, &t)
});
cfa!(mode_min, |c, _a, _b| { let t = mode_get(c, _a.recv().v(c))?; Ok(Value::fix(t[CC + VMIN] as i64)) });
cfa!(mode_set_min, |c, a, _b| {
    let mut t = mode_get(c, a.recv().v(c))?;
    t[CC + VMIN] = if a.arg(0).v(c) == NIL { 1 } else { clamp_uchar(num_to_int32(c, a.arg(0).v(c))?) };
    mode_put(c, a.recv().v(c), &t);
    Ok(a.arg(0).v(c))
});
cfa!(mode_time, |c, _a, _b| {
    let t = mode_get(c, _a.recv().v(c))?;
    Ok(crate::builtins::rational::rat_new(c, Value::fix(t[CC + VTIME] as i64), Value::fix(10)))
});
cfa!(mode_set_time, |c, a, _b| {
    let mut t = mode_get(c, a.recv().v(c))?;
    t[CC + VTIME] = if a.arg(0).v(c) == NIL { 0 } else { let x = to_vtime(c, a.arg(0).v(c))?; clamp_uchar(x) };
    mode_put(c, a.recv().v(c), &t);
    Ok(a.arg(0).v(c))
});
cfa!(m_console_mode, |c, _a, _b| {
    let fd = rfd(c, _a.recv().v(c))?;
    let t = match getattr(fd) { Ok(t) => t, Err(e) => return Err(sys_fail(c, _a.recv().v(c), e)) };
    let Some(k) = mode_class(c) else { return Ok(NIL) };
    mode_new(c, k, &t)
});
cfa!(m_set_console_mode, |c, a, _b| {
    let fd = rfd(c, a.recv().v(c))?;
    let t = mode_get(c, a.arg(0).v(c))?;
    if let Err(e) = setattr(fd, &t) { return Err(sys_fail(c, a.recv().v(c), e)); }
    Ok(a.arg(0).v(c))
});

// ---- window size, flushing ------------------------------------------------------------------

cfa!(m_winsize, |c, _a, _b| {
    let fd = wfd(c, _a.recv().v(c))?;
    let mut b = [0u8; 64];
    if sys::ioctl_buf(fd, TIOCGWINSZ, &mut b) < 0 { let e = sys::errno(); return Err(sys_fail(c, _a.recv().v(c), e)); }
    let (r, col) = (u16::from_ne_bytes([b[0], b[1]]), u16::from_ne_bytes([b[2], b[3]]));
    Ok(c.ary_new_from(&[Value::fix(r as i64), Value::fix(col as i64)]))
});
/// NUM2UINT: an unsigned int, negative values wrapping
fn num2uint(c: &mut Ctx, v: Value) -> Result<u32, Esc> {
    let n = num_to_long(c, v)?;
    if n > u32::MAX as i64 || n < i32::MIN as i64 { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'unsigned int'", n, if n < 0 { "small" } else { "big" })); }
    Ok(n as u32)
}
cfa!(m_set_winsize, |c, a, _b| {
    // parked: 0 = self, 1.. = the elements as they are now (CRuby reads them before converting any; to_int runs Ruby code)
    c.park(5, |c, q| {
        q.set(0, a.recv().v(c));
        let size = crate::builtins::kernel::k_array(c, NIL, &[a.arg(0).v(c)], Blk::NONE)?;
        let n = c.ary_len(size);
        if n != 2 && n != 4 { return arg_err(c, format!("wrong number of arguments (given {}, expected 2 or 4)", n)); }
        for i in 0..n { q.set(1 + i, c.ary_get(size, i)); }
        let fd = wfd(c, q.get(0))?;
        let mut b = [0u8; 64];
        for i in 0..n { let x = q.get(1 + i); let v = if x == NIL { 0 } else { num2uint(c, x)? as u16 }; b[i * 2..i * 2 + 2].copy_from_slice(&v.to_ne_bytes()); }
        if sys::ioctl_buf(fd, TIOCSWINSZ, &mut b) < 0 { let e = sys::errno(); return Err(sys_fail(c, q.get(0), e)); }
        Ok(q.get(0))
    })
});
fn tcflush(c: &mut Ctx, slf: Value, fd: i32, q: i64) -> Result<(), Esc> {
    if sys::ioctl_int(fd, TCFLSH, q) < 0 { let e = sys::errno(); return Err(sys_fail(c, slf, e)); }
    Ok(())
}
cfa!(m_iflush, |c, _a, _b| { let fd = rfd(c, _a.recv().v(c))?; tcflush(c, _a.recv().v(c), fd, 0)?; Ok(_a.recv().v(c)) });
cfa!(m_oflush, |c, _a, _b| { let fd = wfd(c, _a.recv().v(c))?; tcflush(c, _a.recv().v(c), fd, 1)?; Ok(_a.recv().v(c)) });
cfa!(m_ioflush, |c, _a, _b| {
    let (r, w) = fds(c, _a.recv().v(c))?;
    if w != -1 && r != w { tcflush(c, _a.recv().v(c), r, 0)?; tcflush(c, _a.recv().v(c), w, 1)?; } else { tcflush(c, _a.recv().v(c), r, 2)?; }
    Ok(_a.recv().v(c))
});
cfa!(m_beep, |c, _a, _b| {
    let fd = wfd(c, _a.recv().v(c))?;
    if sys::write(fd, b"\x07") < 0 { let e = sys::errno(); return Err(sys_fail(c, _a.recv().v(c), e)); }
    Ok(_a.recv().v(c))
});

// ---- VT escape sequences --------------------------------------------------------------------

fn write_str(c: &mut Ctx, io: Value, s: &str) -> Result<(), Esc> {
    // the IO in a slot: the String is allocated before it is used
    c.park(1, |c, p| { p.set(0, io); let v = c.str_new(s.as_bytes()); funcall(c, p.get(0), intern(b"write"), &[v], Blk::NONE)?; Ok(()) })
}
cfa!(m_goto, |c, a, _b| {
    let (y, x) = (num2uint(c, a.arg(0).v(c))?, num2uint(c, a.arg(1).v(c))?);
    write_str(c, a.recv().v(c), &format!("{}{};{}H", CSI, y.wrapping_add(1) as i32, x.wrapping_add(1) as i32))?;
    Ok(a.recv().v(c))
});
fn console_move(c: &mut Ctx, io: Value, y: i32, x: i32) -> RV {
    if x != 0 || y != 0 {
        let mut s = String::new();
        if y != 0 { s += &format!("{}{}{}", CSI, y.unsigned_abs() as i32, if y < 0 { 'A' } else { 'B' }); }
        if x != 0 { s += &format!("{}{}{}", CSI, x.unsigned_abs() as i32, if x < 0 { 'D' } else { 'C' }); }
        // the IO in a slot: write runs Ruby code
        return c.park(1, |c, p| { p.set(0, io); write_str(c, io, &s)?; funcall(c, p.get(0), intern(b"flush"), &[], Blk::NONE)?; Ok(p.get(0)) });
    }
    Ok(io)
}
fn int_arg(c: &mut Ctx, v: Value) -> Result<i32, Esc> { Ok(num_to_int32(c, v)? as i32) }
cfa!(m_cursor_up, |c, a, _b| { let n = int_arg(c, a.arg(0).v(c))?; console_move(c, a.recv().v(c), n.wrapping_neg(), 0) });
cfa!(m_cursor_down, |c, a, _b| { let n = int_arg(c, a.arg(0).v(c))?; console_move(c, a.recv().v(c), n, 0) });
cfa!(m_cursor_left, |c, a, _b| { let n = int_arg(c, a.arg(0).v(c))?; console_move(c, a.recv().v(c), 0, n.wrapping_neg()) });
cfa!(m_cursor_right, |c, a, _b| { let n = int_arg(c, a.arg(0).v(c))?; console_move(c, a.recv().v(c), 0, n) });
cfa!(m_goto_column, |c, a, _b| {
    let x = num2uint(c, a.arg(0).v(c))?;
    write_str(c, a.recv().v(c), &format!("{}{}G", CSI, x.wrapping_add(1) as i32))?;
    Ok(a.recv().v(c))
});
fn mode_in_range(c: &mut Ctx, v: Value, high: i64, name: &str) -> Result<i64, Esc> {
    if v == NIL { return Ok(0); }
    let bad = |c: &mut Ctx| -> Result<i64, Esc> { let s = crate::rt::srb_tostr(c, v)?; let m = format!("wrong {} mode: {}", name, String::from_utf8_lossy(c.str_bytes(s))); arg_err(c, m) };
    if !is_integer(v) { return bad(c); }
    let m = num_to_int32(c, v)?;
    if m < 0 || m > high { return bad(c); }
    Ok(m)
}
cfa!(m_erase_line, |c, a, _b| { let m = mode_in_range(c, a.arg(0).v(c), 2, "line erase")?; write_str(c, a.recv().v(c), &format!("{}{}K", CSI, m))?; Ok(a.recv().v(c)) });
cfa!(m_erase_screen, |c, a, _b| { let m = mode_in_range(c, a.arg(0).v(c), 3, "screen erase")?; write_str(c, a.recv().v(c), &format!("{}{}J", CSI, m))?; Ok(a.recv().v(c)) });
fn console_scroll(c: &mut Ctx, io: Value, line: i32) -> RV {
    // the IO in a slot: write runs Ruby code
    c.park(1, |c, p| {
        p.set(0, io);
        if line != 0 { write_str(c, io, &format!("{}{}{}", CSI, line.unsigned_abs() as i32, if line < 0 { 'T' } else { 'S' }))?; }
        Ok(p.get(0))
    })
}
cfa!(m_scroll_forward, |c, a, _b| { let n = int_arg(c, a.arg(0).v(c))?; console_scroll(c, a.recv().v(c), n) });
cfa!(m_scroll_backward, |c, a, _b| { let n = int_arg(c, a.arg(0).v(c))?; console_scroll(c, a.recv().v(c), n.wrapping_neg()) });
cfa!(m_clear_screen, |c, _a, _b| {
    m_erase_screen(c, _a.recv().v(c), &[Value::fix(2)], Blk::NONE)?;
    m_goto(c, _a.recv().v(c), &[Value::fix(0), Value::fix(0)], Blk::NONE)
});
cfa!(m_hide_cursor, |c, _a, _b| { write_str(c, _a.recv().v(c), "\x1b[?25l")?; Ok(_a.recv().v(c)) });
cfa!(m_show_cursor, |c, _a, _b| { write_str(c, _a.recv().v(c), "\x1b[?25h")?; Ok(_a.recv().v(c)) });
/// read_vt_response: "\e[" numbers separated by ';' and a final byte.
fn read_vt_response(c: &mut Ctx, io: Value, query: &str) -> RV {
    if io::is_io(c, io) { write_str(c, io, query)?; funcall(c, io, intern(b"flush"), &[], Blk::NONE)?; } else { return Ok(NIL); }
    let gb = |c: &mut Ctx| funcall(c, io, intern(b"getbyte"), &[], Blk::NONE);
    if gb(c)? != Value::fix(0x1b) { return Ok(NIL); }
    if gb(c)? != Value::fix(b'[' as i64) { return Ok(NIL); }
    let res = c.ary_new();
    let mut num: i64 = 0;
    let mut last = NIL;
    loop {
        let b = gb(c)?;
        if b == NIL { break; }
        let ch = b.as_fix() as u8;
        if ch == b';' { c.ary_push(res, Value::fix(num)); num = 0; }
        else if ch.is_ascii_digit() { num = num * 10 + (ch - b'0') as i64; }
        else { c.ary_push(res, Value::fix(num)); last = c.str_new(&[ch]); break; }
    }
    c.ary_push(res, last);
    Ok(res)
}
cfa!(m_cursor, |c, _a, _b| {
    let resp = ttymode(c, _a.recv(), Setter::Raw(None), |c| read_vt_response(c, _a.recv().v(c), "\x1b[6n"))?;
    if !is_array(resp) || c.ary_len(resp) != 3 { return Ok(NIL); }
    let term = c.ary_get(resp, 2);
    if !is_string(term) || c.str_bytes(term) != b"R" { return Ok(NIL); }
    let (r, col) = (c.ary_get(resp, 0), c.ary_get(resp, 1));
    let (r, col) = (num2uint(c, r)?.wrapping_sub(1), num2uint(c, col)?.wrapping_sub(1));
    let (rv, cv) = (c.int_from_i64(r as i64), c.int_from_i64(col as i64));
    Ok(c.ary_new_from(&[rv, cv]))
});
cfa!(m_set_cursor, |c, a, _b| {
    let Some(p) = crate::array::check_array(c, a.arg(0).v(c))? else {
        return type_err(c, format!("no implicit conversion of {} into Array", crate::builtins::kernel::class_name_for_err(c, a.arg(0).v(c))));
    };
    if c.ary_len(p) != 2 { return arg_err(c, "expected 2D coordinate"); }
    let (y, x) = (c.ary_get(p, 0), c.ary_get(p, 1));
    m_goto(c, a.recv().v(c), &[y, x], Blk::NONE)
});
fn not_impl(c: &mut Ctx, name: &str) -> RV { err(c, c.vm().c_not_impl_error.get(), format!("{}() function is unimplemented on this machine", name)) }
cfa!(m_pressed, |c, _a, _b| not_impl(c, "pressed?"));
cfa!(m_input_events, |c, _a, _b| not_impl(c, "console_input_events"));
cfa!(m_winsize_changed, |c, _a, _b| not_impl(c, "check_winsize_changed"));

// ---- getpass, ttyname, IO.console -----------------------------------------------------------

fn default_rs(c: &mut Ctx) -> Value { c.str_new_enc(b"\n", crate::object::ENC_ASCII) }
cfa!(m_getpass, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    // the write IO (STDIN prompts on STDERR) is read from the receiver at each use
    let wio = |c: &Ctx| if a.recv().v(c) == c.vm().stdin.get() { c.vm().stderr.get() } else { a.recv().v(c) };
    if let Some(p) = a.get(0).filter(|p| p.v(c) != NIL) {
        let s = expect_str(c, p.v(c))?;
        if c.str_bytes(s).contains(&0) { return arg_err(c, "string contains null byte"); }
        funcall(c, wio(c), intern(b"write"), &[s], Blk::NONE)?;
    }
    funcall(c, wio(c), intern(b"flush"), &[], Blk::NONE)?;
    let r = ttymode(c, a.recv(), Setter::NoEcho, |c| funcall(c, a.recv().v(c), intern(b"gets"), &[], Blk::NONE));
    // the line (0) and the newline (1) are parked across the writes
    c.park(2, |c, q| {
        if let Ok(v) = r { q.set(0, v); }
        let rs = default_rs(c);
        q.set(1, rs);
        funcall(c, wio(c), intern(b"write"), &[q.get(1)], Blk::NONE)?;
        r?;
        if q.get(0) != NIL { funcall(c, q.get(0), intern(b"chomp!"), &[q.get(1)], Blk::NONE)?; }
        Ok(q.get(0))
    })
});
cfa!(m_ttyname, |c, _a, _b| {
    let fd = rfd(c, _a.recv().v(c))?;
    if sys::isatty(fd) != 1 { return Ok(NIL); }
    // ttyname_r reads the same link
    match std::fs::read_link(format!("/proc/self/fd/{}", fd)) {
        Ok(p) => { use std::os::unix::ffi::OsStrExt; let s = c.str_new_enc(p.as_os_str().as_bytes(), crate::object::ENC_ASCII); obj_set_flags(s, FL_FROZEN); Ok(s) }
        Err(e) => Err(crate::builtins::exception::raise_errno_plain(c, crate::builtins::exception::io_err_to_errno(&e), &format!("ttyname_r({})", fd))),
    }
});
fn console_sym() -> Sym { intern(b"__console_dev") }
cfa!(s_console, |c, a, _b| {
    let sym = match a.get(0).map(|x| x.v(c)) {
        Some(s) if s.is_sym() => Some(s),
        Some(s) => return type_err(c, format!("wrong argument type {} (expected Symbol)", crate::builtins::kernel::class_name_for_err(c, s))),
        None => None,
    };
    // one console per process (ractor-local storage in CRuby), kept on IO
    let holder = c.vm().c_io.get();
    let mut con = ivar_get(c, holder, console_sym());
    if con != NIL && io::rio(c, con).map(|i| i.closed || !i.init).unwrap_or(true) { ivar_set_raw(c, holder, console_sym(), NIL); con = NIL; }
    if let Some(s) = sym {
        if s == sym_value("close") && a.len() == 1 {
            if con != NIL { crate::builtins::io::close_io(c, con)?; ivar_set_raw(c, holder, console_sym(), NIL); }
            return Ok(NIL);
        }
    }
    if con == NIL {
        let fd = sys::open(c"/dev/tty", 2 | sys::O_CLOEXEC, 0);
        if fd < 0 { return Ok(NIL); }
        let klass = if a.recv().v(c) == c.vm().c_io.get() { c.vm().c_file.get() } else { a.recv().v(c) };
        con = io::new_io(c, klass, fd, b"/dev/tty", true, true);
        if let Some(i) = c.data_mut::<RIo>(con) { i.sync = true; i.has_path = true; }
        ivar_set_raw(c, holder, console_sym(), con);
        // re-read from the holder (its root): setting the ivar may collect
        con = ivar_get(c, holder, console_sym());
    }
    if let Some(s) = sym { return funcall(c, con, intern(b"send"), &[&[s][..], &a.from(1).vals(c)].concat(), Blk::NONE); }
    Ok(con)
});
// IO::platform_tty#tty?: nil or :any (the only kinds on this platform), then IO#tty?.
cfa!(platform_tty_p, |c, a, _b| {
    for i in 0..a.len() {
        let m = a.arg(i);
        if m.v(c) == NIL { continue; }
        if !m.v(c).is_sym() { return type_err(c, format!("wrong argument type {} (expected Symbol)", crate::builtins::kernel::class_name_for_err(c, m.v(c)))); }
        if m.v(c) != sym_value("any") { let s = crate::builtins::kernel::inspect_str(c, m.v(c))?; return arg_err(c, format!("unknown tty type: {}", s)); }
    }
    let io = io::get_io(c, a.recv().v(c))?;
    Ok(Value::bool(sys::isatty(io.fd) == 1))
});

pub fn init(c: &mut Ctx) {
    cfa_pairs!(s_console, platform_tty_p, m_raw, m_set_raw, m_cooked, m_set_cooked, m_getch, m_input_pending, m_noecho, m_set_echo, m_echo_p, mode_init_copy, mode_echo, mode_set_echo, mode_set_raw, mode_raw, mode_min, mode_set_min, mode_time, mode_set_time, m_console_mode, m_set_console_mode, m_winsize, m_set_winsize, m_iflush, m_oflush, m_ioflush, m_beep, m_goto, m_cursor_up, m_cursor_down, m_cursor_left, m_cursor_right, m_goto_column, m_erase_line, m_erase_screen, m_scroll_forward, m_scroll_backward, m_clear_screen, m_hide_cursor, m_show_cursor, m_cursor, m_set_cursor, m_pressed, m_input_events, m_winsize_changed, m_ttyname, m_getpass);
    let io = c.vm().c_io.get();
    let con = define_module_under(c, io, "Console");
    let ms: &[(&str, CFunc, i32)] = &[("raw", m_raw, -1), ("raw!", m_set_raw, -1), ("cooked", m_cooked, 0), ("cooked!", m_set_cooked, 0),
        ("getch", m_getch, -1), ("input_pending?", m_input_pending, 0), ("echo=", m_set_echo, 1), ("echo?", m_echo_p, 0),
        ("console_mode", m_console_mode, 0), ("console_mode=", m_set_console_mode, 1), ("noecho", m_noecho, 0), ("winsize", m_winsize, 0),
        ("winsize=", m_set_winsize, 1), ("iflush", m_iflush, 0), ("oflush", m_oflush, 0), ("ioflush", m_ioflush, 0), ("beep", m_beep, 0),
        ("goto", m_goto, 2), ("cursor", m_cursor, 0), ("cursor=", m_set_cursor, 1), ("hide_cursor", m_hide_cursor, 0), ("show_cursor", m_show_cursor, 0),
        ("cursor_up", m_cursor_up, 1), ("cursor_down", m_cursor_down, 1), ("cursor_left", m_cursor_left, 1), ("cursor_right", m_cursor_right, 1),
        ("goto_column", m_goto_column, 1), ("erase_line", m_erase_line, 1), ("erase_screen", m_erase_screen, 1), ("scroll_forward", m_scroll_forward, 1),
        ("scroll_backward", m_scroll_backward, 1), ("clear_screen", m_clear_screen, 0), ("pressed?", m_pressed, 1), ("console_input_events", m_input_events, -1),
        ("check_winsize_changed", m_winsize_changed, 0), ("getpass", m_getpass, -1), ("ttyname", m_ttyname, 0)];
    for &(n, f, ar) in ms { define_cfunc(c, io, n, f, ar); }
    let pt = define_module_under(c, io, "platform_tty");
    define_cfunc(c, pt, "tty?", platform_tty_p, -1);
    define_cfunc(c, pt, "isatty", platform_tty_p, -1);
    prepend_module(c, io, pt);
    define_singleton_cfunc(c, io, "console", s_console, -1);
    crate::builtins::stringio::init_console(c);
    let ver = c.str_new(b"0.9.5");
    obj_set_flags(ver, FL_FROZEN);
    // the VERSION String is parked: defining Mode allocates
    let Ok(mode) = c.park(1, |c, q| -> Result<Value, Esc> {
        q.set(0, ver);
        const_set(c, con, intern(b"VERSION"), q.get(0));
        let ob = c.vm().c_object.get();
        let mode = define_class_under(c, con, "Mode", ob);
        const_set(c, io, intern(b"ConsoleMode"), mode);
        const_set(c, mode, intern(b"VERSION"), q.get(0));
        Ok(mode)
    }) else { return };
    let _ = funcall(c, io, intern(b"deprecate_constant"), &[sym_value("ConsoleMode")], Blk::NONE);
    let _ = funcall(c, mode, intern(b"deprecate_constant"), &[sym_value("VERSION")], Blk::NONE);
    let _ = funcall(c, mode, intern(b"undef_method"), &[sym_value("initialize")], Blk::NONE);
    let mm: &[(&str, CFunc, i32)] = &[("initialize_copy", mode_init_copy, 1), ("echo?", mode_echo, 0), ("echo", mode_echo, 0), ("echo=", mode_set_echo, 1),
        ("raw!", mode_set_raw, -1), ("raw", mode_raw, -1), ("min", mode_min, 0), ("min=", mode_set_min, 1), ("time", mode_time, 0), ("time=", mode_set_time, 1)];
    for &(n, f, ar) in mm { define_cfunc(c, mode, n, f, ar); }
}
