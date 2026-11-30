// IO: fd-based streams with read/write buffers (File/Dir/Stat live in file.rs).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::obj_set_flags;
use crate::array::*;
use crate::builtins::exception::raise_errno;
use crate::builtins::kernel::*;
use crate::builtins::numeric_methods::num_to_long;
use crate::builtins::sys;
use crate::builtins::econv as ev;
use crate::builtins::io_conv::{self as cv, CErr};
use crate::string::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::{cfa, cfa_pairs};
use crate::args::Rooted;
use crate::vm::*;
use crate::gc::{kept, result_slot};
use std::os::unix::ffi::OsStrExt;

pub static STDOUT_SYNC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct RIo {
    pub fd: i32, pub wfd: i32, pub path: Vec<u8>, pub path_enc: u8, pub rbuf: Vec<u8>, pub rpos: usize, pub eof: bool, pub wbuf: Vec<u8>,
    pub closed: bool, pub init: bool, pub lineno: i64, pub writable: bool, pub readable: bool, pub binmode: bool, pub sync: bool,
    pub pid: i32, pub enc: Option<u8>, pub enc2: Option<u8>, pub ecflags: u32, pub autoclose: bool, pub has_path: bool, pub data: bool, pub rerr: i64,
    pub coop: bool, pub wouldblock: bool,   // coop: fill does not block, it sets wouldblock (other threads must run)
    pub ecrep: EcRep,   // replace: (ecopts)
    pub rcap: u32,   // CRuby's rbuf capacity once allocated (ungetbyte's limit); 0: not yet
    pub textmode: bool,   // FMODE_TEXTMODE
    pub wc_need: bool,   // writes are converted (conv_note keeps it)
    pub rfull: bool,   // the last fill read at least rcap bytes (or none yet)
    pub tty: bool,   // FMODE_TTY (io_check_tty at open): every write goes out at once
    pub conv: Option<Box<cv::IoConv>>,
}
impl RData for RIo {
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
impl Drop for RIo {
    #[inline]
    fn drop(&mut self) {
        if self.init && !self.closed && self.fd > 2 {
            if self.conv.is_some() { if let Ok(b) = cv::finish_writeconv(self) { self.wbuf.extend_from_slice(&b); } }
            io_flush_one(self);
            if self.autoclose { close_fds(self); }
        }
    }
}
/// The IO payload of `v`, if it is an IO.
pub fn rio(c: &Ctx, v: Value) -> Option<&RIo> { c.data::<RIo>(v) }
pub fn is_io(c: &Ctx, v: Value) -> bool { c.data::<RIo>(v).is_some() }
fn rio_mut(c: &mut Ctx, v: Value) -> Option<&mut RIo> { c.data_mut::<RIo>(v) }
/// An IO already checked to be one.
fn io_mut(c: &mut Ctx, v: Value) -> &mut RIo { c.data_mut::<RIo>(v).expect("saruby: not an IO") }
fn lossy(b: &[u8]) -> String { String::from_utf8_lossy(b).into_owned() }

/// A path in an Errno message: its bytes and encoding.
pub trait ErrPath { fn bytes_enc(&self) -> (&[u8], u8); }
// bytes of unknown encoding: UTF-8 if they are, else BINARY
fn guess_enc(b: &[u8]) -> u8 { if std::str::from_utf8(b).is_ok() { ENC_UTF8 } else { ENC_BINARY } }
impl ErrPath for &[u8] { fn bytes_enc(&self) -> (&[u8], u8) { (self, guess_enc(self)) } }
impl<const N: usize> ErrPath for &[u8; N] { fn bytes_enc(&self) -> (&[u8], u8) { (&self[..], guess_enc(&self[..])) } }
impl ErrPath for &Vec<u8> { fn bytes_enc(&self) -> (&[u8], u8) { (&self[..], guess_enc(self)) } }
impl ErrPath for &PathArg { fn bytes_enc(&self) -> (&[u8], u8) { (&self.0, self.1) } }
impl ErrPath for (&[u8], u8) { fn bytes_enc(&self) -> (&[u8], u8) { (self.0, self.1) } }
/// The encoding of strerror text in the locale with `b` (of `enc`) appended (rb_str_catf).
pub fn errno_msg_enc(b: &[u8], enc: u8) -> u8 {
    if is_ascii(b) && crate::builtins::encoding::ascii_compat(enc) { crate::builtins::encoding::locale_enc() } else { enc }
}
/// raise_errno whose detail ends with a path (CRuby's message carries the path in its encoding).
pub fn raise_errno_at(c: &mut Ctx, no: i64, pre: &str, path: impl ErrPath) -> Esc {
    let (path, penc) = path.bytes_enc();
    let k = crate::builtins::exception::errno_class(c, no);
    let mut m = crate::builtins::exception::errno_text(Value::fix(no)).into_bytes();
    if !pre.is_empty() || !path.is_empty() { m.extend_from_slice(b" @ "); m.extend_from_slice(pre.as_bytes()); m.extend_from_slice(path); }
    // the message first: make_exception_with parks it while the exception is made
    let enc = errno_msg_enc(path, penc);
    let ms = c.str_new_enc(&m, enc);
    let e = crate::vm::make_exception_with(c, k, ms);
    ivar_set_raw(c, e, s::errno, Value::fix(no));
    raise_exc(c, e)
}
/// A path argument: the String's bytes (any but NUL, as CRuby takes them) and encoding.
pub struct PathArg(pub Vec<u8>, pub u8);
impl PathArg {
    /// A path the system gave (in the filesystem encoding).
    pub fn sys(b: Vec<u8>) -> PathArg { PathArg(b, crate::builtins::encoding::default_external()) }
    pub fn as_bytes(&self) -> &[u8] { &self.0 }
    pub fn path(&self) -> &std::path::Path { std::path::Path::new(std::ffi::OsStr::from_bytes(&self.0)) }
    pub fn cstr(&self) -> std::ffi::CString { sys::cstr(&self.0) }
}
impl AsRef<std::path::Path> for PathArg { fn as_ref(&self) -> &std::path::Path { self.path() } }
impl std::fmt::Display for PathArg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&String::from_utf8_lossy(&self.0)) }
}

fn blank() -> RIo {
    RIo { fd: -1, wfd: -1, path: vec![], path_enc: ENC_UTF8, rbuf: vec![], rpos: 0, eof: false, wbuf: vec![], closed: false, init: false, lineno: 0, writable: false,
          readable: false, binmode: false, sync: false, pid: 0, enc: None, enc2: None, ecflags: 0, autoclose: true, has_path: false, data: false, rerr: 0, coop: false, wouldblock: false,
          ecrep: None, conv: None, rcap: 0, textmode: false, wc_need: false, rfull: true, tty: false }
}
fn opened(fd: i32, path: &[u8], r: bool, w: bool) -> RIo {
    let mut io = blank();
    io.fd = fd; io.path = path.to_vec(); io.readable = r; io.writable = w; io.init = true;
    io.tty = fd > 2 && sys::isatty(fd) == 1;
    io
}
pub fn new_io(c: &mut Ctx, klass: Value, fd: i32, path: &[u8], r: bool, w: bool) -> Value {
    let io = opened(fd, path, r, w);
    c.alloc(klass, Body::Data(Box::new(io)))
}
/// An IO for a descriptor its owner closes (what a scheduler's io_wait is given for a bare fd).
pub fn io_for_fd_noclose(c: &mut Ctx, fd: i32, r: bool, w: bool) -> Value {
    let k = c.vm().c_io.get();
    let mut io = opened(fd, b"", r, w);
    io.autoclose = false;
    c.alloc(k, Body::Data(Box::new(io)))
}
/// IO#dup / #clone: a blank IO of the class; initialize_copy dups the descriptor.
pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if !is_io(c, v) { return Ok(None); }
    let k = real_class_of(c, v);
    Ok(Some(c.alloc(k, Body::Data(Box::new(blank())))))
}
pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    if crate::builtins::inherits(c, klass, c.vm().c_io.get()) { return Ok(Some(c.alloc(klass, Body::Data(Box::new(blank()))))); }
    Ok(None)
}

/// Threads waiting on these fds get IOError (before the numbers can be reused).
fn cancel_waits(c: &mut Ctx, fd: i32, wfd: i32) { crate::builtins::blop::cancel_fd(c, fd); if wfd != fd { crate::builtins::blop::cancel_fd(c, wfd); } }
fn close_fds(io: &mut RIo) {
    // autoclose = false (FMODE_PREP): the descriptor stays open
    if !io.autoclose { io.fd = -1; io.wfd = -1; return; }
    if io.fd >= 0 { sys::close(io.fd); } if io.wfd >= 0 && io.wfd != io.fd { sys::close(io.wfd); }
    io.fd = -1; io.wfd = -1;
}
fn out_fd(io: &RIo) -> i32 { if io.wfd >= 0 { io.wfd } else { io.fd } }

pub fn flush_one(io: &mut RIo) -> Option<i64> { io_flush_one(io) }
fn io_flush_one(io: &mut RIo) -> Option<i64> {
    if io.wbuf.is_empty() { return None; }
    let b = std::mem::take(&mut io.wbuf);
    sys::write_fd(out_fd(io), &b).err()
}
/// IO#flush / #close: a failed flush keeps the data (io_fflush), so close reports it again.
fn flush_keep(io: &mut RIo) -> Option<i64> {
    if io.wbuf.is_empty() { return None; }
    let b = std::mem::take(&mut io.wbuf);
    let e = sys::write_fd(out_fd(io), &b).err();
    if e.is_some() { io.wbuf = b; }
    e
}

pub fn flush_all(c: &mut Ctx) {
    out_flush();
    crate::gc::each_object(|v| { if let Some(io) = c.data_mut::<RIo>(v) { if io.init && !io.closed { io_flush_one(io); } } });
}

/// IOError / TypeError unless `v` is an open IO (and writable, if asked).
fn check_open(c: &mut Ctx, v: Value, want_w: bool) -> Result<(), Esc> {
    let st = match c.data::<RIo>(v) {
        None => 0, Some(i) if !i.init => 1, Some(i) if i.closed => 2, Some(i) if want_w && !i.writable => 3, _ => return Ok(()),
    };
    match st {
        0 => type_err(c, format!("wrong argument type {} (expected IO)", class_name_for_err(c, v))),
        1 => err(c, c.vm().c_io_error.get(), "uninitialized stream"),
        2 => err(c, c.vm().c_io_error.get(), "closed stream"),
        _ => err(c, c.vm().c_io_error.get(), "not opened for writing"),
    }
}
/// The open stream behind `v` (IOError when closed / uninitialized).
pub fn get_io(c: &mut Ctx, v: Value) -> Result<&mut RIo, Esc> { check_open(c, v, false)?; Ok(io_mut(c, v)) }
#[inline]
fn readable(c: &mut Ctx, v: impl Rooted) -> Result<&mut RIo, Esc> { readable_check(c, v)?; Ok(io_mut(c, v.v(c))) }
/// readable for a byte-oriented read (rb_io_check_byte_readable).
#[inline]
fn readable_bytes(c: &mut Ctx, v: impl Rooted) -> Result<&mut RIo, Esc> { readable_check_b::<true>(c, v)?; Ok(io_mut(c, v.v(c))) }
/// An open readable stream, without waiting for data.
#[inline]
fn readable_nowait(c: &mut Ctx, v: Value) -> Result<&mut RIo, Esc> {
    check_open(c, v, false)?;
    let io = io_mut(c, v);
    if !io.readable { return err(c, c.vm().c_io_error.get(), "not opened for reading"); }
    if !io.wbuf.is_empty() { io_flush_one(io); }
    if io.rerr != 0 { let e = std::mem::take(&mut io.rerr); let p = io.path.clone(); return Err(raise_errno_at(c, e, "io_fread - ", &p)); }
    Ok(io_mut(c, v))
}
#[inline]
fn readable_check(c: &mut Ctx, v: impl Rooted) -> Result<(), Esc> { readable_check_b::<false>(c, v) }
const BYTE_READ_MSG: &str = "byte oriented read for character buffered IO";
#[inline]
fn readable_check_b<const BYTES: bool>(c: &mut Ctx, v: impl Rooted) -> Result<(), Esc> {
    let io = readable_nowait(c, v.v(c))?;
    if BYTES && cv::char_pending(io) { return Err(io_error(c, BYTE_READ_MSG)); }
    let (empty, fd) = (io.rpos >= io.rbuf.len() && !io.data && !cv::char_pending(io), io.fd);
    if empty && (crate::builtins::thread::active(c) || io_timeout(c, v.v(c)).is_some()) { coop_fill(c, v, fd)?; }
    Ok(())
}
// ---- IO#timeout: kept as a hidden ivar; looked up only once some IO has one -------------------
static TIMEOUTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn timeout_sym() -> Sym { intern(b"__io_timeout") }
/// The IO#timeout of `v`, if set.
pub fn io_timeout(c: &Ctx, v: Value) -> Option<std::time::Duration> {
    if !TIMEOUTS.load(std::sync::atomic::Ordering::Relaxed) { return None; }
    let t = ivar_get(c, v, intern(b"__io_timeout_ns"));
    if t.is_fixnum() { Some(std::time::Duration::from_nanos(t.as_fix().max(0) as u64)) } else { None }
}
/// IO::TimeoutError (made on first use: saruby's boot does not define it).
pub fn timeout_error_class(c: &mut Ctx) -> Value {
    let io = c.vm().c_io.get();
    match const_get_at(c, io, intern(b"TimeoutError")) { Some(k) => k, None => define_class_under(c, io, "TimeoutError", c.vm().c_io_error.get()) }
}
/// IO#timeout as set (nil: none).
pub fn io_timeout_value(c: &Ctx, v: Value) -> Value { if TIMEOUTS.load(std::sync::atomic::Ordering::Relaxed) { ivar_get(c, v, timeout_sym()) } else { NIL } }
cfa!(io_get_timeout, |c, _a, _b| { get_io(c, _a.recv().v(c))?; Ok(if TIMEOUTS.load(std::sync::atomic::Ordering::Relaxed) { ivar_get(c, _a.recv().v(c), timeout_sym()) } else { NIL }) });
cfa!(io_set_timeout, |c, a, _b| {
    let t = a.arg(0);
    if t.v(c) != NIL {
        if !is_kind_of(c, t.v(c), c.vm().c_numeric.get()) { return type_err(c, format!("can't convert {} into time interval", class_name_for_err(c, t.v(c)))); }
        let f = crate::builtins::numeric_methods::to_f(c, t.v(c))?;
        if f < 0.0 { return arg_err(c, "time interval must not be negative"); }
        TIMEOUTS.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    get_io(c, a.recv().v(c))?;
    if t.v(c) != NIL || TIMEOUTS.load(std::sync::atomic::Ordering::Relaxed) {
        let ns = if t.v(c) == NIL { NIL } else { let f = crate::builtins::numeric_methods::to_f(c, t.v(c))?; Value::fix((f.min(1e9) * 1e9) as i64) };
        ivar_set_raw(c, a.recv().v(c), timeout_sym(), t.v(c));
        ivar_set_raw(c, a.recv().v(c), intern(b"__io_timeout_ns"), ns);
    }
    Ok(t.v(c))
});
thread_local! { static SPARE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) }; }
/// With other threads running, an empty read buffer is filled by a READ blop: this thread parks,
/// the engine reads when the fd is ready, and the bytes are appended to rbuf.
fn coop_fill(c: &mut Ctx, v: impl Rooted, fd: i32) -> Result<(), Esc> {
    if crate::builtins::thread::schedulers_set() && sched_reads(c) && io_mut(c, v.v(c)).rpos >= io_mut(c, v.v(c)).rbuf.len() { return sched_fill(c, v); }
    if fd_ready(fd, sys::POLLIN) { return Ok(()); }   // fill reads it now
    if let Some(t) = io_timeout(c, v.v(c)) {
        let tv = io_timeout_value(c, v.v(c));
        if wait_one(c, v.v(c), fd, sys::POLLIN, Some(std::time::Instant::now() + t), tv)?.is_none() {
            let k = timeout_error_class(c);
            return err(c, k, "Blocking operation timed out!");
        }
        return check_open(c, v.v(c), false);
    }
    let s = crate::builtins::thread::scheduler_current(c);
    if s != NIL {
        // a non-blocking fiber: its scheduler's io_wait (rb_io_wait_readable), then the fill reads
        let tv = io_timeout_value(c, v.v(c));
        crate::builtins::thread::sched_io_wait(c, s, v.v(c), sys::POLLIN, tv)?;
        return check_open(c, v.v(c), false);
    }
    if fd == 0 { out_flush(); }
    let mut buf = SPARE.with(|s| std::mem::take(&mut *s.borrow_mut()));
    if buf.len() < 65536 { buf.resize(65536, 0); }
    // a non-blocking fd (a socket) is read first, as CRuby does: a listening socket never polls readable but fails at once
    let first = if sys::fcntl(fd, sys::F_GETFL, 0) & sys::O_NONBLOCK != 0 {
        let n = sys::read(fd, &mut buf);
        if n >= 0 { Some(Ok(n as usize)) } else { match sys::errno() { sys::EAGAIN | sys::EINTR => None, e => Some(Err(e)) } }
    } else { None };
    let (buf, r) = match first { Some(r) => (buf, r), None => crate::builtins::thread::read_op(c, fd, buf)? };
    let r = check_open(c, v.v(c), false).map(|_| {
        let io = io_mut(c, v.v(c));
        match r {
            Ok(n) => { if io.rpos >= io.rbuf.len() { io.rbuf.clear(); io.rpos = 0; } io.rbuf.extend_from_slice(&buf[..n]); }
            Err(e) => io.rerr = e,
        }
    });
    SPARE.with(|s| *s.borrow_mut() = buf);
    r
}
/// A non-blocking fiber's scheduler has io_read: a read that finds the buffer empty fills it through
/// io_read (rb_io_read_memory; readable_check_b and a fill that would block both reach coop_fill).
#[cold]
#[inline(never)]
fn sched_reads(c: &Ctx) -> bool {
    let s = crate::builtins::thread::scheduler_current(c);
    s != NIL && crate::builtins::thread::sched_has(c, s, "io_read")
}
/// Fill the read buffer through the scheduler's io_read(io, buffer, 0, 0); after a zero read the fill
/// finds the end itself, a negative result is the errno of the read.
#[cold]
fn sched_fill(c: &mut Ctx, v: impl Rooted) -> Result<(), Esc> {
    let cap = { let io = io_mut(c, v.v(c)); if io.rcap == 0 { io.rcap = if cv::need_readconv(io) { 128 * 1024 } else { 8192 }; } io.rcap as usize };
    let (n, bytes) = loop {
        let b = crate::builtins::io_buffer::new_locked(c, vec![0u8; cap], false)?;
        // the buffer is parked across the call; the scheduler is read again at each use
        let (r, bytes) = crate::args::rooted(c, b, |c, br| {
            let s = crate::builtins::thread::scheduler_current(c);
            let r = funcall(c, s, intern(b"io_read"), &[v.v(c), br.v(c), Value::fix(0), Value::fix(0)], std::ptr::null());
            Ok((r, crate::builtins::io_buffer::take_locked(c, br.v(c))))
        })?;
        let r = r?;
        check_open(c, v.v(c), false)?;
        let n = if r.is_fixnum() { r.as_fix() } else { 0 };
        // EAGAIN: wait in io_wait and ask io_read again (io_fillbuf's retry)
        if n != -sys::EAGAIN && n != -sys::EINTR { break (n, bytes); }
        let tv = io_timeout_value(c, v.v(c));
        let s = crate::builtins::thread::scheduler_current(c);
        crate::builtins::thread::sched_io_wait(c, s, v.v(c), sys::POLLIN, tv)?;
        check_open(c, v.v(c), false)?;
    };
    let io = io_mut(c, v.v(c));
    if n > 0 {
        if io.rpos >= io.rbuf.len() { io.rbuf.clear(); io.rpos = 0; }
        io.rbuf.extend_from_slice(&bytes[..(n as usize).min(bytes.len())]);
    } else if n < 0 { io.rerr = -n; }
    Ok(())
}
/// Write `io_v`'s buffered bytes through the scheduler's io_write(io, buffer, 0, 0) (rb_io_write_memory).
#[cold]
fn sched_flush(c: &mut Ctx, io_v: impl Rooted) -> Result<(), Esc> {
    loop {
        let b = { let io = io_mut(c, io_v.v(c)); if io.wbuf.is_empty() { return Ok(()); } io.wbuf.clone() };
        let buf = crate::builtins::io_buffer::new_locked(c, b, true)?;
        // the buffer is parked across the call; the scheduler is read again at each use
        let r = crate::args::rooted(c, buf, |c, br| {
            let s = crate::builtins::thread::scheduler_current(c);
            let r = funcall(c, s, intern(b"io_write"), &[io_v.v(c), br.v(c), Value::fix(0), Value::fix(0)], std::ptr::null());
            crate::builtins::io_buffer::take_locked(c, br.v(c));
            Ok(r)
        })?;
        let r = r?;
        check_open(c, io_v.v(c), true)?;
        let n = if r.is_fixnum() { r.as_fix() } else { 0 };
        if n == -sys::EAGAIN || n == -sys::EINTR {
            let tv = io_timeout_value(c, io_v.v(c));
            let s = crate::builtins::thread::scheduler_current(c);
            crate::builtins::thread::sched_io_wait(c, s, io_v.v(c), sys::POLLOUT, tv)?;
            check_open(c, io_v.v(c), true)?;
            continue;
        }
        let io = io_mut(c, io_v.v(c));
        if n < 0 { io.wbuf.clear(); return Err(raise_errno(c, -n, "")); }
        if n == 0 { return Ok(()); }
        io.wbuf.drain(..(n as usize).min(io.wbuf.len()));
    }
}
/// The scheduler that takes `io_v`'s writes (a non-blocking fiber's, with io_write), or nil.
#[cold]
#[inline(never)]
fn sched_writer(c: &Ctx, io_v: Value) -> Value {
    let s = crate::builtins::thread::scheduler_current(c);
    if s == NIL || !crate::builtins::thread::sched_has(c, s, "io_write") || rio(c, io_v).is_none_or(|io| out_fd(io) <= 2) { NIL } else { s }
}
pub(crate) fn discard_rbuf(io: &mut RIo) {
    // give unread bytes back to the kernel offset before writing / seeking
    let unread = (io.rbuf.len() - io.rpos) as i64;
    if unread > 0 && !io.data { sys::lseek(io.fd, -unread, 1); }
    if !io.data { io.rbuf.clear(); io.rpos = 0; }
}

/// Append to the stream (stdout / stderr go to the process buffers); Some(errno) on a failed flush.
// buffer_write's answer when the flush must let other threads run (coop_flush)
const FLUSH_COOP: i64 = -1;
fn buffer_write(io: &mut RIo, b: &[u8], coop: bool) -> Option<i64> {
    let fd = out_fd(io);
    if fd == 1 { out_write(b); return None; }
    if fd == 2 { return err_write_io(b); }
    if !io.rbuf.is_empty() { discard_rbuf(io); }
    io.wbuf.extend_from_slice(b);
    if io.wbuf.len() > 1 << 16 || io.sync || io.tty { return if coop { Some(FLUSH_COOP) } else { io_flush_one(io) }; }
    None
}
/// Flush with other threads running while the fd is not writable (a full pipe would block them all).
#[cold]
fn coop_flush(c: &mut Ctx, io_v: impl Rooted) -> Result<(), Esc> {
    if crate::builtins::thread::schedulers_set() {
        let s = sched_writer(c, io_v.v(c));
        if s != NIL { return sched_flush(c, io_v); }
    }
    loop {
        let fd = { let io = io_mut(c, io_v.v(c)); if io.wbuf.is_empty() { return Ok(()); } out_fd(io) };
        // POLLOUT on a pipe promises PIPE_BUF bytes, so a write of that much does not block
        let s = crate::builtins::thread::scheduler_current(c);
        if s != NIL && !fd_ready(fd, sys::POLLOUT) {
            let tv = io_timeout_value(c, io_v.v(c));
            crate::builtins::thread::sched_io_wait(c, s, io_v.v(c), sys::POLLOUT, tv)?;
            check_open(c, io_v.v(c), true)?;
            continue;
        }
        let w = if fd_ready(fd, sys::POLLOUT) {
            let io = io_mut(c, io_v.v(c));
            let n = io.wbuf.len().min(4096);
            let w = sys::write(fd, &io.wbuf[..n]);
            if w < 0 { Err(sys::errno()) } else { Ok(w as usize) }
        } else {
            // a WRITE blop: the engine writes once the fd is writable
            let chunk = { let io = io_mut(c, io_v.v(c)); io.wbuf[..io.wbuf.len().min(4096)].to_vec() };
            crate::builtins::thread::write_op(c, fd, chunk)?
        };
        check_open(c, io_v.v(c), true)?;
        let io = io_mut(c, io_v.v(c));
        match w {
            Ok(w) => { io.wbuf.drain(..w.min(io.wbuf.len())); }
            Err(e) if e == sys::EINTR || e == sys::EAGAIN => {}
            Err(e) => { io.wbuf.clear(); return Err(raise_errno(c, e, "")); }
        }
    }
}
fn writable(io: &RIo) -> bool { io.init && !io.closed && io.writable }
/// The error a write to `io_v` raises (not an open writable IO, or errno `e` of the flush).
#[cold]
fn write_err(c: &mut Ctx, io_v: Value, e: Option<i64>) -> Esc {
    if let Some(e) = e { return raise_errno(c, e, ""); }
    match check_open(c, io_v, true) { Err(x) => x, Ok(()) => raise_errno(c, 9, "") }
}
pub fn io_write_bytes(c: &mut Ctx, io_v: Value, b: &[u8]) -> Result<(), Esc> {
    // one payload lookup on the common path
    let coop = crate::builtins::thread::active(c);
    let e = match c.data_mut::<RIo>(io_v) { Some(io) if writable(io) => match buffer_write(io, b, coop) { None => return out_check(c), e => e }, _ => None };
    if e == Some(FLUSH_COOP) { return crate::args::rooted(c, io_v, |c, r| coop_flush(c, r)); }
    Err(write_err(c, io_v, e))
}
/// Whether writes to `io` are converted (NEED_WRITECONV).
#[inline]
fn wconv(io: &RIo) -> bool { io.wc_need }
/// The exception for a conversion step that stopped (the converter holds its last error).
#[cold]
fn conv_err(c: &mut Ctx, io_v: Value, e: CErr, write: bool) -> Esc {
    match e {
        CErr::Open(s, d, f) => crate::builtins::transcode::open_exc(c, s, d, f),
        CErr::Io(m) => io_error(c, m),
        CErr::Exc(_) | CErr::Block(_) => {
            let ec = rio(c, io_v).and_then(|io| if write { cv::writeconv(io) } else { cv::readconv(io) }).cloned();
            match ec.and_then(|ec| crate::builtins::transcode::econv_exception(c, &ec)) {
                Some(x) => raise_exc(c, x),
                None => io_error(c, "conversion error"),
            }
        }
    }
}
fn io_error(c: &mut Ctx, m: &str) -> Esc { match err::<()>(c, c.vm().c_io_error.get(), m) { Err(x) => x, Ok(()) => unreachable!() } }
/// The replace: option as rb_econv_open_opts / rb_str_encode take it.
fn rep_opts(c: &mut Ctx, io_v: Value) -> crate::builtins::transcode::Opts {
    let rep = rio(c, io_v).and_then(|io| io.ecrep.as_deref().cloned());
    let replace = rep.map(|(b, e)| { let s = c.str_new_enc(&b, crate::builtins::encoding::find_enc(e.as_bytes()).unwrap_or(ENC_BINARY)); obj_set_flags(s, FL_FROZEN); s });
    crate::builtins::transcode::Opts { replace, fallback: None }
}
/// `sv` converted for writing to `io_v` (do_writeconv); None: written as it is.
fn write_conv(c: &mut Ctx, io_v: impl Rooted, sv: impl Rooted) -> Result<Option<Vec<u8>>, Esc> {
    if !rio(c, io_v.v(c)).is_some_and(wconv) { return Ok(None); }
    write_conv_slow(c, io_v, sv)
}
#[cold]
fn write_conv_slow(c: &mut Ctx, io_v: impl Rooted, sv: impl Rooted) -> Result<Option<Vec<u8>>, Esc> {
    check_open(c, io_v.v(c), true)?;
    if let Err(e) = cv::make_writeconv(io_mut(c, io_v.v(c))) { return Err(conv_err(c, io_v.v(c), e, true)); }
    let se = c.str_enc(sv.v(c));
    let (common, pre, wc) = match cv::write_plan(io_mut(c, io_v.v(c)), se) {
        Ok(p) => p,
        Err(()) => return arg_err(c, format!("ASCII incompatible string written for text mode IO without encoding conversion: {}", crate::builtins::encoding::enc_name(se))),
    };
    let mut out = None;
    if let Some(dn) = common {
        let o = rep_opts(c, io_v.v(c));
        out = crate::builtins::transcode::str_encode(c, sv.v(c), dn, pre, &o)?;
    }
    if wc {
        let b = match out { Some(b) => b, None => c.str_bytes(sv.v(c)).to_vec() };
        out = match cv::writeconv_convert(io_mut(c, io_v.v(c)), &b) { Ok(v) => Some(v), Err(e) => return Err(conv_err(c, io_v.v(c), e, true)) };
    }
    Ok(out)
}
/// Write String `sv` without copying it out first; its byte count.
fn io_write_str(c: &mut Ctx, io_v: impl Rooted, sv: impl Rooted + crate::args::RawRead) -> Result<usize, Esc> {
    if let Some(b) = write_conv(c, io_v, sv)? { io_write_bytes(c, io_v.v(c), &b)?; return Ok(b.len()); }
    let coop = crate::builtins::thread::active(c);
    let e = match c.data_mut_and::<RIo>(io_v.v(c)) {
        Some((io, o)) if writable(io) => {
            let b = o.str_bytes(sv.raw()).unwrap_or(&[]);   // sv is a String, never the IO
            let n = b.len();
            match buffer_write(io, b, coop) { None => { out_check(c)?; return Ok(n) } Some(FLUSH_COOP) => Err(n), e => Ok(e) }
        }
        _ => Ok(None),
    };
    let e = match e { Ok(e) => e, Err(n) => { coop_flush(c, io_v)?; return Ok(n); } };
    Err(write_err(c, io_v.v(c), e))
}

pub(crate) fn fill(io: &mut RIo) -> bool {
    if io.rpos < io.rbuf.len() { return true; }
    if io.eof || io.data { return false; }
    if io.coop && !fd_ready(io.fd, sys::POLLIN) { io.wouldblock = true; return false; }
    io.rbuf.clear(); io.rpos = 0;
    if io.fd == 0 { out_flush(); }
    if io.rcap == 0 { io.rcap = if cv::need_readconv(io) { 128 * 1024 } else { 8192 }; }
    // 64 KiB, or CRuby's capacity after a read shorter than that (a pipe): the buffer is zeroed up to this size
    let want = if io.rfull { (io.rcap as usize).max(65536) } else { io.rcap as usize };
    io.rbuf.resize(want, 0);
    let n = match sys::read_fd(io.fd, &mut io.rbuf) { Ok(n) => n, Err(e) => { io.rerr = e; 0 } };
    io.rbuf.truncate(n);
    io.rfull = n >= io.rcap as usize;
    // pipes / ttys reach EOF only on a zero read; regular files may grow, so never latch eof
    n > 0
}
pub fn fd_ready(fd: i32, ev: i16) -> bool { let mut p = [sys::PollFd { fd, events: ev, revents: 0 }]; sys::poll(&mut p, 0) > 0 }
/// Give consumed bytes back to the read buffer (a read that would block is redone after the wait).
fn unread(io: &mut RIo, mut b: Vec<u8>) {
    if b.is_empty() { return; }
    b.extend_from_slice(&io.rbuf[io.rpos..]);
    io.rbuf = b; io.rpos = 0;
}
/// Run read op `f` on `v`; while other threads exist, a fill that would block undoes `f`
/// (it hands back what it consumed), waits for the fd with the others running, and runs `f` again.
/// `BYTES`: a byte-oriented read (refused while converted characters are pending).
fn coop_read<T, const BYTES: bool>(c: &mut Ctx, v: impl Rooted, mut f: impl FnMut(&mut RIo) -> (T, Vec<u8>)) -> Result<T, Esc> {
    loop {
        let coop = crate::builtins::thread::active(c) || io_timeout(c, v.v(c)).is_some();
        readable_check_b::<BYTES>(c, v)?;
        let io = io_mut(c, v.v(c));
        io.coop = coop; io.wouldblock = false;
        let (r, used) = f(io);
        io.coop = false;
        if !io.wouldblock { return Ok(r); }
        io.wouldblock = false;
        let fd = io.fd;
        // what `f` consumed is given back after the wait; a timeout drops it, as CRuby's read does
        coop_fill(c, v, fd)?;
        unread(io_mut(c, v.v(c)), used);
    }
}
fn find_sub(h: &[u8], n: &[u8]) -> Option<usize> { if n.len() == 1 { h.iter().position(|&b| b == n[0]) } else { h.windows(n.len()).position(|w| w == n) } }
fn read_line(io: &mut RIo, sep: Option<&[u8]>, limit: Option<usize>) -> Option<Vec<u8>> {
    let mut line = vec![];
    if limit == Some(0) { return Some(line); }
    let para = sep == Some(b"");
    let sp: Option<&[u8]> = if para { Some(b"\n\n") } else { sep };
    if para { while fill(io) && io.rbuf[io.rpos] == b'\n' { io.rpos += 1; } }
    loop {
        if !fill(io) { break; }
        let avail = &io.rbuf[io.rpos..];
        let mut take = avail.len();
        let mut done = false;
        if let Some(sp) = sp {
            // a match straddling the previous chunk, then one inside this one
            let back = (sp.len() - 1).min(line.len());
            let found = if back == 0 { None } else {
                let mut probe = line[line.len() - back..].to_vec(); probe.extend_from_slice(&avail[..(sp.len() - 1).min(avail.len())]);
                find_sub(&probe, sp).map(|p| p + sp.len() - back)
            };
            if let Some(t) = found.or_else(|| find_sub(avail, sp).map(|p| p + sp.len())) { take = t; done = true; }
        }
        if let Some(l) = limit { if line.len() + take >= l { take = l - line.len(); done = true; } }
        line.extend_from_slice(&avail[..take]);
        io.rpos += take;
        if done { break; }
    }
    if let Some(l) = limit {
        // do not split a multibyte character at the limit
        if line.len() == l && enc_of(io) == ENC_UTF8 {
            let mut k = 0;
            while k < 4 && std::str::from_utf8(&line).is_err_and(|e| e.error_len().is_none()) && fill(io) { line.push(io.rbuf[io.rpos]); io.rpos += 1; k += 1; }
        }
    }
    if para { while fill(io) && io.rbuf[io.rpos] == b'\n' { io.rpos += 1; } }
    if line.is_empty() { None } else { Some(line) }
}
fn read_all(io: &mut RIo) -> Vec<u8> {
    let mut v = vec![];
    while fill(io) { v.extend_from_slice(&io.rbuf[io.rpos..]); io.rpos = io.rbuf.len(); }
    v
}
/// io_read_encoding.
fn enc_of(io: &RIo) -> u8 { io.enc.unwrap_or_else(crate::builtins::encoding::default_external) }

cfa!(io_write, |c, a, _b| {
    crate::builtins::thread::blocking_point(c)?;
    if a.len() > 1 && !rio(c, a.recv().v(c)).is_some_and(wconv) {
        let mut out = vec![];
        for i in 0..a.len() { let sv = crate::rt::srb_tostr(c, a.arg(i).v(c))?; out.extend_from_slice(c.str_bytes(sv)); }
        io_write_bytes(c, a.recv().v(c), &out)?;
        return Ok(Value::fix(out.len() as i64));
    }
    // io_write: an empty String is not written (the stream is not checked); io_writev checks it first
    if a.is_empty() { check_open(c, a.recv().v(c), true)?; return Ok(Value::fix(0)); }
    let mut n = 0;
    for i in 0..a.len() {
        let sv = crate::rt::srb_tostr(c, a.arg(i).v(c))?;
        if c.str_bytes(sv).is_empty() && a.len() == 1 { return Ok(Value::fix(0)); }
        n += crate::args::rooted(c, sv, |c, svr| io_write_str(c, a.recv(), svr))?;
    }
    Ok(Value::fix(n as i64))
});

// ---- output through an overridden #write (rb_io_write / rb_io_writev) ----
// Until a method named write / puts / putc is defined on an IO class, a singleton of an IO or a module,
// output skips the method lookup.
static OUT_REDEF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[inline(always)]
pub fn out_redef() -> bool { OUT_REDEF.load(std::sync::atomic::Ordering::Relaxed) }
#[cold]
pub fn note_out_method(c: &Ctx, klass: Value) {
    let io = c.vm().c_io.get();
    if c.class(klass).is_module || klass == io || ancestors(c, klass).contains(&io) {
        OUT_REDEF.store(true, std::sync::atomic::Ordering::Relaxed);
        STDOUT_CONV.fetch_or(2, std::sync::atomic::Ordering::Relaxed);
    }
}
/// !rb_method_basic_definition_p(CLASS_OF(io), id_write): output must call `io.write`.
#[inline(always)]
pub fn dyn_write(c: &Ctx, io: Value) -> bool { out_redef() && dyn_write_slow(c, io) }
#[cold]
#[inline(never)]
fn dyn_write_slow(c: &Ctx, io: Value) -> bool {
    !matches!(c.method_entry(class_of(io), intern(b"write")), Some(me) if std::ptr::eq(me, c.vm().ids.io_write.get()))
}
/// rb_io_writev: `io.write(*a)`, or one call per argument to a #write that takes exactly one.
pub fn writev_dyn(c: &mut Ctx, io: Value, a: &[Value]) -> Result<(), Esc> {
    let w = intern(b"write");
    // the stream and the pieces (a Rust array of the caller's) parked: the warning and each #write may collect
    c.park(1 + a.len(), |c, q| {
        q.set(0, io);
        for (i, &x) in a.iter().enumerate() { q.set(1 + i, x); }
        if a.len() > 1 {
            let me = lookup_method(c, class_of(q.get(0)), w);
            if !me.is_null() && crate::builtins::proc::method_arity(c, me) == 1 {
                if q.get(0) != c.vm().stderr.get() && c.vm().verbose.get().truthy() {
                    let k = class_of(q.get(0));
                    let who = if c.class(k).is_singleton { inspect_str(c, q.get(0))? + "." } else { crate::vm::class_path(c, k) + "#" };
                    gvar_warn(c, &format!("{}write is outdated interface which accepts just one argument", who), true)?;
                }
                for i in 0..a.len() { funcall(c, q.get(0), w, &[q.get(1 + i)], std::ptr::null())?; }
                return Ok(());
            }
        }
        let all: Vec<Value> = (0..a.len()).map(|i| q.get(1 + i)).collect();
        funcall(c, q.get(0), w, &all, std::ptr::null())?;
        Ok(())
    })
}
/// rb_io_puts with a dispatched #write.
#[inline(never)]
pub fn puts_dyn(c: &mut Ctx, io: Value, a: &[Value]) -> Result<(), Esc> {
    // io parked while the newline is allocated
    if a.is_empty() { return c.park(1, |c, q| { q.set(0, io); let rs = c.str_new_enc(b"\n", ENC_ASCII); writev_dyn(c, q.get(0), &[rs]) }); }
    // the stream, the objects (the caller's Rust array) and the current Array parked: each step may collect
    let n = a.len();
    c.park(n + 2, |c, q| {
        q.set(0, io);
        for (i, &x) in a.iter().enumerate() { q.set(1 + i, x); }
        for k in 0..n {
            let x = q.get(1 + k);
            let line = if is_string(x) { x } else {
                if let Some(ary) = crate::array::check_array(c, x)? {
                    q.set(n + 1, ary);
                    if !rec_enter(c, q.get(n + 1), s::puts)? { let l = c.str_new(b"[...]"); puts_dyn(c, q.get(0), &[l])?; continue; }
                    // each element on its own (io_puts_ary): an empty Array writes nothing
                    let mut i = 0;
                    let r = loop { if i >= c.ary_len(q.get(n + 1)) { break Ok(()); } let e = c.ary_get(q.get(n + 1), i); if let Err(e) = puts_dyn(c, q.get(0), &[e]) { break Err(e); } i += 1; };
                    rec_leave(c, q.get(n + 1), s::puts);
                    r?; continue;
                }
                to_s_value(c, x)?
            };
            // slots (parks under feature precise): the line (to_s may have made it), the newline
            result_slot(c, |c, s0| result_slot(c, |c, s1| {
                s0.set(line);
                let rs = c.str_new_enc(b"\n", ENC_ASCII);
                s1.set(rs);
                let (line, rs) = (kept(s0, line), kept(s1, rs));
                if c.str_bytes(line).is_empty() { writev_dyn(c, q.get(0), &[rs]) }
                else if ends_with_newline(c.str_bytes(line), c.str_enc(line)) { writev_dyn(c, q.get(0), &[line]) }
                else { writev_dyn(c, q.get(0), &[line, rs]) }
            }))?;
        }
        Ok(())
    })
}
/// rb_io_print with a dispatched #write: the objects go to #write as they are.
#[inline(never)]
pub fn print_dyn(c: &mut Ctx, io: Value, a: &[Value]) -> Result<(), Esc> {
    let last;
    let a = if a.is_empty() { last = [crate::builtins::svar::last_line(c)]; &last[..] } else { a };
    let n = a.len();
    // the stream and the objects parked (the warning and each #write may collect); $, and $\ are read where used
    c.park(n + 3, |c, q| {
        q.set(0, io);
        for (i, &x) in a.iter().enumerate() { q.set(1 + i, x); }
        q.set(n + 1, global_get("$,")); q.set(n + 2, global_get("$\\"));
        if n > 1 && q.get(n + 1) != NIL { print_fs_warn(c)?; }
        let w = intern(b"write");
        for i in 0..n {
            if i > 0 && q.get(n + 1) != NIL { funcall(c, q.get(0), w, &[q.get(n + 1)], std::ptr::null())?; }
            funcall(c, q.get(0), w, &[q.get(1 + i)], std::ptr::null())?;
        }
        if q.get(n + 2) != NIL { funcall(c, q.get(0), w, &[q.get(n + 2)], std::ptr::null())?; }
        Ok(())
    })
}
#[cold]
fn print_fs_warn(c: &mut Ctx) -> Result<(), Esc> { crate::builtins::kernel::warn_deprecated(c, "$, is set to non-nil value") }

cfa!(io_puts, |c, a, _b| {
    crate::builtins::thread::blocking_point(c)?;
    if out_redef() && dyn_write_slow(c, a.recv().v(c)) { puts_dyn(c, a.recv().v(c), &a.vals(c))?; return Ok(NIL); }
    if rio(c, a.recv().v(c)).is_some_and(wconv) {
        // each line and its newline are converted on their own (rb_io_puts -> rb_io_writev)
        for i in 0..a.len() { puts_conv(c, a.recv(), a.arg(i))?; }
        if a.is_empty() { let rs = c.str_new_enc(b"\n", ENC_ASCII); crate::args::rooted(c, rs, |c, r| io_write_str(c, a.recv(), r))?; }
        return Ok(NIL);
    }
    let out = crate::builtins::kernel::puts_args(c, a)?; io_write_bytes(c, a.recv().v(c), &out)?; Ok(NIL)
});
fn puts_conv(c: &mut Ctx, slf: impl Rooted, x: impl Rooted) -> Result<(), Esc> {
    use crate::args::rooted;
    let line = if is_string(x.v(c)) { x.v(c) } else if is_array(x.v(c)) {
        if !rec_enter(c, x.v(c), s::puts)? { let l = c.str_new(b"[...]"); return rooted(c, l, |c, lr| puts_conv(c, slf, lr)); }
        let n = c.ary_len(x.v(c));
        for i in 0..n { let y = c.ary_get(x.v(c), i); let r = rooted(c, y, |c, yr| puts_conv(c, slf, yr)); if r.is_err() { rec_leave(c, x.v(c), s::puts); return r; } }
        rec_leave(c, x.v(c), s::puts);
        return Ok(());
    } else {
        if let Some(a) = crate::array::check_array(c, x.v(c))? { return rooted(c, a, |c, ar| puts_conv(c, slf, ar)); }
        to_s_value(c, x.v(c))?
    };
    rooted(c, line, |c, lr| {
        if !c.str_bytes(lr.v(c)).is_empty() { io_write_str(c, slf, lr)?; }
        if !ends_with_newline(c.str_bytes(lr.v(c)), c.str_enc(lr.v(c))) { let rs = c.str_new_enc(b"\n", ENC_ASCII); rooted(c, rs, |c, rr| io_write_str(c, slf, rr))?; }
        Ok(())
    })
}
/// $, or $\ has been set non-nil (IO#print looks them up only then)
pub static OUTPUT_SEPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
cfa!(io_print, |c, a, _b| {
    use crate::args::rooted;
    crate::builtins::thread::blocking_point(c)?;
    let seps = OUTPUT_SEPS.load(std::sync::atomic::Ordering::Relaxed);
    // $, and $\ (slots 0, 1) and $_ when no argument is given (2) are parked: srb_tostr may collect
    c.park(3, |c, q| {
        if seps { q.set(0, global_get("$,")); q.set(1, global_get("$\\")); } else { q.set(0, NIL); q.set(1, NIL); }
        q.set(2, if a.is_empty() { crate::builtins::svar::last_line(c) } else { NIL });
        let n = if a.is_empty() { 1 } else { a.len() };
        let arg = |c: &Ctx, i: usize| if a.is_empty() { q.get(2) } else { a.arg(i).v(c) };
        let recv = a.recv();
        if out_redef() && dyn_write_slow(c, recv.v(c)) { let all: Vec<Value> = (0..n).map(|i| arg(c, i)).collect(); print_dyn(c, recv.v(c), &all)?; return Ok(NIL); }
        if n > 1 && q.get(0) != NIL { print_fs_warn(c)?; }
        if q.get(0) == NIL && q.get(1) == NIL && !rio(c, recv.v(c)).is_some_and(wconv) {
            let mut out = vec![];
            for i in 0..n { let sv = crate::rt::srb_tostr(c, arg(c, i))?; out.extend_from_slice(c.str_bytes(sv)); }
            io_write_bytes(c, recv.v(c), &out)?; return Ok(NIL);
        }
        for i in 0..n {
            if i > 0 && q.get(0) != NIL { let f = crate::rt::srb_tostr(c, q.get(0))?; rooted(c, f, |c, fr| io_write_str(c, recv, fr))?; }
            let sv = crate::rt::srb_tostr(c, arg(c, i))?; rooted(c, sv, |c, svr| io_write_str(c, recv, svr))?;
        }
        if q.get(1) != NIL { let r = crate::rt::srb_tostr(c, q.get(1))?; rooted(c, r, |c, rr| io_write_str(c, recv, rr))?; }
        Ok(NIL)
    })
});
cfa!(io_ltlt, |c, a, b| {
    if out_redef() { return ltlt_slow(c, a.recv().v(c), &a.vals(c), b); }
    io_write(c, a.recv().v(c), &a.vals(c), b)?; Ok(a.recv().v(c))
});
cfa!(#[cold] #[inline(never)] ltlt_slow, |c, a, b| {
    if dyn_write_slow(c, a.recv().v(c)) { write_dyn(c, a.recv().v(c), a.arg(0).v(c))?; } else { io_write(c, a.recv().v(c), &a.vals(c), b)?; }
    Ok(a.recv().v(c))
});
/// rb_io_write: `io.write(x)`.
#[cold]
#[inline(never)]
fn write_dyn(c: &mut Ctx, io: Value, x: Value) -> Result<(), Esc> { funcall(c, io, intern(b"write"), &[x], std::ptr::null()).map(|_| ()) }
cfa!(io_printf, |c, a, _b| {
    if a.is_empty() { return Ok(NIL); }
    let s2 = crate::builtins::sprintf::format(c, a.arg(0).v(c), &a.from(1).vals(c))?;
    if out_redef() && dyn_write_slow(c, a.recv().v(c)) { write_dyn(c, a.recv().v(c), s2)?; return Ok(NIL); }
    crate::args::rooted(c, s2, |c, r| io_write_str(c, a.recv(), r))?; Ok(NIL)
});
cfa!(io_putc, |c, a, _b| {
    let ch = if is_string(a.arg(0).v(c)) {
        let (sb, e) = (c.str_bytes(a.arg(0).v(c)), c.str_enc(a.arg(0).v(c)));
        let l = if sb.is_empty() { 0 } else { enc_char_len(sb, 0, e).min(sb.len()) };
        let v = sb[..l].to_vec();
        c.str_new_like(a.arg(0).v(c), v)
    } else { let b = num_to_long(c, a.arg(0).v(c))? as u8; c.str_new_enc(&[b], ENC_BINARY) };
    funcall(c, a.recv().v(c), intern(b"write"), &[ch], std::ptr::null())?;
    Ok(a.arg(0).v(c))
});
cfa!(io_flush, |c, _a, _b| {
    get_io(c, _a.recv().v(c))?;
    if crate::builtins::thread::schedulers_set() {
        let s = sched_writer(c, _a.recv().v(c));
        if s != NIL { sched_flush(c, _a.recv())?; return Ok(_a.recv().v(c)); }
    }
    let io = get_io(c, _a.recv().v(c))?;
    if out_fd(io) == 1 { out_flush(); } else if let Some(e) = flush_keep(io) { return Err(raise_errno(c, e, "")); }
    Ok(_a.recv().v(c))
});
cfa!(io_fsync, |c, a, b| { io_flush(c, a.recv().v(c), &a.vals(c), b)?; let io = get_io(c, a.recv().v(c))?; sys::fsync(out_fd(io)); Ok(Value::fix(0)) });
cfa!(io_sync, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(Value::bool(io.sync || out_fd(io) == 2)) });
cfa!(io_set_sync, |c, a, _b| {
    let io = get_io(c, a.recv().v(c))?;
    io.sync = a.arg(0).raw().truthy();
    if out_fd(io) == 1 { STDOUT_SYNC.store(io.sync, std::sync::atomic::Ordering::Relaxed); if io.sync { out_flush(); } } else if io.sync { io_flush_one(io); }
    Ok(a.arg(0).v(c))
});

/// gets-style arguments: the separator (its bytes and encoding; `dflt`: it is $/), limit, chomp:.
struct LineArgs { sep: Option<Vec<u8>>, limit: Option<usize>, chomp: bool, senc: u8, dflt: bool }
/// For callers that hold only a Rust array: it is staged first (the parse below collects).
fn line_args(c: &mut Ctx, a: &[Value]) -> Result<LineArgs, Esc> {
    c.park(a.len(), |c, p| { for (i, &x) in a.iter().enumerate() { p.set(i, x); } line_args_s(c, p.slots(a.len())) })
}
fn line_args_s(c: &mut Ctx, a: &[crate::slots::Slot]) -> Result<LineArgs, Esc> {
    let mut sep: Option<Vec<u8>> = Some(b"\n".to_vec()); let mut chomp = false; let mut limit = None; let mut senc = ENC_ASCII; let mut dflt = false;
    let (np, has_kw) = { let v: Vec<Value> = a.iter().map(|x| x.get()).collect(); let (pos, kw) = kw_split(c, &v); (pos.len(), kw.is_some()) };
    if has_kw { if let Some(v) = crate::hash::hash_get_opt(c, a[np].get(), sym_value("chomp"))? { chomp = v.truthy(); } }
    if np > 2 { return argc_err(c, np, 0, 2); }
    let set_limit = |c: &mut Ctx, x: &crate::slots::Slot| -> Result<Option<usize>, Esc> { let n = num_to_long(c, x.get())?; Ok(if n < 0 { None } else { Some(n as usize) }) };
    match np {
        1 => {
            let x = &a[0];
            // prepare_getline_args: a String (to_str) is the separator, anything else the limit
            let sv = if x.get() == NIL || x.get().is_fixnum() { None } else { crate::builtins::env::check_str(c, x.get())? };
            if x.get() == NIL { sep = None; } else if let Some(sv) = sv { sep = Some(c.str_bytes(sv).to_vec()); senc = c.str_enc(sv); }
            else {
                limit = set_limit(c, x)?;
                let rs = global_get("$/"); dflt = true;
                if rs == NIL { sep = None; } else if is_string(rs) { sep = Some(c.str_bytes(rs).to_vec()); senc = c.str_enc(rs); }
            }
        }
        2 => { let x = &a[0]; if x.get() == NIL { sep = None; } else { let sv = expect_str(c, x.get())?; sep = Some(c.str_bytes(sv).to_vec()); senc = c.str_enc(sv); } if a[1].get() != NIL { limit = set_limit(c, &a[1])?; } }
        _ => { let rs = global_get("$/"); dflt = true; if rs == NIL { sep = None; } else if is_string(rs) { sep = Some(c.str_bytes(rs).to_vec()); senc = c.str_enc(rs); } }
    }
    Ok(LineArgs { sep, limit, chomp, senc, dflt })
}
/// How many positional arguments `a` has, and whether a keyword Hash follows them (it is then `a.arg(n)`).
fn kw_info(c: &mut Ctx, a: crate::args::Args<'_>) -> (usize, bool) { let v = a.vals(c); let (pos, kw) = kw_split(c, &v); (pos.len(), kw.is_some()) }
/// The tail of encoding_set for a String / Encoding `v1` (a slot).
fn encoding_set_str(c: &mut Ctx, v1: Option<&crate::slots::Slot>, opt: Option<&crate::slots::Slot>, base: u32) -> Result<(Encs, EcOpts), Esc> {
    let v = v1.map_or(NIL, |x| x.get());
    if is_string(v) && crate::builtins::encoding::ascii_compat(c.str_enc(v)) {
        let b = c.str_bytes(v).to_vec();
        let e = parse_mode_enc(c, &b)?.0;
        return Ok((e, prepare_ecopts(c, opt, base)?));
    }
    let e = find_encoding(c, v)?;
    Ok((ext_int_to_encs(e, IntEnc::Default, false), (base, None)))
}
/// Next line as bytes (lineno counted, chomped as asked).
fn gets_raw(io: &mut RIo, la: &LineArgs) -> Option<Vec<u8>> {
    let (sep, limit, chomp) = (&la.sep, &la.limit, &la.chomp);
    let mut l = read_line(io, sep.as_deref(), *limit)?;
    if io.wouldblock { unread(io, l); return None; }
    io.lineno += 1;
    if *chomp { if let Some(sp) = sep {
        if sp.is_empty() { while l.ends_with(b"\n") { l.pop(); } }
        else if l.ends_with(sp) { l.truncate(l.len() - sp.len()); if sp == b"\n" && l.ends_with(b"\r") { l.pop(); } }
    } }
    Some(l)
}
/// One line read from `slf` as a String (nil at EOF), and the stream's lineno after it.
fn gets_value(c: &mut Ctx, slf: impl Rooted, la: &LineArgs) -> Result<(Value, i64), Esc> {
    let (conv, enc) = match rio(c, slf.v(c)) { Some(io) => (cv::need_readconv(io), enc_of(io)), None => (false, ENC_UTF8) };
    let fixed;
    let la = match &la.sep { Some(s) if la.senc != enc && rs_mismatch(s, enc) => { fixed = rs_for(c, la, enc)?; &fixed } _ => la };
    if conv { return gets_src::<cv::Conv>(c, slf, la); }
    if la.limit.is_some() || la.sep.as_deref() != Some(b"\n") || !crate::builtins::encoding::ascii_compat(enc) { return gets_src::<cv::Raw>(c, slf, la); }
    let l = coop_read::<_, false>(c, slf, |io| (gets_raw(io, la), vec![]))?;
    let io = io_mut(c, slf.v(c));
    let (enc, lineno) = (enc_of(io), io.lineno);
    if io.rerr != 0 { return Err(fillbuf_err(c, slf.v(c))); }
    Ok((match l { Some(l) => c.str_from_vec_enc(l, enc), None => NIL }, lineno))
}
#[cold]
fn fillbuf_err(c: &mut Ctx, slf: Value) -> Esc {
    let io = io_mut(c, slf);
    let e = std::mem::take(&mut io.rerr); let (m, p) = (format!("io_fillbuf - fd:{} ", io.fd), PathArg(io.path.clone(), io.path_enc));
    raise_errno_at(c, e, &m, &p)
}
/// prepare_getline_args: a separator the read encoding `enc` cannot take as it is.
fn rs_mismatch(s: &[u8], enc: u8) -> bool { !is_ascii(s) || !s.is_empty() && !crate::builtins::encoding::ascii_compat(enc) }
#[cold]
fn rs_for(c: &mut Ctx, la: &LineArgs, enc: u8) -> Result<LineArgs, Esc> {
    use crate::builtins::encoding as en;
    if !la.dflt { return arg_err(c, format!("encoding mismatch: {} IO with {} RS", en::enc_name(enc), en::enc_name(la.senc))); }
    Ok(LineArgs { sep: Some(en::code_to_bytes(enc, 10).unwrap_or(vec![10])), limit: la.limit, chomp: la.chomp, senc: enc, dflt: true })
}
/// Run read step `f` on source `S`; a step that would block (other threads running) hands back
/// what it took, waits for the fd and runs again.  Other stops come back as they are.
fn src_run<S: cv::Src, T>(c: &mut Ctx, v: impl Rooted, mut f: impl FnMut(&mut RIo) -> Result<T, CErr>) -> Result<Result<T, CErr>, Esc> {
    loop {
        let coop = crate::builtins::thread::active(c) || io_timeout(c, v.v(c)).is_some();
        let io = readable(c, v)?;
        io.coop = coop; io.wouldblock = false;
        let r = f(io);
        io.coop = false; io.wouldblock = false;
        match r {
            Err(CErr::Block(b)) => { let fd = io.fd; coop_fill(c, v, fd)?; S::unget(io_mut(c, v.v(c)), &b); }
            r => return Ok(r),
        }
    }
}
fn conv_run<T>(c: &mut Ctx, v: impl Rooted, f: impl FnMut(&mut RIo) -> Result<T, CErr>) -> Result<Result<T, CErr>, Esc> { src_run::<cv::Conv, T>(c, v, f) }
fn src_read<S: cv::Src, T>(c: &mut Ctx, v: impl Rooted, f: impl FnMut(&mut RIo) -> Result<T, CErr>) -> Result<T, Esc> {
    match src_run::<S, T>(c, v, f)? { Ok(x) => Ok(x), Err(e) => Err(conv_err(c, v.v(c), e, false)) }
}
fn conv_read<T>(c: &mut Ctx, v: impl Rooted, f: impl FnMut(&mut RIo) -> Result<T, CErr>) -> Result<T, Esc> { src_read::<cv::Conv, T>(c, v, f) }
/// A gets separator in the read encoding `enc` (rb_io_getline_0's rs handling).
fn conv_sep(c: &mut Ctx, sep: &[u8], senc: u8, enc: u8) -> Result<cv::Sep, Esc> {
    use crate::builtins::encoding as en;
    if sep.is_empty() { return Ok(cv::Sep::Para); }
    if en::min_len(enc) == 1 { return Ok(cv::Sep::Bytes(sep.to_vec())); }
    let rs = if senc == enc { sep.to_vec() } else { ev::convert_string(en::enc_name(senc), en::enc_name(enc), sep).unwrap_or_else(|| sep.to_vec()) };
    // the last character must be complete in `enc`
    let mut i = 0; let mut last = 0;
    while i < rs.len() { last = i; i += en::mbclen(enc, &rs, i); }
    match en::precise_len(enc, &rs, last) {
        None => arg_err(c, format!("invalid byte sequence in {}", en::enc_name(enc))),
        Some(n) if last + n != rs.len() => arg_err(c, "broken separator"),
        _ => Ok(cv::Sep::Bytes(rs)),
    }
}
/// rb_io_getline_0's general branch (with or without the read converter).
fn gets_src<S: cv::Src>(c: &mut Ctx, slf: impl Rooted, la: &LineArgs) -> Result<(Value, i64), Esc> {
    let (sep, limit, chomp, senc) = (&la.sep, &la.limit, &la.chomp, &la.senc);
    let enc = cv::read_enc(readable_nowait(c, slf.v(c))?);
    if *limit == Some(0) { return Ok((c.str_new_enc(b"", enc), io_mut(c, slf.v(c)).lineno)); }
    let rs = match sep { None => cv::Sep::None, Some(b) => conv_sep(c, b, *senc, enc)? };
    let all = sep.is_none() && limit.is_none();
    let r = src_read::<S, _>(c, slf, |io| if all { S::read_all(io).map(|v| if v.is_empty() { None } else { Some((v, false)) }) } else { cv::getline::<S>(io, &rs, *limit, *chomp) })?;
    let io = io_mut(c, slf.v(c));
    if let Some((_, false)) = r { io.lineno += 1; }
    let lineno = io.lineno;
    if io.rerr != 0 { return Err(fillbuf_err(c, slf.v(c))); }
    Ok((match r { Some((l, _)) => c.str_from_vec_enc(l, enc), None => NIL }, lineno))
}
cfa!(io_gets, |c, a, _b| {
    let la = line_args_s(c, a.slots())?;
    let (v, lineno) = gets_value(c, a.recv(), &la)?;
    if v != NIL { global_set("$.", Value::fix(lineno)); }
    // v is parked: set_last_line may collect
    crate::args::rooted(c, v, |c, r| { crate::builtins::svar::set_last_line(c, r.v(c)); Ok(r.v(c)) })
});
fn eof_err<T>(c: &mut Ctx) -> Result<T, Esc> { err(c, c.vm().c_eof_error.get(), "end of file reached") }
cfa!(io_readline, |c, a, b| {
    let v = io_gets(c, a.recv().v(c), &a.vals(c), b)?;
    if v == NIL { return eof_err(c); }
    Ok(v)
});
cfa!(io_each_line, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_line"), &a.vals(c), NIL); }
    each_line_impl(c, a.recv(), &a.vals(c), blk, false)
});
/// last_line: IO.foreach reads with rb_io_gets_internal, so $_ is each line and nil at the end.
fn each_line_impl(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk, last_line: bool) -> RV {
    let la = line_args(c, a)?;
    if la.limit == Some(0) { return arg_err(c, "invalid limit: 0 for each_line"); }
    loop {
        let (l, lineno) = gets_value(c, slf, &la)?;
        // l is parked: set_last_line and the block may collect
        let more = crate::args::rooted(c, l, |c, lr| {
            if last_line { crate::builtins::svar::set_last_line(c, lr.v(c)); }
            if lr.v(c) == NIL { return Ok(false); }
            global_set("$.", Value::fix(lineno));
            yield1(c, blk, lr.v(c))?;
            Ok(true)
        })?;
        if !more { break; }
    }
    Ok(slf.v(c))
}
cfa!(io_readlines, |c, a, _b| {
    let la = line_args_s(c, a.slots())?;
    if la.limit == Some(0) { return arg_err(c, "invalid limit: 0 for readlines"); }
    crate::gc::result_slot(c, |c, s| {
        let out = c.ary_new();
        s.set(out);
        loop { let (l, _) = gets_value(c, a.recv(), &la)?; if l == NIL { break; } c.ary_push(crate::gc::kept(s, out), l); }
        Ok(crate::gc::kept(s, out))
    })
});
/// Store `v` into the caller's buffer string (read(n, buf) forms).
/// An outbuf is emptied when a read returns nil at EOF.
fn clear_outbuf(c: &mut Ctx, buf: Option<Value>) -> Result<(), Esc> {
    if let Some(b) = buf { if b != NIL { let b = expect_str(c, b)?; check_frozen(c, b)?; c.rstring_mut(b).b.clear(); } }
    Ok(())
}
pub fn into_outbuf(c: &mut Ctx, buf: Option<Value>, v: Vec<u8>, enc: u8) -> RV {
    match buf {
        Some(b) if b != NIL => { let b = expect_str(c, b)?; check_frozen(c, b)?; c.rstring_mut(b).set_bytes(v.into()); Ok(b) }
        _ => Ok(c.str_from_vec_enc(v, enc)),
    }
}
cfa!(io_read, |c, a, _b| {
    a.check_argc(c, 0, 2)?;
    // the length is converted before the stream is looked at (CRuby's order; to_int may run Ruby code)
    let n = match a.get(0) { Some(n) if n.v(c) != NIL => { let n = num_to_long(c, n.v(c))?; if n < 0 { return arg_err(c, format!("negative length {} given", n)); } Some(n as usize) } _ => None };
    if n == Some(0) { byte_readable(c, a.recv().v(c))?; return into_outbuf(c, a.get(1).map(|x| x.v(c)), vec![], ENC_BINARY); }
    if let Some(n) = n {
        let v = coop_read::<_, true>(c, a.recv(), |io| {
            let mut v = vec![];
            // io_bufread: with nothing buffered the bytes are read straight into the result
            if io.rpos >= io.rbuf.len() && !io.data && !io.eof {
                if io.fd == 0 { out_flush(); }
                while v.len() < n {
                    if io.coop && !fd_ready(io.fd, sys::POLLIN) { io.wouldblock = true; break; }
                    let k = v.len();
                    v.resize(n.min(k + (1 << 24)), 0);   // a huge n is read in chunks, not allocated up front
                    match sys::read_fd(io.fd, &mut v[k..]) { Ok(0) => { v.truncate(k); break; } Ok(r) => v.truncate(k + r), Err(e) => { io.rerr = e; v.truncate(k); break; } }
                }
                return if io.wouldblock { (vec![], v) } else { (v, vec![]) };
            }
            while v.len() < n && fill(io) { let take = (n - v.len()).min(io.rbuf.len() - io.rpos); v.extend_from_slice(&io.rbuf[io.rpos..io.rpos + take]); io.rpos += take; }
            if io.wouldblock { (vec![], v) } else { (v, vec![]) }
        })?;
        if v.is_empty() && n > 0 {
            let io = io_mut(c, a.recv().v(c));
            if io.rerr != 0 { let e = std::mem::take(&mut io.rerr); let p = io.path.clone(); return Err(raise_errno_at(c, e, "io_fread - ", &p)); }
            if let Some(b) = a.get(1) { if b.v(c) != NIL { let b = expect_str(c, b.v(c))?; check_frozen(c, b)?; c.rstring_mut(b).b.clear(); } }
            return Ok(NIL);
        }
        return into_outbuf(c, a.get(1).map(|x| x.v(c)), v, ENC_BINARY);
    }
    let v = coop_read::<_, false>(c, a.recv(), |io| {
        if cv::need_readconv(io) { return (None, vec![]); }
        let v = read_all(io);
        if io.wouldblock { (Some(vec![]), v) } else { (Some(v), vec![]) }
    })?;
    let Some(v) = v else { return read_all_conv(c, a.recv(), a.get(1)) };
    let io = io_mut(c, a.recv().v(c));
    if io.rerr != 0 { let e = std::mem::take(&mut io.rerr); let p = io.path.clone(); return Err(raise_errno_at(c, e, "io_fread - ", &p)); }
    let enc = enc_of(io);
    let sv = c.str_from_vec_enc(v, enc);
    match a.get(1) {
        // sv is parked: expect_str may collect
        Some(b) if b.v(c) != NIL => crate::args::rooted(c, sv, |c, svr| {
            let b = expect_str(c, b.v(c))?; check_frozen(c, b)?;
            let (nb, ne) = (c.str_bytes(svr.v(c)).to_vec(), c.str_enc(svr.v(c)));
            let r = c.rstring_mut(b); r.set_bytes(nb.into()); r.set_enc(ne); Ok(b)
        }),
        _ => Ok(sv),
    }
});
/// read_all with NEED_READCONV; what was converted before an error is left in the outbuf.
fn read_all_conv(c: &mut Ctx, slf: impl Rooted, buf: Option<crate::args::Arg<'_>>) -> RV {
    let r = conv_run(c, slf, cv::read_all)?;
    let enc = cv::read_enc(rio(c, slf.v(c)).expect("an IO"));
    let (v, e) = match r { Ok(v) => (v, None), Err(CErr::Exc(v)) => (v, Some(CErr::Exc(vec![]))), Err(e) => (vec![], Some(e)) };
    if rio(c, slf.v(c)).is_some_and(|io| io.rerr != 0) { let io = io_mut(c, slf.v(c)); let e = std::mem::take(&mut io.rerr); let p = io.path.clone(); return Err(raise_errno_at(c, e, "io_fread - ", &p)); }
    let out = match buf {
        Some(b) if b.v(c) != NIL => { let b = expect_str(c, b.v(c))?; check_frozen(c, b)?; let r = c.rstring_mut(b); r.set_bytes(v.into()); r.set_enc(enc); b }
        _ => c.str_from_vec_enc(v, enc),
    };
    match e { None => Ok(out), Some(e) => Err(conv_err(c, slf.v(c), e, false)) }
}
/// rb_io_check_byte_readable: no converted characters may be pending.
/// byte_readable's check when converted characters are pending (the open / readable checks follow).
#[inline]
fn no_char_pending(c: &mut Ctx, v: Value) -> Result<(), Esc> { if rio(c, v).is_some_and(cv::char_pending) { byte_readable(c, v) } else { Ok(()) } }
fn byte_readable(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    let io = readable_nowait(c, v)?;
    if cv::char_pending(io) { return Err(io_error(c, BYTE_READ_MSG)); }
    Ok(())
}
cfa!(io_readpartial, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, format!("negative length {} given", n)); }
    let io = readable_bytes(c, a.recv())?;
    if n == 0 { return into_outbuf(c, a.get(1).map(|x| x.v(c)), vec![], ENC_BINARY); }
    check_read_len(c, n as usize)?;
    let io = readable_bytes(c, a.recv())?;
    if let Some(r) = read_unbuffered(io, n as usize) {
        return match r { Ok(v) if v.is_empty() => { clear_outbuf(c, a.get(1).map(|x| x.v(c)))?; eof_err(c) } Ok(v) => into_outbuf(c, a.get(1).map(|x| x.v(c)), v, ENC_BINARY), Err(e) => Err(raise_errno(c, e, "")) };
    }
    if !fill(io) { clear_outbuf(c, a.get(1).map(|x| x.v(c)))?; return eof_err(c); }
    let take = (n as usize).min(io.rbuf.len() - io.rpos);
    let v = io.rbuf[io.rpos..io.rpos + take].to_vec(); io.rpos += take;
    into_outbuf(c, a.get(1).map(|x| x.v(c)), v, ENC_BINARY)
});
/// With nothing buffered, read up to n bytes straight from the fd (CRuby's io_getpartial; no 64 KiB fill).
fn read_unbuffered(io: &mut RIo, n: usize) -> Option<Result<Vec<u8>, i64>> {
    if io.rpos < io.rbuf.len() || io.data || io.eof { return None; }
    if io.fd == 0 { out_flush(); }
    let mut v = vec![0u8; n.min(1 << 24)];
    Some(sys::read_fd(io.fd, &mut v).map(|k| { v.truncate(k); v }))
}
fn wait_fd(fd: i32, ev: i16, ms: i32) -> bool { let mut p = [sys::PollFd { fd, events: ev, revents: 0 }]; sys::poll(&mut p, ms) > 0 }
fn exception_opt(c: &mut Ctx, kw: Option<Value>) -> Result<bool, Esc> {
    if let Some(l) = kw { if let Some(v) = crate::hash::hash_get_opt(c, l, sym_value("exception"))? {
        if v != TRUE && v != FALSE { let d = inspect_str(c, v)?; return arg_err(c, format!("expected true or false as exception: {}", d)); }
        return Ok(v == TRUE);
    } }
    Ok(true)
}
fn wait_error(c: &mut Ctx, name: &str, msg: &str) -> Esc {
    let k = const_get_at(c, c.vm().c_io.get(), intern(name.as_bytes())).unwrap();
    let e = make_exception(c, k, &format!("Resource temporarily unavailable - {}", msg));
    ivar_set_raw(c, e, s::errno, Value::fix(11));
    raise_exc(c, e)
}
cfa!(io_read_nonblock, |c, a, b| {
    let (np, has_kw) = kw_info(c, a);
    if np > 2 { return argc_err(c, np, 1, 2); }
    let exc = exception_opt(c, if has_kw { Some(a.arg(np).v(c)) } else { None })?;
    let n = if np > 0 { num_to_long(c, a.arg(0).v(c))? } else { return argc_err(c, 0, 1, 2) };
    if n < 0 { return arg_err(c, format!("negative length {} given", n)); }
    // no wait for other threads here: this read must not block
    check_open(c, a.recv().v(c), false)?;
    if !io_mut(c, a.recv().v(c)).readable { return err(c, c.vm().c_io_error.get(), "not opened for reading"); }
    if n == 0 { return into_outbuf(c, a.get(1).filter(|_| np > 1).map(|x| x.v(c)), vec![], ENC_BINARY); }
    check_read_len(c, n as usize)?;
    let io = io_mut(c, a.recv().v(c));
    if cv::char_pending(io) { return Err(io_error(c, BYTE_READ_MSG)); }
    if !io.wbuf.is_empty() { io_flush_one(io); }
    // rb_io_set_nonblock: the descriptor stays non-blocking
    if io.rpos >= io.rbuf.len() && !io.data { set_nonblock(io.fd, true); }
    if io.rpos >= io.rbuf.len() && !io.data && !wait_fd(io.fd, sys::POLLIN, 0) {
        if !exc { return Ok(sym_value("wait_readable")); }
        return Err(wait_error(c, "EAGAINWaitReadable", "read would block"));
    }
    {
        let io = io_mut(c, a.recv().v(c));
        if let Some(r) = read_unbuffered(io, n as usize) {
            return match r {
                Ok(v) if v.is_empty() => { clear_outbuf(c, a.get(1).filter(|_| np > 1).map(|x| x.v(c)))?; if !exc { Ok(NIL) } else { eof_err(c) } }
                Ok(v) => into_outbuf(c, a.get(1).filter(|_| np > 1).map(|x| x.v(c)), v, ENC_BINARY),
                Err(e) if e == sys::EAGAIN => if !exc { Ok(sym_value("wait_readable")) } else { Err(wait_error(c, "EAGAINWaitReadable", "read would block")) },
                Err(e) => Err(raise_errno(c, e, "")),
            };
        }
    }
    if !fill(io_mut(c, a.recv().v(c))) { if !exc { clear_outbuf(c, a.get(1).filter(|_| np > 1).map(|x| x.v(c)))?; return Ok(NIL); } return eof_err(c); }
    io_readpartial(c, a.recv().v(c), &a.first_n(np).vals(c), b)
});
cfa!(io_write_nonblock, |c, a, _b| {
    let (np, has_kw) = kw_info(c, a);
    if np != 1 { return argc_err(c, np, 1, 1); }
    let exc = exception_opt(c, if has_kw { Some(a.arg(np).v(c)) } else { None })?;
    let sv = crate::rt::srb_tostr(c, a.arg(0).v(c))?;
    check_open(c, a.recv().v(c), true)?;
    let io = io_mut(c, a.recv().v(c));
    io_flush_one(io);
    if !io.rbuf.is_empty() { discard_rbuf(io); }
    let fd = out_fd(io);
    if fd == 1 { out_flush(); }
    // the fd stays in non-blocking mode, as rb_io_set_nonblock leaves it
    let fl = sys::fcntl(fd, sys::F_GETFL, 0);
    if fl >= 0 && fl & sys::O_NONBLOCK == 0 { sys::fcntl(fd, sys::F_SETFL, fl | sys::O_NONBLOCK); }
    let n = sys::write(fd, c.str_bytes(sv));
    if n < 0 {
        let e = sys::errno();
        if e == sys::EAGAIN {
            if !exc { return Ok(sym_value("wait_writable")); }
            return Err(wait_error(c, "EAGAINWaitWritable", "write would block"));
        }
        return Err(raise_errno(c, e, ""));
    }
    Ok(Value::fix(n as i64))
});
/// A zeroed read buffer; a huge length is a NoMemoryError (CRuby's rb_str_new), not an allocation abort.
fn read_buf(c: &mut Ctx, n: usize) -> Result<Vec<u8>, Esc> {
    let mut v = Vec::new();
    if n >= i64::MAX as usize { return err(c, c.vm().c_no_memory_error.get(), "too large allocation size"); }
    if v.try_reserve_exact(n).is_err() { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    v.resize(n, 0);
    Ok(v)
}
/// For the readers that read at most a chunk: the length is only tried (rb_str_new(len) fails as the allocation does).
fn check_read_len(c: &mut Ctx, n: usize) -> Result<(), Esc> {
    if n >= i64::MAX as usize { return err(c, c.vm().c_no_memory_error.get(), "too large allocation size"); }
    if Vec::<u8>::new().try_reserve_exact(n).is_err() { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    Ok(())
}
cfa!(io_sysread, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, format!("negative length {} given", n)); }
    // io_setstrbuf: the buffer is checked first and kept as is for a zero length; it is parked (to_str may have made it)
    let buf = match a.get(1) { Some(b) if b.v(c) != NIL => { let b = expect_str(c, b.v(c))?; c.str_modify(b)?; Some(b) } _ => None };
    c.park(1, |c, q| {
        if let Some(b) = buf { q.set(0, b); }
        let bufv = || if buf.is_some() { Some(q.get(0)) } else { None };
        if n == 0 { return match bufv() { Some(b) => Ok(b), None => Ok(c.str_new_enc(b"", ENC_BINARY)) }; }
        no_char_pending(c, a.recv().v(c))?;
        let io = readable_nowait(c, a.recv().v(c))?;
        if io.rpos < io.rbuf.len() { return err(c, c.vm().c_io_error.get(), "sysread for buffered IO"); }
        let fd = io.fd;
        if crate::builtins::thread::active(c) { let tv = io_timeout_value(c, a.recv().v(c)); wait_one(c, a.recv().v(c), fd, sys::POLLIN, None, tv)?; check_open(c, a.recv().v(c), false)?; }
        let mut v = read_buf(c, n as usize)?;
        match sys::read_fd(fd, &mut v) {
            Ok(0) => { clear_outbuf(c, bufv())?; eof_err(c) }
            Ok(k) => { v.truncate(k); into_outbuf(c, bufv(), v, ENC_BINARY) }
            Err(e) => Err(raise_errno(c, e, "")),
        }
    })
});
cfa!(io_syswrite, |c, a, _b| {
    let sv = crate::rt::srb_tostr(c, a.arg(0).v(c))?;
    check_open(c, a.recv().v(c), true)?;
    // sv is parked: the warning below may collect
    crate::args::rooted(c, sv, |c, svr| {
        let io = io_mut(c, a.recv().v(c));
        let fd = out_fd(io);
        if fd == 1 { out_flush(); }
        // rb_io_check_writable gives unread bytes back; a pending write buffer stays (with a warning)
        if !io.rbuf.is_empty() { discard_rbuf(io); }
        if !io.wbuf.is_empty() { enc_warn(c, "syswrite for buffered IO")?; }
        // one write(2) on a non-blocking fd: the count may be short (rb_io_write_memory)
        if sys::fcntl(fd, sys::F_GETFL, 0) & sys::O_NONBLOCK != 0 {
            loop {
                let n = sys::write(fd, c.str_bytes(svr.v(c)));
                if n >= 0 { return Ok(Value::fix(n as i64)); }
                let e = sys::errno();
                if e != sys::EINTR { return Err(raise_errno(c, e, "")); }
            }
        }
        match sys::write_fd(fd, c.str_bytes(svr.v(c))) { Ok(()) => Ok(Value::fix(c.str_bytes(svr.v(c)).len() as i64)), Err(e) => Err(raise_errno(c, e, "")) }
    })
});
cfa!(io_pread, |c, a, _b| {
    a.check_argc(c, 2, 3)?;
    let n = num_to_long(c, a.arg(0).v(c))?; let off = num_to_long(c, a.arg(1).v(c))?;
    if n < 0 { return arg_err(c, "negative string size (or size too big)"); }
    let n = n as usize;
    let io = get_io(c, a.recv().v(c))?;
    if !io.readable { return err(c, c.vm().c_io_error.get(), "not opened for reading"); }
    // pending writes reach the file first; a zero-length read leaves the buffer alone
    io_flush_one(io);
    let fd = io.fd;
    if n == 0 { if let Some(b) = a.get(2) { return Ok(b.v(c)); } }
    let mut v = read_buf(c, n)?;
    let k = sys::pread(fd, &mut v, off);
    if k < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    if k == 0 && n > 0 { clear_outbuf(c, a.get(2).map(|x| x.v(c)))?; return eof_err(c); }
    v.truncate(k as usize);
    into_outbuf(c, a.get(2).map(|x| x.v(c)), v, ENC_BINARY)
});
cfa!(io_pwrite, |c, a, _b| {
    let sv = crate::rt::srb_tostr(c, a.arg(0).v(c))?; let off = num_to_long(c, a.arg(1).v(c))?;
    let io = get_io(c, a.recv().v(c))?;
    if !io.writable { return err(c, c.vm().c_io_error.get(), "not opened for writing"); }
    io_flush_one(io);
    let fd = out_fd(io);
    let k = sys::pwrite(fd, c.str_bytes(sv), off);
    if k < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    Ok(Value::fix(k as i64))
});
cfa!(io_getc, |c, _a, _b| {
    let io = readable(c, _a.recv())?;
    if cv::need_readconv(io) {
        let ch = conv_read(c, _a.recv(), cv::getc)?;
        let enc = cv::read_enc(io_mut(c, _a.recv().v(c)));
        return Ok(match ch { Some(v) => c.str_from_vec_enc(v, enc), None => NIL });
    }
    let enc = enc_of(io);
    if let Some(&b) = io.rbuf.get(io.rpos) {
        if b < 0x80 && crate::builtins::encoding::ascii_compat(enc) { io.rpos += 1; return Ok(c.str_new_enc(&[b], enc)); }
    }
    let mut carry = 0;
    let ch = if crate::builtins::thread::active(c) || io_timeout(c, _a.recv().v(c)).is_some() {
        src_read::<cv::Raw, _>(c, _a.recv(), |io| cv::getc_raw(io, &mut carry))?
    } else {
        // nothing else can run: a fill blocks in read(2) and never hands back
        match cv::getc_raw(readable(c, _a.recv())?, &mut carry) { Ok(ch) => ch, Err(e) => return Err(conv_err(c, _a.recv().v(c), e, false)) }
    };
    let enc = enc_of(io_mut(c, _a.recv().v(c)));
    Ok(match ch { Some(v) => c.str_from_vec_enc(v, enc), None => NIL })
});
cfa!(io_readchar, |c, a, b| { let v = io_getc(c, a.recv().v(c), &a.vals(c), b)?; if v == NIL { return eof_err(c); } Ok(v) });
cfa!(io_getbyte, |c, _a, _b| {
    let io = readable_bytes(c, _a.recv())?;
    if !fill(io) { return Ok(NIL); }
    io.rpos += 1;
    Ok(Value::fix(io.rbuf[io.rpos - 1] as i64))
});
cfa!(io_readbyte, |c, a, b| { let v = io_getbyte(c, a.recv().v(c), &a.vals(c), b)?; if v == NIL { return eof_err(c); } Ok(v) });
cfa!(io_each_byte, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_byte"), &a.vals(c), NIL); }
    loop { let v = io_getbyte(c, a.recv().v(c), &[], Blk::NONE)?; if v == NIL { break; } yield1(c, blk, v)?; }
    Ok(a.recv().v(c))
});
cfa!(io_each_char, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_char"), &a.vals(c), NIL); }
    loop { let v = io_getc(c, a.recv().v(c), &[], Blk::NONE)?; if v == NIL { break; } yield1(c, blk, v)?; }
    Ok(a.recv().v(c))
});
/// io_ungetbyte's capacity check (the buffer CRuby would have allocated).
fn unget_checked(c: &mut Ctx, v: Value, b: &[u8]) -> Result<(), Esc> {
    let io = io_mut(c, v);
    if !io.data {
        if io.rcap == 0 { io.rcap = b.len().max(if cv::need_readconv(io) { 128 * 1024 } else { 8192 }) as u32; }
        // what CRuby's buffer of rcap bytes would still hold (ours reads larger chunks of a file)
        let (cap, pend) = (io.rcap as usize, io.rbuf.len() - io.rpos.min(io.rbuf.len()));
        let held = if pend <= cap { pend } else if io.rpos == 0 { cap } else if io.rpos % cap == 0 { 0 } else { cap - io.rpos % cap };
        if cap < b.len() + held { return Err(io_error(c, "ungetbyte failed")); }
    }
    unget(io_mut(c, v), b);
    Ok(())
}
fn unget(io: &mut RIo, b: &[u8]) {
    if io.rpos >= b.len() && !io.data { io.rpos -= b.len(); let p = io.rpos; io.rbuf[p..p + b.len()].copy_from_slice(b); }
    else { let mut nb = b.to_vec(); nb.extend_from_slice(&io.rbuf[io.rpos..]); io.rbuf = nb; io.rpos = 0; }
}
cfa!(io_ungetc, |c, a, _b| {
    readable_nowait(c, a.recv().v(c))?;
    let b = if a.arg(0).v(c).is_fixnum() || is_bignum(a.arg(0).v(c)) {
        let enc = cv::read_enc(io_mut(c, a.recv().v(c)));
        uint_chr(c, a.arg(0).v(c), enc)?
    } else { let sv = expect_str(c, a.arg(0).v(c))?; c.str_bytes(sv).to_vec() };
    let io = io_mut(c, a.recv().v(c));
    if cv::need_readconv(io) { if let Err(e) = cv::ungetc(io, &b) { return Err(conv_err(c, a.recv().v(c), e, false)); } return Ok(NIL); }
    unget_checked(c, a.recv().v(c), &b)?;
    Ok(NIL)
});
/// rb_enc_uint_chr: the character with code `x` in `enc`.
fn uint_chr(c: &mut Ctx, x: Value, enc: u8) -> Result<Vec<u8>, Esc> {
    use crate::builtins::encoding as en;
    let i = if x.is_fixnum() { x.as_fix() } else { -1 };
    if !(0..=u32::MAX as i64).contains(&i) { let s = crate::builtins::kernel::inspect_str(c, x)?; return err(c, c.vm().c_range_error.get(), format!("{} out of char range", s)); }
    match crate::builtins::numeric_methods::enc_chr(enc, i as u64) {
        Ok(v) => Ok(v),
        Err(true) => err(c, c.vm().c_range_error.get(), format!("{} out of char range", i)),
        Err(false) => err(c, c.vm().c_range_error.get(), format!("invalid codepoint 0x{:X} in {}", i, en::enc_name(enc))),
    }
}
cfa!(io_ungetbyte, |c, a, _b| {
    no_char_pending(c, a.recv().v(c))?;
    if a.arg(0).v(c) == NIL { return Ok(NIL); }
    let b = if a.arg(0).v(c).is_fixnum() { vec![a.arg(0).v(c).as_fix() as u8] } else if is_integer(a.arg(0).v(c)) {
        let m = funcall(c, a.arg(0).v(c), intern(b"&"), &[Value::fix(255)], std::ptr::null())?; vec![m.as_fix() as u8]
    } else { let sv = expect_str(c, a.arg(0).v(c))?; c.str_bytes(sv).to_vec() };
    readable_nowait(c, a.recv().v(c))?;
    unget_checked(c, a.recv().v(c), &b)?;
    Ok(NIL)
});
cfa!(io_eof, |c, _a, _b| { let io = readable(c, _a.recv())?; Ok(Value::bool(!cv::char_pending(io) && !fill(io))) });

pub fn close_io(c: &mut Ctx, slf: Value) -> RV { crate::args::rooted(c, slf, |c, r| close_io_r(c, r)) }
fn close_io_r(c: &mut Ctx, slf: impl Rooted) -> RV {
    let Some(io) = rio_mut(c, slf.v(c)) else { return Ok(NIL) };
    if !io.init || io.closed { return Ok(NIL); }
    if io.conv.is_some() { return close_io_conv(c, slf.v(c)); }
    if out_fd(io) == 1 { out_flush(); }
    if crate::builtins::thread::schedulers_set() { return close_io_sched(c, slf); }
    let e = flush_keep(io);
    io.closed = true;
    let (fd, wfd) = (io.fd, io.wfd);
    if fd > 2 || wfd > 2 { cancel_waits(c, fd, wfd); let io = io_mut(c, slf.v(c)); close_fds(io); }
    let io = io_mut(c, slf.v(c));
    let pid = std::mem::take(&mut io.pid);
    if pid > 0 { crate::builtins::process::reap_child(c, pid)?; }
    if let Some(e) = e { return Err(raise_errno(c, e, "")); }
    Ok(NIL)
}
/// close_io while some thread has a Fiber scheduler: io_write for the flush, fiber_interrupt for fibers
/// waiting on the IO, io_close.
#[cold]
#[inline(never)]
fn close_io_sched(c: &mut Ctx, slf: impl Rooted) -> RV {
    let s = sched_writer(c, slf.v(c));
    let hooked = if s != NIL { sched_flush(c, slf) } else { Ok(()) };
    // the pending raise (esc_val) is parked for the rest of the close, which collects
    let failed_esc = c.esc;
    c.park(1, |c, q| {
    q.set(0, c.esc_val);
    let io = io_mut(c, slf.v(c));
    let e = io_flush_one(io);
    io.closed = true;
    let (fd, wfd) = (io.fd, io.wfd);
    if fd > 2 || wfd > 2 {
        cancel_waits(c, fd, wfd);
        crate::builtins::thread::io_close_interrupt(c, slf.v(c))?;
        // a non-blocking fiber's scheduler may close the descriptor itself (io_close)
        let s = crate::builtins::thread::scheduler_current(c);
        let done = s != NIL && fd > 2 && crate::builtins::thread::sched_hook(c, s, "io_close", &[Value::fix(fd as i64)])?.is_some_and(|r| r.truthy());
        let io = io_mut(c, slf.v(c));
        if done { io.fd = -1; }
        close_fds(io);
    }
    let io = io_mut(c, slf.v(c));
    let pid = std::mem::take(&mut io.pid);
    if pid > 0 { crate::builtins::process::reap_child(c, pid)?; }
    if hooked.is_err() { c.esc = failed_esc; c.esc_val = q.get(0); return hooked.map(|_| NIL); }
    if let Some(e) = e { return Err(raise_errno(c, e, "")); }
    Ok(NIL)
    })
}
/// close with converters: the writeconv's closing bytes go out first; its error is raised after the close.
#[cold]
fn close_io_conv(c: &mut Ctx, slf: Value) -> RV {
    // the stream and the converter's exception parked: the close collects
    c.park(2, |c, q| {
        q.set(0, slf);
        let x = finish_wconv(c, q.slot(0));
        io_mut(c, q.get(0)).conv = None;
        if let Some(xv) = x { q.set(1, xv); }
        let r = close_io(c, q.get(0));
        if x.is_some() { return Err(raise_exc(c, q.get(1))); }
        r
    })
}
/// finish_writeconv: the closing bytes go to the write buffer; the converter's error, if any.
fn finish_wconv(c: &mut Ctx, slf: impl Rooted) -> Option<Value> {
    let io = io_mut(c, slf.v(c));
    if cv::writeconv(io).is_none() { return None; }
    let r = cv::finish_writeconv(io);
    let x = match r {
        Ok(b) => { if !b.is_empty() { buffer_write(io, &b, false); } None }
        Err(()) => { let ec = cv::writeconv(io).cloned(); ec.and_then(|ec| crate::builtins::transcode::econv_exception(c, &ec)) }
    };
    // the exception is produced; close_writeconv does not collect
    cv::close_writeconv(io_mut(c, slf.v(c)));
    x
}
cfa!(io_close, |c, _a, _b| {
    if rio(c, _a.recv().v(c)).is_some_and(|io| !io.init) { return err(c, c.vm().c_io_error.get(), "uninitialized stream"); }
    close_io(c, _a.recv().v(c))
});
cfa!(io_close_write, |c, _a, _b| {
    let Some(io) = rio_mut(c, _a.recv().v(c)) else { return Ok(NIL) };
    if io.closed { return Ok(NIL); }
    // a duplex stream (popen) keeps wfd; its write side may already be gone
    if io.wfd == -1 && io.readable && !io.writable { return err(c, c.vm().c_io_error.get(), "closing non-duplex IO for writing"); }
    if !io.writable { return Ok(NIL); }
    if io.wfd >= 0 && io.wfd != io.fd {
        let wexc = if io.conv.is_some() { finish_wconv(c, _a.recv()) } else { None };
        // the converter's exception is parked across the close
        return c.park(1, |c, q| {
            if let Some(x) = wexc { q.set(0, x); }
            let io = io_mut(c, _a.recv().v(c));
            io_flush_one(io); let w = io.wfd; cancel_waits(c, -1, w); let io = io_mut(c, _a.recv().v(c)); sys::close(io.wfd); io.wfd = -2; io.writable = false; conv_note(io);
            if wexc.is_some() { return Err(raise_exc(c, q.get(0))); }
            Ok(NIL)
        });
    }
    if io.readable { return err(c, c.vm().c_io_error.get(), "closing non-duplex IO for writing"); }
    close_io(c, _a.recv().v(c))
});
cfa!(io_close_read, |c, _a, _b| {
    let Some(io) = rio_mut(c, _a.recv().v(c)) else { return Ok(NIL) };
    if io.closed { return Ok(NIL); }
    if io.wfd < 0 && io.writable && !io.readable { return err(c, c.vm().c_io_error.get(), "closing non-duplex IO for reading"); }
    if !io.readable { return Ok(NIL); }
    if io.wfd >= 0 && io.wfd != io.fd { let r = io.fd; cancel_waits(c, r, -1); let io = io_mut(c, _a.recv().v(c)); sys::close(io.fd); io.fd = io.wfd; io.readable = false; return Ok(NIL); }
    if io.writable { return err(c, c.vm().c_io_error.get(), "closing non-duplex IO for reading"); }
    close_io(c, _a.recv().v(c))
});
cfa!(io_closed, |c, _a, _b| {
    let Some(io) = rio(c, _a.recv().v(c)) else { return Ok(FALSE) };
    if !io.init { return err(c, c.vm().c_io_error.get(), "uninitialized stream"); }
    Ok(Value::bool(io.closed))
});
cfa!(io_fileno, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(Value::fix(io.fd as i64)) });
cfa!(io_tty, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(Value::bool(sys::isatty(io.fd) == 1)) });
cfa!(io_path, |c, _a, _b| {
    let (p, e) = match rio(c, _a.recv().v(c)) { Some(i) if i.has_path => (i.path.clone(), i.path_enc), _ => return Ok(NIL) };
    Ok(c.str_new_enc(&p, e))
});
cfa!(io_binmode, |c, _a, _b| {
    let io = get_io(c, _a.recv().v(c))?;
    io.binmode = true; io.enc = Some(ENC_BINARY); io.enc2 = None; io.ecflags = 0; io.ecrep = None; io.textmode = false;
    cv::clear_codeconv(io);
    conv_note(io);
    Ok(_a.recv().v(c))
});
cfa!(io_binmode_p, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(Value::bool(io.binmode)) });
cfa!(io_inspect, |c, _a, _b| {
    let k = class_path(c, real_class_of(c, _a.recv().v(c)));
    let s = match rio(c, _a.recv().v(c)) {
        None => format!("#<{}>", k),
        // rb_any_to_s
        Some(i) if !i.init => crate::builtins::kernel::any_to_s_str(c, _a.recv().v(c)),
        Some(i) => {
            let named = i.has_path || !i.path.is_empty();
            if !named && i.closed { format!("#<{}:(closed)>", k) } else {
                let p = if named { lossy(&i.path) } else { format!("fd {}", i.fd) };
                format!("#<{}:{}{}>", k, p, if i.closed { " (closed)" } else { "" })
            }
        }
    };
    Ok(str_new_rb(c, &s))
});
cfa!(io_lineno, |c, _a, _b| { let io = readable_nowait(c, _a.recv().v(c))?; Ok(Value::fix(io.lineno)) });
cfa!(io_set_lineno, |c, a, _b| {
    let n = num_to_long(c, a.arg(0).v(c))?;
    if i32::try_from(n).is_err() { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'int'", n, if n < 0 { "small" } else { "big" })); }
    let io = readable_nowait(c, a.recv().v(c))?; io.lineno = n; Ok(a.arg(0).v(c))
});
// IO#advise: posix_fadvise; the advice is checked before the stream.
cfa!(io_advise, |c, a, _b| {
    a.check_argc(c, 1, 3)?;
    if !a.arg(0).v(c).is_sym() { return type_err(c, "advice must be a Symbol"); }
    let adv = match crate::symbol::sym_str(a.arg(0).v(c).as_sym()).as_str() { "normal" => 0, "random" => 1, "sequential" => 2, "willneed" => 3, "dontneed" => 4, "noreuse" => 5,
        _ => { let d = inspect_str(c, a.arg(0).v(c))?; return err(c, c.vm().c_not_impl_error.get(), format!("Unsupported advice: {}", d)); } };
    let fd = get_io(c, a.recv().v(c))?.fd;
    let off = match a.get(1) { Some(v) => num_to_long(c, v.v(c))?, None => 0 };
    let len = match a.get(2) { Some(v) => num_to_long(c, v.v(c))?, None => 0 };
    if sys::fadvise(fd, off, len, adv) < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    Ok(NIL)
});
fn do_seek(c: &mut Ctx, slf: Value, off: i64, whence: i32) -> Result<i64, Esc> { do_seek_at(c, slf, off, whence, "rb_io_seek - ") }
fn do_seek_at(c: &mut Ctx, slf: Value, off: i64, whence: i32, func: &str) -> Result<i64, Esc> {
    let io = get_io(c, slf)?;
    if io.data { io.rpos = match whence { 0 => off, 1 => io.rpos as i64 + off, _ => io.rbuf.len() as i64 + off }.clamp(0, io.rbuf.len() as i64) as usize; return Ok(io.rpos as i64); }
    io_flush_one(io);
    let off = if whence == 1 { off - (io.rbuf.len() - io.rpos) as i64 } else { off };
    if io.rpos < io.rbuf.len() { cv::clear_codeconv(io); }
    io.rbuf.clear(); io.rpos = 0; io.eof = false;
    let r = sys::lseek(io.fd, off, whence);
    if r < 0 { let (e, p) = (sys::errno(), PathArg(io.path.clone(), io.path_enc)); return Err(raise_errno_at(c, e, func, &p)); }
    Ok(r)
}
fn whence_arg(c: &mut Ctx, v: Option<crate::args::Arg<'_>>) -> Result<i32, Esc> {
    Ok(match v { None => 0, Some(w) if w.v(c).is_sym() => match crate::symbol::sym_str(w.v(c).as_sym()).as_str() { "SET" => 0, "CUR" => 1, "END" => 2, "DATA" => 3, "HOLE" => 4, _ => num_to_long(c, w.v(c))? as i32 }, Some(w) => num_to_long(c, w.v(c))? as i32 })
}
cfa!(io_rewind, |c, _a, _b| { do_seek(c, _a.recv().v(c), 0, 0)?; let io = get_io(c, _a.recv().v(c))?; io.lineno = 0; cv::clear_readconv(io); Ok(Value::fix(0)) });
cfa!(io_seek, |c, a, _b| { a.check_argc(c, 1, 2)?; let off = num_to_long(c, a.arg(0).v(c))?; let w = whence_arg(c, a.get(1))?; do_seek(c, a.recv().v(c), off, w)?; Ok(Value::fix(0)) });
cfa!(io_sysseek, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let w = whence_arg(c, a.get(1))?;
    let off = num_to_long(c, a.arg(0).v(c))?;
    let io = get_io(c, a.recv().v(c))?;
    if io.data { return Ok(Value::fix(do_seek(c, a.recv().v(c), off, w)?)); }
    if io.readable && (io.rpos < io.rbuf.len() || cv::char_pending(io)) { return err(c, c.vm().c_io_error.get(), "sysseek for buffered IO"); }
    let (fd, pending) = (io.fd, io.writable && !io.wbuf.is_empty());
    if pending { enc_warn(c, "sysseek for buffered IO")?; }
    let r = sys::lseek(fd, off, w);
    if r < 0 { let (e, p) = (sys::errno(), spath_of(c, a.recv().v(c))); return Err(raise_errno_at(c, e, "rb_io_sysseek - ", &p)); }
    Ok(Value::fix(r))
});
cfa!(io_set_pos, |c, a, _b| { let off = num_to_long(c, a.arg(0).v(c))?; do_seek_at(c, a.recv().v(c), off, 0, "rb_io_set_pos - ")?; Ok(a.arg(0).v(c)) });
cfa!(io_pos, |c, _a, _b| {
    let io = get_io(c, _a.recv().v(c))?;
    if io.data { return Ok(Value::fix(io.rpos as i64)); }
    io_flush_one(io);
    let r = sys::lseek(io.fd, 0, 1);
    if r < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    let unread = (io.rbuf.len() - io.rpos) as i64;
    // io_tell's io_unread: a read converter loses what it had converted
    if io.conv.is_some() && unread > 0 && sys::lseek(io.fd, -unread, 1) >= 0 { io.rbuf.clear(); io.rpos = 0; cv::clear_codeconv(io); }
    Ok(Value::fix(r - unread))
});
cfa!(io_pid, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(if io.pid > 0 { Value::fix(io.pid as i64) } else { NIL }) });
fn io_to_io(_c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(slf) }
cfa!(io_ext_enc, |c, _a, _b| {
    if rio(c, _a.recv().v(c)).is_none_or(|io| !io.init) { get_io(c, _a.recv().v(c))?; }
    let io = rio(c, _a.recv().v(c)).expect("an IO");
    let e = if io.enc2.is_some() { io.enc2 } else if io.writable { io.enc } else { Some(enc_of(io)) };
    Ok(match e { Some(e) => crate::builtins::encoding::encoding_value(c, e), None => NIL })
});
cfa!(io_int_enc, |c, _a, _b| {
    if rio(c, _a.recv().v(c)).is_none_or(|io| !io.init) { get_io(c, _a.recv().v(c))?; }
    let io = rio(c, _a.recv().v(c)).expect("an IO");
    Ok(if io.enc2.is_none() { NIL } else { crate::builtins::encoding::encoding_value(c, enc_of(io)) })
});
/// An IO's (encs.enc, encs.enc2): the read encoding (None: Encoding.default_external at the time)
/// and, when transcoding, the external one.
pub type Encs = (Option<u8>, Option<u8>);
/// An internal encoding argument: not given (Encoding.default_internal), none ("-"), or one.
#[derive(Clone, Copy, PartialEq)]
enum IntEnc { Default, No, Enc(u8) }
/// rb_io_ext_int_to_encs.
fn ext_int_to_encs(ext: Option<u8>, int: IntEnc, by_bom: bool) -> Encs {
    use crate::builtins::encoding::{default_external, default_internal};
    let default_ext = ext.is_none();
    let ext = ext.unwrap_or_else(default_external);
    let int = if ext == ENC_BINARY { None } else { match int { IntEnc::Default => default_internal(), IntEnc::No => None, IntEnc::Enc(e) => Some(e) } };
    match int {
        Some(i) if by_bom || i != ext => (Some(i), Some(ext)),
        _ => (if default_ext && int != Some(ext) { None } else { Some(ext) }, None),
    }
}
/// parse_mode_enc: "ext[:int]" with "BOM|" and "-" (no transcoding); unknown names are ignored
/// with a warning.  Also whether the encoding is to be set by a BOM.
fn parse_mode_enc(c: &mut Ctx, s: &[u8]) -> Result<(Encs, bool), Esc> {
    use crate::builtins::encoding::find_enc;
    // read as a C string
    let s = &s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())];
    let (e, i) = match s.iter().rposition(|&x| x == b':') { Some(p) => (&s[..p], Some(&s[p + 1..])), None => (s, None) };
    let has_bom = e.len() > 4 && e[..4].eq_ignore_ascii_case(b"BOM|");
    let e = if has_bom { &e[4..] } else { e };
    let bom = has_bom && e.len() >= 4 && e[..4].eq_ignore_ascii_case(b"UTF-");
    if has_bom && !bom { enc_warn(c, &format!("BOM with non-UTF encoding {} is nonsense", lossy(&s[4..])))?; }
    let ext = find_enc(e);
    if ext.is_none() { enc_warn(c, &format!("Unsupported encoding {} ignored", lossy(e)))?; }
    let int = match i {
        None => IntEnc::Default,
        Some(b"-") => IntEnc::No,
        Some(i) => match find_enc(i) {
            None => { enc_warn(c, &format!("Unsupported encoding {} ignored", lossy(i)))?; IntEnc::Default }
            Some(x) if !bom && Some(x) == ext => IntEnc::No,
            Some(x) => IntEnc::Enc(x),
        },
    };
    Ok((ext_int_to_encs(ext, int, bom), bom))
}
/// rb_warn with the caller's location.
fn enc_warn(c: &mut Ctx, msg: &str) -> Result<(), Esc> {
    if c.vm().verbose.get() == NIL { return Ok(()); }
    let loc = backtrace_lines(c, 0).first().map(|l| l.split(":in ").next().unwrap_or("").to_string()).unwrap_or_default();
    crate::builtins::kernel::warning_write(c, format!("{}: warning: {}\n", loc, msg).as_bytes())
}
/// An internal_encoding: option or set_encoding's second argument ("-" is none).
fn int_enc_arg(c: &mut Ctx, v: Value) -> Result<IntEnc, Esc> {
    if is_string(v) && c.str_bytes(v) == b"-" { return Ok(IntEnc::No); }
    Ok(IntEnc::Enc(crate::builtins::encoding::to_enc(c, v)?))
}
/// rb_io_extract_encoding_option: encoding: / external_encoding: / internal_encoding:.
fn enc_options(c: &mut Ctx, h: &crate::slots::Slot) -> Result<Option<(Encs, bool)>, Esc> {
    let g = |c: &mut Ctx, k: &str| -> RV { Ok(crate::hash::hash_get_opt(c, h.get(), sym_value(k))?.unwrap_or(NIL)) };
    // encoding: / external_encoding: / internal_encoding: parked (slots 0..2): each lookup and conversion may collect
    c.park(3, |c, q| {
        q.set(0, g(c, "encoding")?); q.set(1, g(c, "external_encoding")?); q.set(2, g(c, "internal_encoding")?);
        let (enc, ext, int) = (q.slot(0), q.slot(1), q.slot(2));
        if ext.get() != NIL || int.get() != NIL {
            let e = if ext.get() != NIL { Some(crate::builtins::encoding::to_enc(c, ext.get())?) } else { None };
            let mut i = if int.get() != NIL { int_enc_arg(c, int.get())? } else { IntEnc::Default };
            if let (Some(e), IntEnc::Enc(x)) = (e, i) { if e == x { i = IntEnc::No; } }
            if enc.get() != NIL && c.vm().verbose.get() != NIL {
                let s = match crate::builtins::encoding::to_enc_opt(c, enc.get())? {
                    Ok(e) => crate::builtins::encoding::enc_name(e).to_string(),
                    Err(_) => { let sv = crate::rt::srb_tostr(c, enc.get())?; String::from_utf8_lossy(c.str_bytes(sv)).into_owned() }
                };
                enc_warn(c, &format!("Ignoring encoding parameter '{}': {}_encoding is used", s, if ext.get() == NIL { "internal" } else { "external" }))?;
            }
            return Ok(Some((ext_int_to_encs(e, i, false), false)));
        }
        if enc.get() == NIL { return Ok(None); }
        if is_string(enc.get()) { let b = c.str_bytes(enc.get()).to_vec(); return Ok(Some(parse_mode_enc(c, &b)?)); }
        let e = crate::builtins::encoding::to_enc(c, enc.get())?;
        Ok(Some((ext_int_to_encs(Some(e), IntEnc::Default, false), false)))
    })
}
/// ecflags and replace: of an options Hash (rb_econv_prepare_options).
fn prepare_ecopts(c: &mut Ctx, h: Option<&crate::slots::Slot>, ecflags: u32) -> Result<EcOpts, Esc> {
    let Some(h) = h else { return Ok((ecflags, None)) };
    let (f, o) = crate::builtins::transcode::prepare_options(c, h.get(), ecflags)?;
    Ok((f, o.replace.map(|r| Box::new((c.str_bytes(r).to_vec(), crate::builtins::encoding::enc_name(c.str_enc(r)))))))
}
type EcOpts = (u32, EcRep);
/// The replace: option (ecopts), boxed: most streams have none.
pub type EcRep = Option<Box<(Vec<u8>, &'static str)>>;
/// io_encoding_set: set_encoding(ext, int = nil, **opts) and IO.pipe's encodings.  The options count
/// only with two encodings or a "ext:int" String, as in CRuby; `base` is the stream's ecflags.
fn encoding_set(c: &mut Ctx, v1: Option<&crate::slots::Slot>, v2: Option<&crate::slots::Slot>, opt: Option<&crate::slots::Slot>, base: u32) -> Result<(Encs, EcOpts), Esc> {
    // None is nil; the arguments are read from their slots at each use
    let get = |s: Option<&crate::slots::Slot>| s.map_or(NIL, |x| x.get());
    if get(v2) != NIL {
        let mut enc2 = find_encoding(c, get(v1))?;
        let mut enc = if is_string(get(v2)) && c.str_bytes(get(v2)) == b"-" { std::mem::take(&mut enc2) } else { find_encoding(c, get(v2))? };
        if enc == enc2 { enc2 = None; }
        if enc2 == Some(ENC_BINARY) { enc = enc2; enc2 = None; }
        return Ok(((enc, enc2), prepare_ecopts(c, opt, base)?));
    }
    if get(v1) == NIL { return Ok((ext_int_to_encs(None, IntEnc::Default, false), (base, None))); }
    if !is_string(get(v1)) && !crate::builtins::encoding::is_encoding(c, get(v1)) && get(v1).is_heap() && respond_to(c, get(v1), s::to_str, true) {
        let sv = expect_str(c, get(v1))?;
        return crate::args::rooted(c, sv, |c, svr| encoding_set_str(c, Some(svr), opt, base));
    }
    encoding_set_str(c, v1, opt, base)
}
/// io.c's find_encoding: an Encoding or a name; an unknown name warns and is None.
fn find_encoding(c: &mut Ctx, v: Value) -> Result<Option<u8>, Esc> {
    use crate::builtins::encoding as en;
    if en::is_encoding(c, v) { return Ok(Some(en::to_enc(c, v)?)); }
    let sv = expect_str(c, v)?;
    if !en::ascii_compat(c.str_enc(sv)) { return arg_err(c, "invalid encoding name (non ASCII)"); }
    let b = c.str_bytes(sv).to_vec();
    if b.contains(&0) { return arg_err(c, "invalid encoding name (NUL byte)"); }
    match en::find_enc(&b) {
        Some(e) => Ok(Some(e)),
        None => { enc_warn(c, &format!("Unsupported encoding {} ignored", lossy(&b)))?; Ok(None) }
    }
}
/// Set a stream's encodings and conversion options; the converters are made again on next use.
fn set_encs(c: &mut Ctx, v: Value, e: Encs, eo: EcOpts) {
    if let Some(io) = rio_mut(c, v) {
        io.enc = e.0; io.enc2 = e.1; io.ecflags = eo.0; io.ecrep = eo.1;
        io.textmode = !io.binmode && eo.0 & ev::NEWLINE_DECORATOR_MASK != 0;
        cv::clear_codeconv(io); conv_note(io);
    }
}
// Kernel#puts / print / p write STDOUT's bytes directly unless it converts (bit 0) or an output method
// may be overridden (bit 1, out_redef)
pub static STDOUT_CONV: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// After a stream's encodings change: whether its writes convert (a duplex popen converts only what it reads).
pub fn conv_note(io: &mut RIo) {
    io.wc_need = cv::need_writeconv(io) && !(io.wfd >= 0 && io.wfd != io.fd);
    if out_fd(io) == 1 {
        use std::sync::atomic::Ordering::Relaxed;
        if io.wc_need { STDOUT_CONV.fetch_or(1, Relaxed); } else { STDOUT_CONV.fetch_and(!1, Relaxed); }
    }
}
cfa!(io_set_encoding, |c, a, _b| {
    check_open(c, a.recv().v(c), false)?;
    let (np, has_kw) = kw_info(c, a);
    if np == 0 || np > 2 { return argc_err(c, np, 1, 2); }
    let base = rio(c, a.recv().v(c)).map_or(0, |io| io.ecflags);
    let (e, eo) = encoding_set(c, a.slots().first(), a.slots().get(1).filter(|_| np > 1), if has_kw { a.slots().get(np) } else { None }, base)?;
    let (rd, bin) = rio(c, a.recv().v(c)).map(|io| (io.readable, io.binmode)).unwrap_or((false, false));
    validate_enc_binmode(c, rd, bin, Some(e))?;
    if bin && eo.0 & ev::NEWLINE_DECORATOR_MASK != 0 { return arg_err(c, "newline decorator with binary mode"); }
    set_encs(c, a.recv().v(c), e, eo);
    Ok(a.recv().v(c))
});
/// io_strip_bom: the encoding of a BOM at the read position (consumed), if any.
fn strip_bom(io: &mut RIo) -> Option<u8> {
    use crate::builtins::encoding::{ENC_UTF16BE, ENC_UTF16LE, ENC_UTF32BE, ENC_UTF32LE};
    if !fill(io) { return None; }
    while io.rbuf.len() - io.rpos < 4 && !io.data {
        let mut more = [0u8; 4];
        match sys::read_fd(io.fd, &mut more[..4 - (io.rbuf.len() - io.rpos)]) { Ok(n) if n > 0 => io.rbuf.extend_from_slice(&more[..n]), _ => break }
    }
    let b = &io.rbuf[io.rpos..];
    let (e, n) = if b.starts_with(&[0xef, 0xbb, 0xbf]) { (ENC_UTF8, 3) } else if b.starts_with(&[0xfe, 0xff]) { (ENC_UTF16BE, 2) }
        else if b.starts_with(&[0xff, 0xfe, 0, 0]) { (ENC_UTF32LE, 4) } else if b.starts_with(&[0xff, 0xfe]) { (ENC_UTF16LE, 2) }
        else if b.starts_with(&[0, 0, 0xfe, 0xff]) { (ENC_UTF32BE, 4) } else { return None };
    io.rpos += n;
    Some(e)
}
/// io_set_encoding_by_bom: the external encoding from a BOM (the internal one is kept).
fn set_encoding_by_bom(c: &mut Ctx, v: Value) -> Option<u8> {
    let io = io_mut(c, v);
    let found = strip_bom(io);
    match found {
        Some(e) => { let int = if io.enc2.is_some() { io.enc } else { None }; (io.enc, io.enc2) = match int { Some(i) if i != e => (Some(i), Some(e)), _ => (Some(e), None) }; }
        None => io.enc2 = None,
    }
    conv_note(io);
    found
}
cfa!(io_set_encoding_by_bom, |c, _a, _b| {
    let io = get_io(c, _a.recv().v(c))?;
    if !io.binmode { return arg_err(c, "ASCII incompatible encoding needs binmode"); }
    if io.enc2.is_some() { return arg_err(c, "encoding conversion is set"); }
    if let Some(e) = io.enc { if e != ENC_BINARY { return arg_err(c, format!("encoding is set to {} already", crate::builtins::encoding::enc_name(e))); } }
    Ok(match set_encoding_by_bom(c, _a.recv().v(c)) { Some(e) => crate::builtins::encoding::encoding_value(c, e), None => NIL })
});

cfa!(io_autoclose_p, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(Value::bool(io.autoclose)) });
cfa!(io_set_autoclose, |c, a, _b| { let io = get_io(c, a.recv().v(c))?; io.autoclose = a.arg(0).raw().truthy(); Ok(a.arg(0).v(c)) });
cfa!(io_cloexec_p, |c, _a, _b| { let io = get_io(c, _a.recv().v(c))?; Ok(Value::bool(sys::fcntl(io.fd, sys::F_GETFD, 0) & sys::FD_CLOEXEC != 0)) });
cfa!(io_set_cloexec, |c, a, _b| {
    let io = get_io(c, a.recv().v(c))?;
    for fd in [io.fd, io.wfd] { if fd >= 0 { let f = sys::fcntl(fd, sys::F_GETFD, 0); sys::fcntl(fd, sys::F_SETFD, if a.arg(0).v(c).truthy() { f | sys::FD_CLOEXEC } else { f & !sys::FD_CLOEXEC }); } }
    Ok(a.arg(0).v(c))
});
cfa!(io_fcntl, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let cmd = num_to_long(c, a.arg(0).v(c))? as i32; let arg = match a.get(1) { Some(v) if v.v(c).is_fixnum() => v.v(c).as_fix() as i32, _ => 0 };
    let io = get_io(c, a.recv().v(c))?;
    let r = sys::fcntl(io.fd, cmd, arg);
    if r < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    Ok(Value::fix(r as i64))
});
// IO#ioctl (rb_io_ctl / setup_narg): a String argument is the buffer, grown to the request's size plus a sentinel.
cfa!(io_ioctl, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let req = num_to_long(c, a.arg(0).v(c))? as u64;
    // the argument is read again at each use (to_str / to_int may collect)
    let argv = |c: &Ctx| a.get(1).map_or(NIL, |x| x.v(c));
    let sbuf = if !argv(c).truthy() || argv(c).is_fixnum() || argv(c) == TRUE { None } else { crate::builtins::env::check_str(c, argv(c))? };
    let narg = if !argv(c).truthy() { 0 } else if argv(c).is_fixnum() { argv(c).as_fix() } else if argv(c) == TRUE { 1 } else if sbuf.is_some() { 0 } else { num_to_long(c, argv(c))? };
    let mut buf = match sbuf {
        Some(s) => {
            c.str_modify(s)?;
            let len = if req & 0xFFFF_0000 == 0 { 256 } else { (((req >> 16) & 0x3FFF) as usize).max(256) };
            let mut b = c.str_bytes(s).to_vec();
            if b.len() < len + 1 { b.resize(len + 1, 0); }
            let n = b.len(); b[n - 1] = 17;
            Some(b)
        }
        None => None,
    };
    let fd = get_io(c, a.recv().v(c))?.fd;
    let r = match &mut buf { Some(b) => sys::ioctl_buf(fd, req, b), None => sys::ioctl_int(fd, req, narg) };
    if r < 0 { let (e, p) = (sys::errno(), spath_of(c, a.recv().v(c))); return Err(raise_errno_at(c, e, "finish_narg - ", &p)); }
    if let (Some(s), Some(mut b)) = (sbuf, buf) {
        let n = b.len();
        if b[n - 1] != 17 { return arg_err(c, "return value overflowed string"); }
        b[n - 1] = 0;
        c.rstring_mut(s).set_bytes(b.into());
    }
    Ok(Value::fix(r as i64))
});
// io/nonblock
fn set_nonblock(fd: i32, on: bool) -> bool {
    let fl = sys::fcntl(fd, sys::F_GETFL, 0);
    let was = fl & sys::O_NONBLOCK != 0;
    if fl >= 0 && was != on { sys::fcntl(fd, sys::F_SETFL, if on { fl | sys::O_NONBLOCK } else { fl & !sys::O_NONBLOCK }); }
    was
}
cfa!(io_nonblock_p, |c, _a, _b| {
    let io = get_io(c, _a.recv().v(c))?;
    let fl = sys::fcntl(out_fd(io), sys::F_GETFL, 0);
    if fl < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    Ok(Value::bool(fl & sys::O_NONBLOCK != 0))
});
cfa!(io_set_nonblock, |c, a, _b| { let io = get_io(c, a.recv().v(c))?; set_nonblock(out_fd(io), a.arg(0).v(c).truthy()); Ok(a.arg(0).v(c)) });
cfa!(io_nonblock, |c, a, b| {
    a.check_argc(c, 0, 1)?;
    if b.is_null() { return err(c, c.vm().c_local_jump_error.get(), "no block given"); }
    let on = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    let fd = out_fd(get_io(c, a.recv().v(c))?);
    let was = set_nonblock(fd, on);
    let r = yield_block(c, b, &[a.recv().v(c)]);
    if was != on { if let Some(io) = rio(c, a.recv().v(c)) { if !io.closed { set_nonblock(out_fd(io), was); } } }
    r
});
/// require "io/nonblock".
pub fn init_nonblock(c: &mut Ctx) {
    let io = c.vm().c_io.get();
    define_cfunc(c, io, "nonblock?", io_nonblock_p, 0); define_cfunc(c, io, "nonblock=", io_set_nonblock, 1); define_cfunc(c, io, "nonblock", io_nonblock, -1);
}
/// The deadline of an IO wait's timeout argument (nil: none).
pub fn wait_deadline(c: &mut Ctx, v: Option<&Value>) -> Result<Option<std::time::Instant>, Esc> {
    Ok(match v { Some(&t) if t != NIL && !is_hash(t) => {
        let f = crate::builtins::numeric_methods::to_f(c, t)?;
        Some(std::time::Instant::now() + std::time::Duration::from_secs_f64(if f.is_finite() { f.clamp(0.0, 1e9) } else { 1e9 }))
    } _ => None })
}
/// Wait for `events` on one fd through the scheduler (other threads run; signals are handled).
/// A non-blocking fiber with a Fiber scheduler calls its io_wait(`io`, events, `tv`) instead
/// (`tv`: the timeout as given; UNDEF: the time left to `deadline`).
pub fn wait_one(c: &mut Ctx, io: Value, fd: i32, events: i16, deadline: Option<std::time::Instant>, tv: Value) -> Result<Option<i16>, Esc> {
    out_flush();
    if io != NIL {
        let s = crate::builtins::thread::scheduler_current(c);
        if s != NIL {
            // the stream is parked across the float's allocation; the scheduler is read again after it
            return crate::args::rooted(c, io, |c, ior| {
                let tv = if tv != UNDEF { tv } else { match deadline { Some(d) => c.float_new(d.saturating_duration_since(std::time::Instant::now()).as_secs_f64()), None => NIL } };
                let s = crate::builtins::thread::scheduler_current(c);
                crate::builtins::thread::sched_io_wait(c, s, ior.v(c), events, tv)
            });
        }
    }
    let r = crate::builtins::thread::poll_wait(c, vec![sys::PollFd { fd, events, revents: 0 }], deadline)?;
    Ok(r.map(|p| p[0].revents))
}
cfa!(io_wait_readable, |c, a, _b| {
    let t0 = a.get(0).map(|x| x.v(c));
    let dl = wait_deadline(c, t0.as_ref())?;
    let io = readable_nowait(c, a.recv().v(c))?;
    if io.rpos < io.rbuf.len() { return Ok(a.recv().v(c)); }
    let fd = io.fd;
    let r = wait_one(c, a.recv().v(c), fd, sys::POLLIN, dl, a.get(0).map_or(NIL, |x| x.v(c)))?;
    check_open(c, a.recv().v(c), false)?;
    Ok(if r.is_some() { a.recv().v(c) } else { NIL })
});
cfa!(io_wait_priority, |c, a, _b| {
    let t0 = a.get(0).map(|x| x.v(c));
    let dl = wait_deadline(c, t0.as_ref())?;
    let fd = readable_nowait(c, a.recv().v(c))?.fd;
    let r = wait_one(c, a.recv().v(c), fd, sys::POLLPRI, dl, a.get(0).map_or(NIL, |x| x.v(c)))?;
    check_open(c, a.recv().v(c), false)?;
    Ok(if r.is_some() { a.recv().v(c) } else { NIL })
});
cfa!(io_wait_writable, |c, a, _b| {
    let t0 = a.get(0).map(|x| x.v(c));
    let dl = wait_deadline(c, t0.as_ref())?;
    let io = get_io(c, a.recv().v(c))?;
    let fd = out_fd(io);
    let r = wait_one(c, a.recv().v(c), fd, sys::POLLOUT, dl, a.get(0).map_or(NIL, |x| x.v(c)))?;
    check_open(c, a.recv().v(c), false)?;
    Ok(if r.is_some() { a.recv().v(c) } else { NIL })
});

// ---- opening --------------------------------------------------------------------------------

pub struct OpenMode { pub flags: i32, pub bin: bool, pub encs: Option<Encs>, pub perm: u32, pub bom: bool, pub ecflags: u32, pub ecrep: EcRep, pub text: bool }
impl OpenMode {
    pub fn new(flags: i32, bin: bool) -> OpenMode { OpenMode { flags, bin, encs: None, perm: 0o666, bom: false, ecflags: 0, ecrep: None, text: false } }
}
/// Access flags of a mode string, and whether it says 'b' / 't'.
fn mode_str_flags(c: &mut Ctx, mode: &str) -> Result<(i32, bool, bool), Esc> {
    let m = mode.split(':').next().unwrap_or("r");
    let mut ch = m.chars();
    let mut flags = match ch.next() {
        Some('r') => sys::O_RDONLY, Some('w') => sys::O_WRONLY | sys::O_CREAT | sys::O_TRUNC, Some('a') => sys::O_WRONLY | sys::O_CREAT | sys::O_APPEND,
        _ => return arg_err(c, format!("invalid access mode {}", mode)),
    };
    let (mut bin, mut text) = (false, false);
    for x in ch {
        match x {
            '+' => flags = (flags & !sys::O_ACCMODE) | sys::O_RDWR,
            'b' if !text => bin = true, 't' if !bin => text = true,
            'x' => { if flags & sys::O_TRUNC == 0 { return arg_err(c, format!("invalid access mode {}", mode)); } flags |= sys::O_EXCL; }
            'e' => flags |= sys::O_CLOEXEC,
            _ => return arg_err(c, format!("invalid access mode {}", mode)),
        }
    }
    Ok((flags, bin, text))
}
/// Parse (mode = "r", perm = 0666, **opts) as File.open / IO.new take them (rb_io_extract_modeenc).
pub fn parse_mode(c: &mut Ctx, pos: &[Value], opts: Option<Value>) -> Result<OpenMode, Esc> {
    // the mode (0), the perm (1) and the options Hash (2) parked: the conversions below collect
    c.park(3, |c, q| {
        q.set(0, pos.first().copied().unwrap_or(NIL));
        q.set(1, pos.get(1).copied().unwrap_or(NIL));
        q.set(2, opts.unwrap_or(NIL));
        let has_opts = opts.is_some();
        let mut om = OpenMode::new(sys::O_RDONLY, false);
        if q.get(1) != NIL { om.perm = num_to_long(c, q.get(1))? as u32; }
        let g = |c: &mut Ctx, h: Value, k: &str| crate::hash::hash_get_opt(c, h, sym_value(k));
        if has_opts {
            if let Some(m) = g(c, q.get(2), "mode")? { if m != NIL { if q.get(0) != NIL { return arg_err(c, "mode specified twice"); } q.set(0, m); } }
            if let Some(p) = g(c, q.get(2), "perm")? { if p != NIL { om.perm = num_to_long(c, p)? as u32; } }
        }
        if q.get(0) != NIL && !q.get(0).is_fixnum() && !is_string(q.get(0)) {
            let m = match crate::builtins::random::check_to_int(c, q.get(0))? { Some(i) => i, None => expect_str(c, q.get(0))? };
            q.set(0, m);
        }
        let mut text = false;
        if q.get(0).is_fixnum() { om.flags |= q.get(0).as_fix() as i32; }
        else if q.get(0) != NIL {
            let ms = to_rstring(c, q.get(0))?;
            let (f, b, t) = mode_str_flags(c, &ms)?;
            om.flags |= f; om.bin |= b; text = t;
            if let Some(i) = ms.find(':') { let (e, bom) = parse_mode_enc(c, ms[i + 1..].as_bytes())?; om.encs = Some(e); om.bom = bom; }
        }
        if has_opts {
            if let Some(t) = g(c, q.get(2), "textmode")? {
                if t != NIL {
                    if text { return arg_err(c, "textmode specified twice"); }
                    if om.bin { return arg_err(c, "both textmode and binmode specified"); }
                    text = t.truthy();
                }
            }
            if let Some(b) = g(c, q.get(2), "binmode")? {
                if b != NIL {
                    if om.bin { return arg_err(c, "binmode specified twice"); }
                    if text { return arg_err(c, "both textmode and binmode specified"); }
                    om.bin = b.truthy();
                }
            }
            if let Some(f) = g(c, q.get(2), "flags")? { if f != NIL { om.flags |= num_to_long(c, f)? as i32; } }
        }
        if om.bin && text { return arg_err(c, "both textmode and binmode specified"); }
        let readable = om.flags & sys::O_ACCMODE != sys::O_WRONLY;
        // MODE_BTMODE(DEFAULT_NEWLINE_DECORATOR = 0, 0, universal) for a readable stream
        om.ecflags = if readable && text && !om.bin { ev::UNIVERSAL_NEWLINE_DECORATOR } else { 0 };
        if has_opts { mode_enc_opts(c, q.slot(2), &mut om)?; }
        validate_enc_binmode(c, readable, om.bin, om.encs)?;
        if om.bin && om.ecflags & ev::NEWLINE_DECORATOR_MASK != 0 { return arg_err(c, "newline decorator with binary mode"); }
        om.text = !om.bin && om.ecflags & ev::NEWLINE_DECORATOR_MASK != 0;
        Ok(om)
    })
}
/// The encoding and conversion options of an open (rb_io_extract_encoding_option, rb_econv_prepare_options).
#[inline(never)]
fn mode_enc_opts(c: &mut Ctx, h: &crate::slots::Slot, om: &mut OpenMode) -> Result<(), Esc> {
    if let Some((e, bom)) = enc_options(c, h)? {
        if om.encs.is_some() { return arg_err(c, "encoding specified twice"); }
        om.encs = Some(e); om.bom = bom;
    }
    (om.ecflags, om.ecrep) = prepare_ecopts(c, Some(h), om.ecflags)?;
    Ok(())
}
/// validate_enc_binmode: reading an ASCII-incompatible encoding without conversion needs binmode.
fn validate_enc_binmode(c: &mut Ctx, readable: bool, bin: bool, encs: Option<Encs>) -> Result<(), Esc> {
    let (enc, enc2) = encs.unwrap_or((None, None));
    let e = enc.unwrap_or_else(crate::builtins::encoding::default_external);
    if readable && enc2.is_none() && !bin && !crate::builtins::encoding::ascii_compat(e) { return arg_err(c, "ASCII incompatible encoding needs binmode"); }
    Ok(())
}

pub fn path_arg(c: &mut Ctx, v: Value) -> Result<PathArg, Esc> {
    let sv = if is_string(v) { v } else if respond_to(c, v, intern(b"to_path"), true) { let p = funcall(c, v, intern(b"to_path"), &[], std::ptr::null())?; expect_str(c, p)? } else { expect_str(c, v)? };
    // check_path_encoding
    if !crate::builtins::encoding::ascii_compat(c.str_enc(sv)) {
        let e = crate::builtins::encoding::enc_name(c.str_enc(sv));
        let ins = crate::builtins::kernel::inspect_str(c, sv)?;
        return err(c, c.vm().c_compat_error.get(), format!("path name must be ASCII-compatible ({}): {}", e, ins));
    }
    let b = c.str_bytes(sv);
    if b.contains(&0) { return arg_err(c, "path name contains null byte"); }   // rb_get_path
    // file_path_convert: with a default_internal, a non-ASCII path goes to the system in the filesystem encoding
    if crate::builtins::encoding::default_internal().is_some() {
        use crate::builtins::encoding as en;
        let (enc, fs) = (c.str_enc(sv), en::default_external());
        if enc != ENC_ASCII && enc != ENC_BINARY && enc != fs && !is_ascii(b) {
            if let Some(o) = crate::builtins::econv::convert_string(en::enc_name(enc), en::enc_name(fs), b) { return Ok(PathArg(o, fs)); }
        }
    }
    Ok(PathArg(b.to_vec(), c.str_enc(sv)))
}
fn setup_io(c: &mut Ctx, v: Value, fd: i32, path: Option<&PathArg>, om: &OpenMode) -> Result<(), Esc> {
    let io = io_mut(c, v);
    // a fresh object is blank already; a reinitialized one is reset
    if io.init { if !io.closed && io.fd > 2 { close_fds(io); } *io = blank(); }
    io.fd = fd; io.init = true; io.tty = fd > 2 && sys::isatty(fd) == 1;
    let acc = om.flags & sys::O_ACCMODE;
    io.readable = acc != sys::O_WRONLY; io.writable = acc != sys::O_RDONLY;
    io.binmode = om.bin;
    (io.enc, io.enc2) = om.encs.unwrap_or_else(|| if om.bin { (Some(ENC_BINARY), None) } else { ext_int_to_encs(None, IntEnc::Default, false) });
    io.ecflags = om.ecflags; io.ecrep = om.ecrep.clone(); io.textmode = om.text;
    conv_note(io);
    if let Some(p) = path { io.path = p.0.clone(); io.path_enc = p.1; io.has_path = true; }
    if om.bom && io.readable { set_encoding_by_bom(c, v); }
    Ok(())
}
pub fn sysopen(c: &mut Ctx, path: &PathArg, om: &OpenMode) -> Result<i32, Esc> {
    let cp = path.cstr();
    if om.flags & sys::O_NONBLOCK == 0 && crate::builtins::thread::active(c) && is_fifo(path) { return open_fifo_coop(c, path, om); }
    loop {
        let fd = sys::open(&cp, om.flags | sys::O_CLOEXEC, om.perm);
        if fd >= 0 { return Ok(fd); }
        let e = sys::errno();
        if e == sys::EINTR { continue; }
        return Err(raise_errno_at(c, e, "rb_sysopen - ", path));
    }
}
fn is_fifo(path: &PathArg) -> bool { use std::os::unix::fs::FileTypeExt; std::fs::metadata(path.path()).is_ok_and(|m| m.file_type().is_fifo()) }
/// open(2) of a FIFO with other threads running: O_NONBLOCK so it cannot block them all; a writer
/// without a reader (ENXIO) retries after a back-off sleep. The fd is then made blocking again.
/// (A reader no longer waits for a writer at open; its first read waits instead.)
fn open_fifo_coop(c: &mut Ctx, path: &PathArg, om: &OpenMode) -> Result<i32, Esc> {
    let cp = path.cstr();
    let mut nap = std::time::Duration::from_millis(1);
    loop {
        let fd = sys::open(&cp, om.flags | sys::O_CLOEXEC | sys::O_NONBLOCK, om.perm);
        if fd >= 0 { let fl = sys::fcntl(fd, sys::F_GETFL, 0); sys::fcntl(fd, sys::F_SETFL, fl & !sys::O_NONBLOCK); return Ok(fd); }
        let e = sys::errno();
        if e == sys::EINTR { continue; }
        if e != 6 { return Err(raise_errno_at(c, e, "rb_sysopen - ", path)); }   // ENXIO: no reader yet
        crate::builtins::thread::sleep_for(c, nap)?;
        nap = (nap * 2).min(std::time::Duration::from_millis(50));
    }
}
// File#initialize(path_or_fd, mode, perm, **opts)
cfa!(file_initialize, |c, a, _b| {
    if a.is_empty() { return argc_err(c, 0, 1, 3); }
    if a.arg(0).v(c).is_fixnum() { return io_initialize(c, a.recv().v(c), &a.vals(c), _b); }
    let (np, has_kw) = kw_info(c, a);
    if np > 3 { return argc_err(c, np, 1, 3); }
    let p = path_arg(c, a.arg(0).v(c))?;
    let om = parse_mode(c, &a.first_n(np).from(1).vals(c), if has_kw { Some(a.arg(np).v(c)) } else { None })?;
    let fd = sysopen(c, &p, &om)?;
    // an O_TMPFILE file has no path
    let path = if om.flags & 0o20000000 != 0 { None } else { Some(&p) };
    setup_io(c, a.recv().v(c), fd, path, &om)?;
    Ok(NIL)
});
cfa!(io_initialize, |c, a, _b| {
    let (np, has_kw) = kw_info(c, a);
    if np == 0 || np > 2 { return argc_err(c, np, 1, 2); }
    let fd = num_to_long(c, a.arg(0).v(c))? as i32;
    let fl = sys::fcntl(fd, sys::F_GETFL, 0);
    if fl < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    let mut om = parse_mode(c, &a.first_n(np).from(1).vals(c), if has_kw { Some(a.arg(np).v(c)) } else { None })?;
    let mode_opt = if has_kw { crate::hash::hash_get_opt(c, a.arg(np).v(c), sym_value("mode"))?.is_some() } else { false };
    if np < 2 && !mode_opt {
        om.flags = (om.flags & !sys::O_ACCMODE) | (fl & sys::O_ACCMODE);
        if om.encs.is_none() { om.encs = Some(if om.bin { (Some(ENC_BINARY), None) } else { ext_int_to_encs(None, IntEnc::Default, false) }); }
        om.text = false; om.bin = false;
    }
    else if (fl & sys::O_ACCMODE) != sys::O_RDWR && (om.flags & sys::O_ACCMODE) != (fl & sys::O_ACCMODE) { return Err(raise_errno(c, 22, "")); }
    setup_io(c, a.recv().v(c), fd, None, &om)?;
    if has_kw {
        if let Some(v) = crate::hash::hash_get_opt(c, a.arg(np).v(c), sym_value("autoclose"))? { if let Some(io) = rio_mut(c, a.recv().v(c)) { io.autoclose = v.truthy(); } }
        if let Some(v) = crate::hash::hash_get_opt(c, a.arg(np).v(c), sym_value("path"))? {
            if v != NIL { let ps = expect_str(c, v)?; let (b, e) = (c.str_bytes(ps).to_vec(), c.str_enc(ps)); if let Some(io) = rio_mut(c, a.recv().v(c)) { io.path = b; io.path_enc = e; io.has_path = true; } }
        }
    }
    Ok(NIL)
});
cfa!(io_init_copy, |c, a, _b| {
    let src = get_io(c, a.arg(0).v(c))?;
    io_flush_one(src);
    let fd = sys::fcntl(src.fd, 1030, 3); // F_DUPFD_CLOEXEC
    if fd < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    let mut io = opened(fd, &src.path, src.readable, src.writable);
    io.binmode = src.binmode; io.enc = src.enc; io.enc2 = src.enc2; io.ecflags = src.ecflags; io.ecrep = src.ecrep.clone(); io.textmode = src.textmode; io.has_path = src.has_path; io.lineno = src.lineno; io.sync = src.sync;
    if src.wfd >= 0 && src.wfd != src.fd { io.wfd = sys::fcntl(src.wfd, 1030, 3); }
    conv_note(&mut io);
    *io_mut(c, a.recv().v(c)) = io;
    Ok(a.recv().v(c))
});
/// Class.open-style: new + yield + close.
pub fn open_with_block(c: &mut Ctx, klass: Value, a: &[Value], blk: Blk) -> RV {
    let f = crate::builtins::object::c_new(c, klass, a, Blk::NONE)?;
    if blk.is_null() { return Ok(f); }
    // the file (0), the block's result (1) and the pending exception (2) are parked: the close runs Ruby
    c.park(3, |c, q| {
        q.set(0, f);
        let r = yield1(c, blk, q.get(0));
        if let Ok(v) = r { q.set(1, v); }
        let ek = c.esc; q.set(2, c.esc_val);
        let cr = funcall(c, q.get(0), intern(b"close"), &[], std::ptr::null());
        if r.is_err() { c.esc = ek; c.esc_val = q.get(2); return r; }
        if let Err(e) = cr {
            // ignore_closed_stream: an IOError "closed stream" from #close is dropped
            let x = c.esc_val;
            let closed = is_kind_of(c, x, c.vm().c_io_error.get()) && { let m = ivar_get(c, c.esc_val, crate::symbol::s::mesg); is_string(m) && c.str_bytes(m) == b"closed stream" };
            if !closed { return Err(e); }
            c.esc = EscKind::None;
        }
        Ok(q.get(1))
    })
}
cfa!(io_s_open, |c, a, blk| open_with_block(c, a.recv().v(c), &a.vals(c), blk));
// rb_io_s_new: a block is ignored, with a warning.
cfa!(io_s_new, |c, a, blk| {
    if !blk.is_null() {
        let n = crate::builtins::kernel::inspect_str(c, a.recv().v(c))?;
        crate::builtins::kernel::gvar_warn(c, &format!("{}::new() does not take block; use {}::open() instead", n, n), false)?;
    }
    crate::builtins::object::c_new(c, a.recv().v(c), &a.vals(c), Blk::NONE)
});
/// Kernel#open: a file, "|command", or anything with #to_open.
fn k_open(c: &mut Ctx, _s: Value, a: &[Value], blk: Blk) -> RV {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    // the arguments are copies: parked, and read again after each call that may collect
    c.park(a.len(), |c, q| {
        for (i, &x) in a.iter().enumerate() { q.set(i, x); }
        let rest = |q: &crate::gc::Park<'_>| -> Vec<Value> { (1..a.len()).map(|i| q.get(i)).collect() };
        if !is_string(q.get(0)) && respond_to(c, q.get(0), intern(b"to_open"), true) {
            let kw = kw_given(c);
            let r = funcall_kw(c, q.get(0), intern(b"to_open"), &rest(&q), std::ptr::null(), kw)?;
            return if blk.is_null() { Ok(r) } else { yield1(c, blk, r) };
        }
        // rb_f_open: FilePathValue first (an Integer is not an fd here)
        if !is_string(q.get(0)) { path_arg(c, q.get(0))?; }
        let all: Vec<Value> = (0..a.len()).map(|i| q.get(i)).collect();
        open_with_block(c, c.vm().c_file.get(), &all, blk)
    })
}
fn io_s_sysopen(c: &mut Ctx, _slf: Value, a: &[Value], _b: Blk) -> RV {
    check_argc(c, a, 1, 3)?;
    // the mode arguments are parked: converting the path may collect
    c.park(a.len(), |c, q| {
        for (i, &x) in a.iter().enumerate() { q.set(i, x); }
        let p = path_arg(c, q.get(0))?;
        let rest: Vec<Value> = (1..a.len()).map(|i| q.get(i)).collect();
        let om = parse_mode(c, &rest, None)?;
        Ok(Value::fix(sysopen(c, &p, &om)? as i64))
    })
}
cfa!(io_s_pipe, |c, a, blk| {
    let (np, has_kw) = kw_info(c, a);
    if np > 2 { return argc_err(c, np, 0, 2); }
    let mut fds = [0i32; 2];
    // rb_cloexec_pipe: both ends non-blocking (reads and writes wait on EAGAIN)
    if sys::pipe2(&mut fds, sys::O_CLOEXEC | sys::O_NONBLOCK) < 0 { return Err(raise_errno(c, sys::errno(), "")); }
    // rb_class_new_instance(fd, mode): a redefined #initialize runs (not .new)
    let me = lookup_method(c, a.recv().v(c), intern(b"initialize"));
    let plain = c.me_ref(me).is_some_and(|m| matches!(m.kind, MKind::Cfunc(f, _) if f as usize == io_initialize as *const () as usize));
    // both ends parked: an unrooted end is finalized (its fd closed) by a collection while the other is made
    c.park(4, |c, p| {
    // the class (the receiver) is read again at each use
    if plain {
        p.set(0, new_io(c, a.recv().v(c), fds[0], b"", true, false));
        p.set(1, new_io(c, a.recv().v(c), fds[1], b"", false, true));
    } else {
        let mk = |c: &mut Ctx, fd: i32, m: i32| -> RV {
            c.park(1, |c, q| {
                q.set(0, c.alloc(a.recv().v(c), Body::Data(Box::new(blank()))));
                funcall(c, q.get(0), intern(b"initialize"), &[Value::fix(fd as i64), Value::fix(m as i64)], std::ptr::null())?;
                Ok(q.get(0))
            })
        };
        match mk(c, fds[0], 0) { Ok(r) => p.set(0, r), Err(e) => { sys::close(fds[0]); sys::close(fds[1]); return Err(e); } }
        match mk(c, fds[1], sys::O_WRONLY) { Ok(w) => p.set(1, w), Err(e) => { sys::close(fds[1]); let _ = close_io(c, p.get(0)); return Err(e); } }
    }
    let w = p.get(1);
    io_mut(c, w).sync = true;
    let v1_nil = np == 0 || a.arg(0).v(c) == NIL;
    // with nothing given and no default_internal the read end keeps the defaults it was made with
    if !v1_nil || has_kw || crate::builtins::encoding::default_internal().is_some() {
        let (e, eo) = encoding_set(c, a.slots().first().filter(|_| np > 0), a.slots().get(1).filter(|_| np > 1), if has_kw { a.slots().get(np) } else { None }, 0)?;
        validate_enc_binmode(c, true, false, Some(e))?;
        set_encs(c, p.get(0), e, eo);
    }
    if has_kw {
        let b = crate::hash::hash_get_opt(c, a.arg(np).v(c), sym_value("binmode"))?;
        if b.is_some_and(|b| b.truthy()) && v1_nil {
            for x in [p.get(0), p.get(1)] { let io = io_mut(c, x); io.binmode = true; io.enc = Some(ENC_BINARY); io.enc2 = None; io.ecflags = 0; io.ecrep = None; io.textmode = false; conv_note(io); }
        } else if b.is_some_and(|b| b.truthy()) { for x in [p.get(0), p.get(1)] { io_mut(c, x).binmode = true; } }
    }
    let pair = c.ary_new_from(&[p.get(0), p.get(1)]);
    if blk.is_null() { return Ok(pair); }
    let res = yield_block(c, blk, &[p.get(0), p.get(1)]);
    // the result (2) and the pending exception (3) are parked across the closes
    let ek = c.esc; p.set(3, c.esc_val);
    if let Ok(v) = res { p.set(2, v); }
    let _ = close_io(c, p.get(0)); let _ = close_io(c, p.get(1));
    if res.is_err() { c.esc = ek; c.esc_val = p.get(3); return res; }
    Ok(p.get(2))
    })
});
cfa!(io_s_popen, |c, a, blk| {
    // the arguments are read from their slots where used (expect_str, exec_opts and the spawn collect)
    let has_opts = a.len() > 1 && is_hash(a.arg(a.len() - 1).v(c));
    let np = if has_opts { a.len() - 1 } else { a.len() };
    if np == 0 { return argc_err(c, 0, 1, 3); }
    let env_given = is_hash(a.arg(0).v(c)) && np > 1;
    let base = env_given as usize;
    let cmd = a.arg(base);
    let mode = if np - base > 1 { let m = expect_str(c, a.arg(base + 1).v(c))?; lossy(c.str_bytes(m)) } else { "r".into() };
    let (flags, bin, _) = mode_str_flags(c, &mode)?;
    let acc = flags & sys::O_ACCMODE;
    let (rd, wr) = (acc != sys::O_WRONLY, acc != sys::O_RDONLY);
    let mut pr = [-1i32; 2]; let mut pw = [-1i32; 2];
    if rd { sys::pipe2(&mut pr, sys::O_CLOEXEC | sys::O_NONBLOCK); } if wr { sys::pipe2(&mut pw, sys::O_CLOEXEC | sys::O_NONBLOCK); }
    let fork_dash = is_string(cmd.v(c)) && c.str_bytes(cmd.v(c)) == b"-";
    let pid = if fork_dash {
        flush_all(c);
        let pid = sys::fork();
        if pid == 0 {
            if rd { sys::dup2(pr[1], 1); } if wr { sys::dup2(pw[0], 0); } for fd in [pr[0], pr[1], pw[0], pw[1]] { if fd > 2 { sys::close(fd); } }
            crate::builtins::process::after_fork_child(c);
            if blk.is_null() { return Ok(NIL); }
            let r = yield1(c, blk, NIL);
            crate::builtins::process::child_exit(c, r);
        }
        pid
    } else {
        // [env, words..., opts]: env (0) and the Hash of exec options (1) are parked across exec_opts; the words are read after it
        c.park(2, |c, q| {
            q.set(0, if env_given { a.arg(0).v(c) } else { NIL });
            q.set(1, if has_opts { a.arg(np).v(c) } else { NIL });
            let (lo, hi) = if is_array(cmd.v(c)) {
                let n = c.ary_len(cmd.v(c));
                let lo = (n > 0 && is_hash(c.ary_get(cmd.v(c), 0))) as usize;
                let o = n - lo > 1 && is_hash(c.ary_get(cmd.v(c), n - 1));
                if lo > 0 { q.set(0, c.ary_get(cmd.v(c), 0)); }
                if o { q.set(1, c.ary_get(cmd.v(c), n - 1)); }
                (lo, n - o as usize)
            } else { (0, 1) };
            if q.get(1) != NIL { let h = exec_opts(c, q.slot(1))?; q.set(1, h); }
            let words: Vec<Value> = if is_array(cmd.v(c)) { c.ary(cmd.v(c)).get(lo..hi).unwrap_or(&[]).to_vec() } else { vec![cmd.v(c)] };
            let env = if q.get(0) != NIL { Some(q.get(0)) } else { None };
            let opts = if q.get(1) != NIL { Some(q.get(1)) } else { None };
            let mut spec = crate::builtins::process::spawn_spec(c, env, &words, opts)?;
            // the pipe goes first so err: [:child, :out] refers to it
            if rd { spec.redirect.insert(0, (1, pr[1])); }
            if wr { spec.redirect.insert(0, (0, pw[0])); }
            crate::builtins::process::spawn_exec(c, &mut spec)
        })?
    };
    if rd { sys::close(pr[1]); } if wr { sys::close(pw[0]); }
    if pid < 0 { return Err(raise_errno(c, sys::errno(), "fork(2)")); }
    let io = new_io(c, a.recv().v(c), if rd { pr[0] } else { pw[1] }, b"", rd, wr);
    // the stream (0), the block's result (1) and the pending exception (2) are parked
    c.park(3, |c, q| {
        q.set(0, io);
        { let r = io_mut(c, q.get(0)); if rd && wr { r.wfd = pw[1]; } r.pid = pid; r.sync = true; r.binmode = bin; if bin { r.enc = Some(ENC_BINARY); } conv_note(r); }
        let text = mode_str_flags(c, &mode)?.2;
        let enc = match mode.find(':') { Some(i) => Some(parse_mode_enc(c, mode[i + 1..].as_bytes())?.0), None => None };
        let mut eo = (if rd && text { ev::UNIVERSAL_NEWLINE_DECORATOR } else { 0 }, None);
        let mut enc = enc;
        if has_opts {
            if let Some((e, _)) = enc_options(c, &a.slots()[np])? { if enc.is_some() { return arg_err(c, "encoding specified twice"); } enc = Some(e); }
            eo = prepare_ecopts(c, Some(&a.slots()[np]), eo.0)?;
        }
        if enc.is_some() || eo.0 != 0 || eo.1.is_some() { let (e0, e1) = rio(c, q.get(0)).map(|i| (i.enc, i.enc2)).unwrap_or((None, None)); set_encs(c, q.get(0), enc.unwrap_or((e0, e1)), eo); }
        if blk.is_null() { return Ok(q.get(0)); }
        let r = yield1(c, blk, q.get(0));
        if let Ok(v) = r { q.set(1, v); }
        let ek = c.esc; q.set(2, c.esc_val);
        let _ = close_io(c, q.get(0));
        if r.is_err() { c.esc = ek; c.esc_val = q.get(2); return r; }
        Ok(q.get(1))
    })
});
/// The options of a popen Hash that are not IO options (those go to the stream).
fn exec_opts(c: &mut Ctx, h: impl Rooted) -> RV {
    const IO_KEYS: &[&str] = &["mode", "flags", "perm", "textmode", "binmode", "autoclose", "encoding", "external_encoding", "internal_encoding",
        "invalid", "undef", "replace", "fallback", "xml", "newline", "universal_newline", "crlf_newline", "cr_newline", "lf_newline"];
    c.park(1, |c, q| {
        let out = c.hash_new();
        q.set(0, out);
        crate::hash::hash_each(c, h.v(c), |c, k, v| {
            if k.is_sym() && IO_KEYS.iter().any(|n| crate::symbol::sym_str(k.as_sym()) == *n) { return Ok(()); }
            crate::hash::hash_set(c, q.get(0), k, v)
        })?;
        Ok(q.get(0))
    })
}
/// rb_time_interval for IO.select: milliseconds, -1 for none (nil) or an infinite one.
fn select_timeout(c: &mut Ctx, v: Option<&Value>) -> Result<i32, Esc> {
    let t = match v { Some(&t) if t != NIL => t, _ => return Ok(-1) };
    if !crate::numeric::is_numeric(t) { return type_err(c, format!("can't convert {} into time interval", crate::builtins::kernel::class_name_for_err(c, t))); }
    let f = crate::builtins::numeric_methods::to_f(c, t)?;
    if f.is_nan() { return err(c, c.vm().c_range_error.get(), "NaN out of Time range"); }
    if f < 0.0 { return arg_err(c, "time interval must not be negative"); }
    Ok(if f * 1000.0 >= i32::MAX as f64 { -1 } else { (f * 1000.0).ceil() as i32 })
}
fn io_s_select(c: &mut Ctx, _slf: Value, a: &[Value], _b: Blk) -> RV {
    // a non-blocking fiber's scheduler may take the whole call (io_select), else it blocks as usual
    let s = crate::builtins::thread::scheduler_current(c);
    if s != NIL { if let Some(r) = crate::builtins::thread::sched_hook(c, s, "io_select", a)? { return Ok(r); } }
    let ms = select_timeout(c, a.get(3))?;
    // q0 = the result [r, w, e]; q1 = the three lists; `who` keeps (list, index), re-read after the wait as
    // select_internal does (the IOs were in a Vec across to_io and the wait)
    // q2..q4 = the argument lists (the argument slice is a copy)
    c.park(5, |c, q| {
        for k in 0..3 { q.set(2 + k, a.get(k).copied().unwrap_or(NIL)); }
        let res = c.ary_new_from(&[NIL, NIL, NIL]);
        q.set(0, res);
        for k in 0..3 { let o = c.ary_new(); c.ary_mut(q.get(0))[k] = o; }
        let lists = c.ary_new_from(&[NIL, NIL, NIL]);
        q.set(1, lists);
        let item = |c: &Ctx, k: usize, i: usize| c.ary_get(c.ary_get(q.get(1), k), i);
        let mut pfds: Vec<sys::PollFd> = vec![];
        let mut who: Vec<(usize, usize)> = vec![];
        let mut ready_now = false;
        for k in 0..3 {
            let l = q.get(2 + k);
            if l == NIL { continue; }
            if !is_array(l) { let cn = class_name_for_err(c, l); return type_err(c, format!("wrong argument type {} (expected Array)", cn)); }
            c.ary_mut(q.get(1))[k] = l;
            let mut i = 0;
            while i < c.ary_len(c.ary_get(q.get(1), k)) {
                let v = item(c, k, i); i += 1;
                let iov = match check_io(c, v)? { Some(x) => x, None => { let k = class_name_for_err(c, item(c, k, i - 1)); return type_err(c, format!("no implicit conversion of {} into IO", k)); } };
                let io = get_io(c, iov)?;
                if k == 0 && io.rpos < io.rbuf.len() { let (o, v) = (c.ary_get(q.get(0), 0), item(c, k, i - 1)); c.ary_push(o, v); ready_now = true; continue; }
                pfds.push(sys::PollFd { fd: if k == 1 { out_fd(io) } else { io.fd }, events: [sys::POLLIN, sys::POLLOUT, 2][k], revents: 0 });
                who.push((k, i - 1));
            }
        }
        out_flush();
        if ready_now { sys::poll(&mut pfds, 0); }
        else {
            // a POLL blop: other threads run and trap handlers fire while this one waits
            let deadline = if ms < 0 { None } else { Some(std::time::Instant::now() + std::time::Duration::from_millis(ms as u64)) };
            match crate::builtins::thread::poll_wait(c, pfds, deadline)? { Some(p) => pfds = p, None => return Ok(NIL) }
        }
        for (p, &(k, i)) in pfds.iter().zip(who.iter()) { if p.revents != 0 { let (o, v) = (c.ary_get(q.get(0), k), item(c, k, i)); c.ary_push(o, v); } }
        Ok(q.get(0))
    })
}
/// IO.read-style helpers: open path, run f, close.
fn with_file(c: &mut Ctx, klass: Value, path: Value, om: OpenMode, f: impl FnOnce(&mut Ctx, Value) -> RV) -> RV {
    let p = path_arg(c, path)?;
    // slot 0: the File; slot 1: f's result, or the saved raise value (closing may collect)
    c.park(2, |c, q| {
        let fd = sysopen(c, &p, &om)?;
        let k = if klass == c.vm().c_io.get() { c.vm().c_file.get() } else { klass };
        let io = new_io(c, k, -1, p.as_bytes(), true, true);
        q.set(0, io);
        setup_io(c, q.get(0), fd, Some(&p), &om)?;
        let r = f(c, q.get(0));
        let ek = c.esc;
        match r { Ok(v) => q.set(1, v), Err(_) => q.set(1, c.esc_val) }
        let cr = close_io(c, q.get(0));
        if r.is_err() { c.esc = ek; c.esc_val = q.get(1); return r; }
        cr?;
        Ok(q.get(1))
    })
}
/// A trailing Hash as the options (RB_SCAN_ARGS_LAST_HASH_KEYWORDS: open_args:).
fn last_hash_opts(a: &[Value]) -> (&[Value], Option<Value>) { match a.last() { Some(&l) if is_hash(l) => (&a[..a.len() - 1], Some(l)), _ => (a, None) } }
/// The open_args: option (File.open's arguments after the path), if given.
fn open_args(c: &mut Ctx, opts: Option<Value>) -> Result<Option<Vec<Value>>, Esc> {
    let Some(h) = opts else { return Ok(None) };
    match crate::hash::hash_get_opt(c, h, sym_value("open_args"))? { Some(v) if v != NIL => { let a = expect_array(c, v)?; Ok(Some(c.ary(a).to_vec())) } _ => Ok(None) }
}
fn read_mode(c: &mut Ctx, opts: Option<Value>, bin: bool) -> Result<OpenMode, Esc> {
    if let Some(oa) = open_args(c, opts)? { let (p, o) = last_hash_opts(&oa); let mut om = parse_mode(c, p, o)?; om.bin |= bin; return Ok(om); }
    let mut om = match opts { Some(h) => parse_mode(c, &[], Some(h))?, None => OpenMode::new(0, false) };
    om.bin |= bin;
    Ok(om)
}
fn io_s_read_impl(c: &mut Ctx, a: crate::args::Args<'_>, bin: bool) -> RV {
    let (np, has_kw) = kw_info(c, a);
    // "13:" takes a 4th positional, which IO#read then refuses (given 3, expected 0..2) once the file is open
    if np == 0 || np > 4 { return argc_err(c, np, 1, 4); }
    let om = read_mode(c, if has_kw { Some(a.arg(np).v(c)) } else { None }, bin)?;
    // len / offset are read from their slots at each use (opening the file collects)
    let len_nil = np < 2 || a.arg(1).v(c) == NIL;
    let off_nil = np < 3 || a.arg(2).v(c) == NIL;
    if !off_nil && !bin { let o = num_to_long(c, a.arg(2).v(c))?; if o < 0 { return arg_err(c, format!("negative offset {} given", o)); } }
    with_file(c, a.recv().v(c), a.arg(0).v(c), om, |c, io| crate::args::rooted(c, io, |c, ior| {
        if np == 4 { return argc_err(c, 3, 0, 2); }
        if !off_nil { let o = num_to_long(c, a.arg(2).v(c))?; if o < 0 { if bin { let p = spath_of(c, ior.v(c)); return Err(raise_errno_at(c, 22, "rb_io_seek - ", &p)); } return arg_err(c, format!("negative offset {} given", o)); } do_seek(c, ior.v(c), o, 0)?; }
        let lv: Vec<Value> = if len_nil { vec![] } else { vec![a.arg(1).v(c)] };
        io_read(c, ior.v(c), &lv, Blk::NONE)
    }))
}
cfa!(io_s_read, |c, a, _b| io_s_read_impl(c, a, false));
cfa!(io_s_binread, |c, a, _b| io_s_read_impl(c, a, true));
/// (path, sep/limit args) plus the chomp: option as a Hash, for readlines / foreach.
/// A new Array of (sep/limit args after the path) plus the chomp: option as a Hash, for readlines / foreach.
fn line_opts_ary(c: &mut Ctx, a: crate::args::Args<'_>, np: usize, has_kw: bool) -> RV {
    // the Array (0), the chomp value (1) and its Hash (2) are parked: each step allocates
    c.park(3, |c, q| {
        let ary = c.ary_new();
        q.set(0, ary);
        for i in 1..np { c.ary_push(q.get(0), a.arg(i).v(c)); }
        if has_kw {
            if let Some(v) = crate::hash::hash_get_opt(c, a.arg(np).v(c), sym_value("chomp"))? {
                q.set(1, v);
                let h = c.hash_new();
                q.set(2, h);
                crate::hash::hash_set(c, q.get(2), sym_value("chomp"), q.get(1))?;
                c.ary_push(q.get(0), q.get(2));
            }
        }
        Ok(q.get(0))
    })
}
cfa!(io_s_readlines, |c, a, _b| {
    let (np, has_kw) = kw_info(c, a);
    if np == 0 { return argc_err(c, 0, 1, 3); }
    let om = read_mode(c, if has_kw { Some(a.arg(np).v(c)) } else { None }, false)?;
    let la = line_opts_ary(c, a, np, has_kw)?;
    // the line options stay in their Array while the file is opened
    crate::args::rooted(c, la, |c, lar| with_file(c, a.recv().v(c), a.arg(0).v(c), om, |c, io| crate::args::rooted(c, io, |c, ior| {
        let la = c.ary(lar.v(c)).to_vec();
        io_readlines(c, ior.v(c), &la, Blk::NONE)
    })))
});
cfa!(io_s_foreach, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"foreach"), &a.vals(c), NIL); }
    let (np, has_kw) = kw_info(c, a);
    if np == 0 { return argc_err(c, 0, 1, 3); }
    let om = read_mode(c, if has_kw { Some(a.arg(np).v(c)) } else { None }, false)?;
    let la = line_opts_ary(c, a, np, has_kw)?;
    // the line options (separator / limit Values) stay in their Array across the file's lines
    crate::args::rooted(c, la, |c, lar| {
        with_file(c, a.recv().v(c), a.arg(0).v(c), om, |c, io| crate::args::rooted(c, io, |c, ior| {
            let la = c.ary(lar.v(c)).to_vec();
            each_line_impl(c, ior, &la, blk, true)
        }))?;
        Ok(NIL)
    })
});
fn io_s_write_impl(c: &mut Ctx, a: crate::args::Args<'_>, bin: bool) -> RV {
    let (np, has_kw) = kw_info(c, a);
    if np < 2 || np > 3 { return argc_err(c, np, 2, 3); }
    let off_nil = np < 3 || a.arg(2).v(c) == NIL;
    // the options Hash is read from its slot at each use
    let opts = |c: &Ctx| if has_kw { Some(a.arg(np).v(c)) } else { None };
    // without a mode: option the file is opened write-only (flags: adds to that)
    let wmode = Value::fix((sys::O_WRONLY | sys::O_CREAT | if off_nil { sys::O_TRUNC } else { 0 }) as i64);
    let has_mode = if has_kw { crate::hash::hash_get_opt(c, a.arg(np).v(c), sym_value("mode"))?.is_some_and(|m| m != NIL) } else { false };
    let mut om = match (open_args(c, opts(c))?, has_kw) { (Some(oa), _) => { let (p, o) = last_hash_opts(&oa); parse_mode(c, p, o)? } (_, true) if has_mode => parse_mode(c, &[], opts(c))?, _ => parse_mode(c, &[wmode], opts(c))? };
    om.bin |= bin;
    with_file(c, a.recv().v(c), a.arg(0).v(c), om, |c, io| crate::args::rooted(c, io, |c, ior| {
        if bin { io_binmode(c, ior.v(c), &[], Blk::NONE)?; }
        if !off_nil { let o = num_to_long(c, a.arg(2).v(c))?; do_seek(c, ior.v(c), o, 0)?; }
        io_write(c, ior.v(c), &[a.arg(1).v(c)], Blk::NONE)
    }))
}
cfa!(io_s_write, |c, a, _b| io_s_write_impl(c, a, false));
cfa!(io_s_binwrite, |c, a, _b| io_s_write_impl(c, a, true));
/// IO.copy_stream (copy_stream_body / copy_stream_fallback; files opened here are closed as by copy_stream_finalize).
fn io_s_copy_stream(c: &mut Ctx, _slf: Value, a: &[Value], _b: Blk) -> RV {
    check_argc(c, a, 2, 4)?;
    // slots: 0 src, 1 dst, 2 src IO (nil: duck-typed), 3 dst IO, 4 buffer, 5 / 6 the files opened here,
    // 7 the result or the saved raise value, 8 length, 9 offset (each read from its slot when its turn comes)
    c.park(10, |c, q| {
        q.set(0, a[0]); q.set(1, a[1]);
        q.set(8, a.get(2).copied().unwrap_or(NIL)); q.set(9, a.get(3).copied().unwrap_or(NIL));
        let len = if q.get(8) != NIL { num_to_long(c, q.get(8))? } else { -1 };
        let off = if q.get(9) != NIL { num_to_long(c, q.get(9))? } else { -1 };
        let r = copy_stream_body(c, &q, len, off);
        let ek = c.esc;
        match r { Ok(v) => q.set(7, v), Err(_) => q.set(7, c.esc_val) }
        let mut cr = Ok(NIL);
        for i in 5..7 { if q.get(i) != NIL { let x = close_io(c, q.get(i)); if cr.is_ok() { cr = x; } } }
        if r.is_err() { c.esc = ek; c.esc_val = q.get(7); return r; }
        cr?;
        Ok(q.get(7))
    })
}
fn copy_stream_body(c: &mut Ctx, q: &crate::gc::Park<'_>, mut len: i64, mut off: i64) -> RV {
    // an IO, a path or a to_path object is a stream (#to_io first); anything else is duck-typed
    let side = |c: &mut Ctx, w: bool| -> Result<(), Esc> {
        let v = q.get(w as usize);
        if !(is_io(c, v) || is_string(v) || respond_to(c, v, intern(b"to_path"), true)) { return Ok(()); }
        let io = match check_io(c, q.get(w as usize))? {
            Some(t) => t,
            None => {
                let p = path_arg(c, q.get(w as usize))?;
                let om = OpenMode::new(if w { sys::O_WRONLY | sys::O_CREAT | sys::O_TRUNC | sys::O_NOCTTY } else { sys::O_NOCTTY }, true);
                let fd = sysopen(c, &p, &om)?;
                let io = new_io(c, c.vm().c_file.get(), fd, p.as_bytes(), !w, w);
                q.set(5 + w as usize, io);
                io
            }
        };
        q.set(2 + w as usize, io);
        if w { check_open(c, q.get(3), true)?; } else { byte_readable(c, q.get(2))?; }
        Ok(())
    };
    side(c, false)?;
    side(c, true)?;
    if q.get(3) != NIL { io_binmode(c, q.get(3), &[], Blk::NONE)?; }
    let mut total = 0i64;
    if q.get(2) != NIL && off < 0 {
        let io = io_mut(c, q.get(2));
        let mut n = io.rbuf.len() - io.rpos;
        if n > 0 {
            if len >= 0 && (len as usize) < n { n = len as usize; }
            let b = io.rbuf[io.rpos..io.rpos + n].to_vec(); io.rpos += n;
            let sv = c.str_new_enc(&b, ENC_BINARY);
            if q.get(3) != NIL { io_write(c, q.get(3), &[sv], Blk::NONE)?; } else { funcall(c, q.get(1), intern(b"write"), &[sv], std::ptr::null())?; }
            total += n as i64;
            if len >= 0 { len -= n as i64; }
        }
    }
    if q.get(3) != NIL { let io = io_mut(c, q.get(3)); if out_fd(io) == 1 { out_flush(); } if io_flush_one(io).is_some() { return err(c, c.vm().c_io_error.get(), "flush failed"); } }
    if len == 0 { return Ok(Value::fix(total)); }
    if q.get(2) == NIL && off >= 0 { return arg_err(c, "cannot specify src_offset for non-IO"); }
    // 16 KiB chunks; a duck-typed source gets readpartial(len, buf) or read(len, buf)
    let partial = q.get(2) != NIL || respond_to(c, q.get(0), intern(b"readpartial"), true);
    let meth = intern(if partial { b"readpartial" } else { b"read" });
    let buf = c.str_new_enc(b"", ENC_BINARY);
    q.set(4, buf);
    let rest0 = len;
    let mut rest = len;
    loop {
        // rest == 0 only (CRuby: a source that overshoots gets a negative length)
        let l = if rest0 < 0 { 16384 } else if rest == 0 { break } else { rest.min(16384) };
        let r = if q.get(2) != NIL && off >= 0 {
            let fd = io_mut(c, q.get(2)).fd;
            let mut v = vec![0u8; l as usize];
            let k = sys::pread(fd, &mut v, off);
            if k < 0 { let (e, p) = (sys::errno(), spath_of(c, q.get(2))); return Err(raise_errno_at(c, e, "", &p)); }
            if k == 0 { break; }
            v.truncate(k as usize); off += k as i64;
            c.rstring_mut(q.get(4)).set_bytes(v.into());
            Ok(q.get(4))
        } else if q.get(2) != NIL { io_readpartial(c, q.get(2), &[Value::fix(l), q.get(4)], Blk::NONE) }
        else { funcall(c, q.get(0), meth, &[Value::fix(l), q.get(4)], std::ptr::null()) };
        match r {
            Ok(v) => { if !partial && v == NIL { break; } }
            Err(e) => {
                if partial && c.esc == EscKind::Raise && is_kind_of(c, c.esc_val, c.vm().c_eof_error.get()) { c.esc = EscKind::None; break; }
                return Err(e);
            }
        }
        // both streams: written directly (CRuby's nogvl copy does not call #write)
        let w = if q.get(2) != NIL && q.get(3) != NIL { io_write(c, q.get(3), &[q.get(4)], Blk::NONE)? }
            else { let d = if q.get(3) != NIL { q.get(3) } else { q.get(1) }; funcall(c, d, intern(b"write"), &[q.get(4)], std::ptr::null())? };
        let w = num_to_long(c, w)?;
        total += w; rest -= w;
        if !partial && c.str_bytes(q.get(4)).is_empty() { break; }
    }
    if q.get(3) != NIL { let io = io_mut(c, q.get(3)); if out_fd(io) == 1 { out_flush(); } io_flush_one(io); }
    Ok(Value::fix(total))
}
/// rb_io_check_io: `v` if an IO, else its #to_io (nil when it has none or answers nil).
pub fn check_io(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if is_io(c, v) { return Ok(Some(v)); }
    if !v.is_heap() { return Ok(None); }
    // the receiver and the answer are parked: #to_io and the error message allocate
    c.park(2, |c, p| {
        p.set(0, v);
        let Some(r) = crate::string::check_funcall(c, p.get(0), intern(b"to_io"))? else { return Ok(None) };
        if r == NIL { return Ok(None); }
        if is_io(c, r) { return Ok(Some(r)); }
        p.set(1, r);
        let k = class_name_for_err(c, p.get(0));
        let k2 = class_name_for_err(c, p.get(1));
        type_err(c, format!("can't convert {} into IO ({}#to_io gives {})", k, k, k2))
    })
}
fn io_s_try_convert(c: &mut Ctx, _slf: Value, a: &[Value], _b: Blk) -> RV { Ok(check_io(c, a[0])?.unwrap_or(NIL)) }
/// rb_cloexec_dup2: the descriptor is close-on-exec unless it is a standard one.
fn dup2_cloexec(from: i32, to: i32) -> i32 {
    let r = sys::dup2(from, to);
    if r >= 0 { let f = sys::fcntl(r, sys::F_GETFD, 0); sys::fcntl(r, sys::F_SETFD, if r > 2 { f | sys::FD_CLOEXEC } else { f & !sys::FD_CLOEXEC }); }
    r
}
fn std_name(c: &Ctx, v: Value) -> Option<&'static str> {
    let m = c.vm();
    if v == m.stdin.get() { Some("<STDIN>") } else if v == m.stdout.get() { Some("<STDOUT>") } else if v == m.stderr.get() { Some("<STDERR>") } else { None }
}
fn fmode_str(r: bool, w: bool) -> &'static str { match (r, w) { (true, true) => "r+", (false, true) => "w", _ => "r" } }
/// io_reopen: `slf` takes over `src`'s stream (a dup of its descriptor) and class.
fn io_reopen_io(c: &mut Ctx, slf: impl Rooted, src: impl Rooted) -> RV {
    get_io(c, slf.v(c))?;
    get_io(c, src.v(c))?;
    if slf.v(c) == src.v(c) { return Ok(slf.v(c)); }
    let (sr, sw) = { let s = io_mut(c, src.v(c)); (s.readable, s.writable) };
    if let Some(n) = std_name(c, slf.v(c)) {
        let (r, w) = { let io = io_mut(c, slf.v(c)); (io.readable, io.writable) };
        if if n == "<STDIN>" { !sr } else { !sw } {
            return arg_err(c, format!("{} can't change access mode from \"{}\" to \"{}\"", n, fmode_str(r, w), fmode_str(sr, sw)));
        }
    }
    let std = std_name(c, slf.v(c)).is_some();
    { let io = io_mut(c, slf.v(c)); if out_fd(io) == 1 { out_flush(); } io_flush_one(io); discard_rbuf(io); cv::clear_codeconv(io); }
    let src_io = io_mut(c, src.v(c));
    if out_fd(src_io) == 1 { out_flush(); }
    io_flush_one(src_io);
    let pos = if sr { sys::lseek(src_io.fd, 0, 1) - (src_io.rbuf.len() - src_io.rpos) as i64 } else { 0 };
    let (sfd, spath, spe, shas, lineno) = (src_io.fd, src_io.path.clone(), src_io.path_enc, src_io.has_path, src_io.lineno);
    let encs = (src_io.enc, src_io.enc2, src_io.ecflags, src_io.ecrep.clone(), src_io.textmode, src_io.binmode, src_io.sync);
    let io = io_mut(c, slf.v(c));
    io.readable = sr; io.writable = sw; io.lineno = lineno;
    if shas { io.path = spath; io.path_enc = spe; io.has_path = true; } else if !std { io.path.clear(); io.has_path = false; }
    (io.enc, io.enc2, io.ecflags, io.ecrep, io.textmode, io.binmode, io.sync) = encs;
    conv_note(io);
    if io.fd != sfd {
        let fd = io.fd;
        cancel_waits(c, fd, -1);
        if dup2_cloexec(sfd, fd) < 0 { let p = spath_of(c, src.v(c)); return Err(raise_errno_at(c, sys::errno(), "", &p)); }
        if sr && pos >= 0 { sys::lseek(fd, pos, 0); let s = io_mut(c, src.v(c)); discard_rbuf(s); sys::lseek(sfd, pos, 0); }
    }
    let k = real_class_of(c, src.v(c));
    crate::heap::obj_set_klass(slf.v(c), k);
    Ok(slf.v(c))
}
fn spath_of(c: &Ctx, v: Value) -> PathArg { rio(c, v).map(|i| PathArg(i.path.clone(), i.path_enc)).unwrap_or(PathArg(vec![], ENC_UTF8)) }
cfa!(io_reopen, |c, a, _b| {
    let (np, has_kw) = kw_info(c, a);
    if np == 0 || np > 2 { return argc_err(c, np, 1, 2); }
    if np == 1 { if let Some(src) = check_io(c, a.arg(0).v(c))? { return crate::args::rooted(c, src, |c, sr| io_reopen_io(c, a.recv(), sr)); } }
    let p = path_arg(c, a.arg(0).v(c))?;
    if rio(c, a.recv().v(c)).is_some_and(|io| !io.init) { return err(c, c.vm().c_io_error.get(), "uninitialized stream"); }
    let mut om = parse_mode(c, &a.first_n(np).from(1).vals(c), if has_kw { Some(a.arg(np).v(c)) } else { None })?;
    let (rd, wr, open_fd) = { let io = io_mut(c, a.recv().v(c)); (io.readable, io.writable, if io.closed { -1 } else { io.fd }) };
    if np < 2 && !has_kw {
        // rb_io_fmode_oflags of the current mode (append is the descriptor's)
        let app = if open_fd >= 0 && sys::fcntl(open_fd, sys::F_GETFL, 0) & sys::O_APPEND != 0 { sys::O_APPEND | sys::O_CREAT } else { 0 };
        om.flags = if rd && wr { sys::O_RDWR | app } else if wr { sys::O_WRONLY | if app != 0 { app } else { sys::O_CREAT | sys::O_TRUNC } } else { 0 };
    } else if let Some(n) = std_name(c, a.recv().v(c)) {
        let acc = om.flags & sys::O_ACCMODE;
        let (nr, nw) = (acc != sys::O_WRONLY, acc != sys::O_RDONLY);
        if (rd && !nr) || (wr && !nw) {
            return arg_err(c, format!("{} can't change access mode from \"{}\" to \"{}\"", n, fmode_str(rd, wr), fmode_str(nr, nw)));
        }
    }
    { let io = io_mut(c, a.recv().v(c)); if !io.closed { if out_fd(io) == 1 { out_flush(); } io_flush_one(io); } }
    let fd = sysopen(c, &p, &om)?;
    let io = io_mut(c, a.recv().v(c));
    if !io.closed && io.fd >= 0 { dup2_cloexec(fd, io.fd); sys::close(fd); } else { io.fd = fd; io.closed = false; }
    let acc = om.flags & sys::O_ACCMODE;
    io.readable = acc != sys::O_WRONLY; io.writable = acc != sys::O_RDONLY;
    io.path = p.0; io.path_enc = p.1; io.has_path = true; io.rbuf.clear(); io.rpos = 0;
    cv::clear_codeconv(io);
    if np >= 2 || has_kw {
        io.binmode = om.bin;
        (io.enc, io.enc2) = om.encs.unwrap_or_else(|| if om.bin { (Some(ENC_BINARY), None) } else { ext_int_to_encs(None, IntEnc::Default, false) });
        io.ecflags = om.ecflags; io.ecrep = om.ecrep; io.textmode = om.text;
        conv_note(io);
    }
    Ok(a.recv().v(c))
});

pub fn setup_data(c: &mut Ctx, src: &[u8], file: &str) {
    if let Some(pos) = find_end_marker(src) {
        let mut r = opened(-1, file.as_bytes(), true, false);
        r.rbuf = src.to_vec(); r.rpos = pos; r.data = true; r.has_path = true; r.lineno = 0;
        let io = c.alloc(c.vm().c_file.get(), Body::Data(Box::new(r)));
        const_set(c, c.vm().c_object.get(), intern(b"DATA"), io);
    }
}
fn find_end_marker(src: &[u8]) -> Option<usize> {
    let mut i = 0;
    for line in src.split(|&b| b == b'\n') {
        if line == b"__END__" || line == b"__END__\r" { let p = i + line.len() + 1; return Some(p.min(src.len())); }
        i += line.len() + 1;
    }
    None
}

pub fn init(c: &mut Ctx) {
    cfa_pairs!(io_get_timeout, io_set_timeout, io_ltlt, ltlt_slow, io_printf, io_putc, io_flush, io_fsync, io_sync, io_set_sync, io_gets, io_readline, io_each_line, io_readlines, io_read_nonblock, io_write_nonblock, io_pwrite, io_getc, io_readchar, io_getbyte, io_readbyte, io_each_byte, io_each_char, io_ungetc, io_ungetbyte, io_eof, io_close, io_close_write, io_close_read, io_closed, io_fileno, io_tty, io_path, io_binmode, io_binmode_p, io_inspect, io_lineno, io_set_lineno, io_rewind, io_set_pos, io_pos, io_pid, io_ext_enc, io_int_enc, io_set_encoding, io_set_encoding_by_bom, io_autoclose_p, io_set_autoclose, io_cloexec_p, io_set_cloexec, io_nonblock_p, io_set_nonblock, file_initialize, io_initialize, io_init_copy, io_s_open, io_s_new, io_s_read, io_s_binread, io_s_write, io_s_binwrite, io_reopen, io_write, io_puts, io_print, io_read, io_readpartial, io_sysread, io_syswrite, io_pread, io_advise, io_seek, io_sysseek, io_fcntl, io_ioctl, io_nonblock, io_wait_readable, io_wait_priority, io_wait_writable, io_s_pipe, io_s_readlines, io_s_foreach, io_s_popen);
    let vmr = c.vm();
    // CRuby holds two descriptors from boot (its timer thread's eventfd and epoll fd): taking two here
    // gives a program the same fd numbers (IO.pipe is [5, 6] in both)
    let mut held = [0; 2];
    sys::pipe2(&mut held, sys::O_CLOEXEC);
    let io = define_class(c, "IO", vmr.c_object.get());
    class_set_alloc(c, io, AllocKind::None);
    include_module(c, io, vmr.m_enumerable.get());
    vmr.c_io.set(io);
    let f = define_class(c, "File", io);
    vmr.c_file.set(f);
    let d = |c: &mut Ctx, n: &str, fun: CFunc, a: i32| define_cfunc(c, io, n, fun, a);
    d(c, "write", io_write, -1);
    vmr.ids.io_write.set(lookup_method(c, io, intern(b"write")));
    d(c, "puts", io_puts, -1); d(c, "print", io_print, -1); d(c, "<<", io_ltlt, 1); d(c, "printf", io_printf, -1); d(c, "putc", io_putc, 1);
    d(c, "flush", io_flush, 0); d(c, "fsync", io_fsync, 0); d(c, "fdatasync", io_fsync, 0); d(c, "sync", io_sync, 0); d(c, "sync=", io_set_sync, 1); d(c, "gets", io_gets, -1); d(c, "readline", io_readline, -1);
    d(c, "each_line", io_each_line, -1); d(c, "each", io_each_line, -1); d(c, "readlines", io_readlines, -1); d(c, "read", io_read, -1); d(c, "getc", io_getc, 0);
    d(c, "readchar", io_readchar, 0); d(c, "getbyte", io_getbyte, 0); d(c, "readbyte", io_readbyte, 0); d(c, "each_byte", io_each_byte, 0); d(c, "each_char", io_each_char, 0);
    d(c, "ungetc", io_ungetc, 1); d(c, "ungetbyte", io_ungetbyte, 1); d(c, "readpartial", io_readpartial, -1); d(c, "read_nonblock", io_read_nonblock, -1);
    d(c, "write_nonblock", io_write_nonblock, -1); d(c, "sysread", io_sysread, -1); d(c, "syswrite", io_syswrite, 1); d(c, "pread", io_pread, -1); d(c, "pwrite", io_pwrite, 2);
    d(c, "eof?", io_eof, 0); d(c, "eof", io_eof, 0); d(c, "close", io_close, 0); d(c, "close_read", io_close_read, 0); d(c, "close_write", io_close_write, 0);
    d(c, "closed?", io_closed, 0); d(c, "fileno", io_fileno, 0); crate::builtins::object::alias_builtin(c, io, "to_i", "fileno");
    d(c, "tty?", io_tty, 0); d(c, "isatty", io_tty, 0); d(c, "path", io_path, 0); d(c, "to_path", io_path, 0); d(c, "binmode", io_binmode, 0); d(c, "binmode?", io_binmode_p, 0); d(c, "inspect", io_inspect, 0);
    d(c, "lineno", io_lineno, 0); d(c, "lineno=", io_set_lineno, 1); d(c, "advise", io_advise, -1); d(c, "rewind", io_rewind, 0); d(c, "seek", io_seek, -1); d(c, "sysseek", io_sysseek, -1);
    d(c, "pos", io_pos, 0); d(c, "tell", io_pos, 0); d(c, "pos=", io_set_pos, 1); d(c, "pid", io_pid, 0); d(c, "to_io", io_to_io, 0);
    d(c, "external_encoding", io_ext_enc, 0); d(c, "internal_encoding", io_int_enc, 0); d(c, "set_encoding", io_set_encoding, -1);
    d(c, "set_encoding_by_bom", io_set_encoding_by_bom, 0);
    d(c, "autoclose?", io_autoclose_p, 0); d(c, "autoclose=", io_set_autoclose, 1); d(c, "close_on_exec?", io_cloexec_p, 0); d(c, "close_on_exec=", io_set_cloexec, 1);
    d(c, "fcntl", io_fcntl, -1); d(c, "ioctl", io_ioctl, -1); d(c, "reopen", io_reopen, -1); d(c, "wait_readable", io_wait_readable, -1); d(c, "wait_writable", io_wait_writable, -1); d(c, "wait_priority", io_wait_priority, -1);
    d(c, "timeout", io_get_timeout, 0); d(c, "timeout=", io_set_timeout, 1);
    define_private_cfunc(c, io, "initialize", io_initialize, -1);
    define_private_cfunc(c, io, "initialize_copy", io_init_copy, 1);
    define_private_cfunc(c, f, "initialize", file_initialize, -1);
    let ds = |c: &mut Ctx, n: &str, fun: CFunc, a: i32| define_singleton_cfunc(c, io, n, fun, a);
    ds(c, "open", io_s_open, -1); ds(c, "new", io_s_new, -1); ds(c, "for_fd", crate::builtins::object::c_new, -1); ds(c, "sysopen", io_s_sysopen, -1); ds(c, "pipe", io_s_pipe, -1); ds(c, "popen", io_s_popen, -1);
    ds(c, "select", io_s_select, -1); ds(c, "read", io_s_read, -1); ds(c, "binread", io_s_binread, -1); ds(c, "readlines", io_s_readlines, -1); ds(c, "foreach", io_s_foreach, -1);
    ds(c, "write", io_s_write, -1); ds(c, "binwrite", io_s_binwrite, -1); ds(c, "copy_stream", io_s_copy_stream, -1); ds(c, "try_convert", io_s_try_convert, 1);
    define_module_function(c, vmr.m_kernel.get(), "select", io_s_select, -1);
    define_module_function(c, vmr.m_kernel.get(), "open", k_open, -1);
    for (n, v) in [("SEEK_SET", 0), ("SEEK_CUR", 1), ("SEEK_END", 2), ("SEEK_DATA", 3), ("SEEK_HOLE", 4), ("READABLE", 1), ("PRIORITY", 2), ("WRITABLE", 4)] { const_set(c, io, intern(n.as_bytes()), Value::fix(v)); }
    let wr = define_module_under(c, io, "WaitReadable");
    let ww = define_module_under(c, io, "WaitWritable");
    let eagain = crate::builtins::exception::errno_class(c, 11);
    const_set(c, vmr.m_errno.get(), intern(b"EWOULDBLOCK"), eagain);
    let e1 = define_class_under(c, io, "EAGAINWaitReadable", eagain); include_module(c, e1, wr);
    let e2 = define_class_under(c, io, "EAGAINWaitWritable", eagain); include_module(c, e2, ww);
    const_set(c, io, intern(b"EWOULDBLOCKWaitReadable"), e1);
    const_set(c, io, intern(b"EWOULDBLOCKWaitWritable"), e2);
    crate::builtins::file::init(c);
    // IO#path of the standard streams is "<STDOUT>" etc.
    let std_io = |fd, p: &[u8], r, w| { let mut o = opened(fd, p, r, w); o.has_path = true; o.sync = fd == 2; o };
    let so = c.alloc(io, Body::Data(Box::new(std_io(1, b"<STDOUT>", false, true))));
    let se = c.alloc(io, Body::Data(Box::new(std_io(2, b"<STDERR>", false, true))));
    let si = c.alloc(io, Body::Data(Box::new(std_io(0, b"<STDIN>", true, false))));
    vmr.stdout.set(so); vmr.stderr.set(se); vmr.stdin.set(si);
    const_set(c, vmr.c_object.get(), intern(b"STDOUT"), so);
    const_set(c, vmr.c_object.get(), intern(b"STDERR"), se);
    const_set(c, vmr.c_object.get(), intern(b"STDIN"), si);
    vmr.globals.borrow_mut().insert(intern(b"$stdout"), so);
    vmr.globals.borrow_mut().insert(intern(b"$stderr"), se);
    vmr.globals.borrow_mut().insert(intern(b"$stdin"), si);
    for (a, b) in crate::builtins::kernel::GVAR_SYNONYMS { vmr.global_aliases.borrow_mut().insert(crate::symbol::intern_str(a), crate::symbol::intern_str(b)); }
    let rs = c.str_new_frozen(b"\n");
    vmr.globals.borrow_mut().insert(intern(b"$/"), rs);
    let _ = s::puts;
}
