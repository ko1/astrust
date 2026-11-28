// StringIO 3.2.0: a port of ext/stringio/stringio.c, with IO::generic_readable / IO::generic_writable.
// As in CRuby, a StringIO holds its stream state in a shared struct (`SState`, here a hidden Data
// object) so that dup / initialize_copy share position and mode; the readable / writable bits that
// close_read / close_write clear are per object (`RStrIO`).
#![forbid(unsafe_code)]
use crate::array::*;
use crate::builtins::encoding as en;
use crate::builtins::kernel::inspect_str;
use crate::builtins::numeric_methods::num_to_long;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::string::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::{cfa, cfa_pairs};
use crate::args::Rooted;
use crate::vm::*;
use crate::gc::PRECISE;

const FM_R: u32 = 1;
const FM_W: u32 = 2;
const FM_RW: u32 = 3;
const FM_APPEND: u32 = 0x40;
const FM_TRUNC: u32 = 0x800;
const FM_BOM: u32 = 0x100000;

#[derive(Clone, Copy)]
pub struct SState { string: Value, enc: Option<u8>, pos: i64, lineno: i64, flags: u32 }
impl RData for SState {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.string); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
/// The StringIO object: its shared state (NIL until initialize) and its own open bits.
pub struct RStrIO { inner: Value, rd: bool, wr: bool }
impl RData for RStrIO {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.inner); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

fn nb() -> Blk<'static> { Blk::NONE }
fn hidden_mark() -> Sym { intern(b"__strio") }
fn errno_exc(c: &mut Ctx, name: &str, msg: Option<&str>) -> Esc {
    let no = if name == "EINVAL" { 22 } else { 13 };
    let k = crate::builtins::exception::errno_class(c, no);
    let base = crate::builtins::exception::errno_text(Value::fix(no));
    let m = match msg { Some(m) => format!("{} - {}", base, m), None => base };
    let e = make_exception(c, k, &m);
    ivar_set_raw(c, e, s::errno, Value::fix(no));
    raise_exc(c, e)
}
fn error_inval<T>(c: &mut Ctx, msg: Option<&str>) -> Result<T, Esc> { Err(errno_exc(c, "EINVAL", msg)) }
fn eof_error<T>(c: &mut Ctx) -> Result<T, Esc> { err(c, c.vm().c_eof_error.get(), "end of file reached") }

/// check_strio: the object's payload, or TypeError.
fn strio_parts(c: &mut Ctx, v: Value) -> Result<(Value, bool, bool), Esc> {
    match c.data::<RStrIO>(v) {
        Some(o) => Ok((o.inner, o.rd, o.wr)),
        None => type_err(c, format!("wrong argument type {} (expected strio)", class_path(c, real_class_of(c, v)))),
    }
}
fn obj_mut(c: &mut Ctx, v: Value) -> &mut RStrIO { c.data_mut::<RStrIO>(v).expect("a StringIO") }
/// get_strio (StringIO(obj)): frozen check, type check, initialized.
fn strio(c: &mut Ctx, v: Value) -> Result<SState, Esc> {
    // v parked: check_frozen may warn (a chilled String) and so collect
    c.park(1, |c, q| {
        q.set(0, v);
        check_frozen(c, q.get(0))?;
        let (inner, _, _) = strio_parts(c, q.get(0))?;
        if inner == NIL { return err(c, c.vm().c_io_error.get(), "uninitialized stream"); }
        Ok(*c.data::<SState>(inner).expect("strio state"))
    })
}
fn st_mut(c: &mut Ctx, v: Value) -> &mut SState {
    let inner = c.data::<RStrIO>(v).expect("a StringIO").inner;
    c.data_mut::<SState>(inner).expect("strio state")
}
fn mode_set(c: &mut Ctx, v: Value, bit: u32) -> bool {
    let (inner, rd, wr) = match c.data::<RStrIO>(v) { Some(o) => (o.inner, o.rd, o.wr), None => return false };
    let objbit = if bit == FM_R { rd } else { wr };
    objbit && inner != NIL && c.data::<SState>(inner).is_some_and(|s| s.flags & bit != 0)
}
fn readable(c: &mut Ctx, v: Value) -> Result<SState, Esc> {
    c.park(1, |c, q| {
        q.set(0, v);
        let p = strio(c, q.get(0))?;
        if !mode_set(c, q.get(0), FM_R) { return err(c, c.vm().c_io_error.get(), "not opened for reading"); }
        Ok(p)
    })
}
fn writable(c: &mut Ctx, v: Value) -> Result<SState, Esc> {
    c.park(1, |c, q| {
        q.set(0, v);
        let p = strio(c, q.get(0))?;
        if !mode_set(c, q.get(0), FM_W) { return err(c, c.vm().c_io_error.get(), "not opened for writing"); }
        Ok(p)
    })
}
fn closed(c: &mut Ctx, v: Value) -> bool { !mode_set(c, v, FM_R) && !mode_set(c, v, FM_W) }
fn check_modifiable(c: &mut Ctx, p: &SState) -> Result<(), Esc> {
    if p.string != NIL && is_frozen(p.string) { return err(c, c.vm().c_io_error.get(), "not modifiable string"); }
    Ok(())
}
fn slen(c: &Ctx, p: &SState) -> i64 { if p.string == NIL { 0 } else { c.str_bytes(p.string).len() as i64 } }
fn outside(c: &Ctx, p: &SState, pos: i64) -> bool { p.string == NIL || pos >= slen(c, p) }
fn eos(c: &Ctx, p: &SState) -> bool { outside(c, p, p.pos) }
fn get_enc(c: &Ctx, p: &SState) -> Option<u8> { p.enc.or_else(|| if p.string != NIL { Some(c.str_enc(p.string)) } else { None }) }
fn enc_or_default(e: Option<u8>) -> u8 { e.unwrap_or_else(en::default_external) }
/// strio_substr
fn substr(c: &mut Ctx, p: &SState, pos: i64, len: i64, enc: u8) -> Value {
    let rlen = slen(c, p) - pos;
    let len = len.min(rlen).max(0);
    if len == 0 { return c.str_new_enc(b"", enc); }
    let b = c.str_bytes(p.string)[pos as usize..(pos + len) as usize].to_vec();
    c.str_from_vec_enc(b, enc)
}
fn is_7bit(c: &Ctx, s: Value) -> bool { en::ascii_compat(c.str_enc(s)) && is_ascii(c.str_bytes(s)) }
/// rb_str_conv_enc: `s` converted to `to`, or `s` itself when that fails.
fn conv_enc(c: &mut Ctx, s: Value, from: u8, to: u8) -> Value {
    if from == to { return s; }
    if is_7bit(c, s) && en::ascii_compat(to) { let b = c.str_bytes(s).to_vec(); return c.str_from_vec_enc(b, to); }
    match crate::builtins::econv::convert_string(en::enc_name(from), en::enc_name(to), c.str_bytes(s)) {
        Some(b) => c.str_from_vec_enc(b, to),
        None => s,
    }
}
/// rb_enc_cr_str_buf_cat of `data` (in `denc`) onto the stream's String.
fn cat_enc(c: &mut Ctx, target: Value, data: &[u8], denc: u8) -> Result<(), Esc> {
    let tenc = c.str_enc(target);
    let mut res = tenc;
    if tenc != denc {
        let t7 = is_7bit(c, target);
        let d7 = en::ascii_compat(denc) && is_ascii(data);
        if !t7 && !d7 { return Err(en::compat_error(c, tenc, denc)); }
        if t7 && !d7 { res = denc; }
    }
    let r = c.str_modify(target)?;
    r.b.extend_from_slice(data);
    r.set_enc(res);
    Ok(())
}

pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    let mut p = klass;
    while p != NIL && !ivar_defined(c, p, hidden_mark()) {
        let mut s2 = c.class(p).superclass;
        while s2 != NIL && c.class(s2).is_module { s2 = c.class(s2).superclass; }
        p = s2;
    }
    if p == NIL { return Ok(None); }
    Ok(Some(c.alloc(klass, Body::Data(Box::new(RStrIO { inner: NIL, rd: false, wr: false })))))
}
pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if c.data::<RStrIO>(v).is_none() { return Ok(None); }
    Ok(Some(c.alloc(real_class_of(c, v), Body::Data(Box::new(RStrIO { inner: NIL, rd: false, wr: false })))))
}
fn new_state(c: &mut Ctx) -> Value {
    let k = c.vm().c_object.get();
    c.alloc(k, Body::Data(Box::new(SState { string: NIL, enc: None, pos: 0, lineno: 0, flags: 0 })))
}

// ---- construction -----------------------------------------------------------------------------

cfa!(sio_initialize, |c, a, _b| {
    let (inner, _, _) = strio_parts(c, a.recv().v(c))?;
    if inner == NIL { let n = new_state(c); obj_mut(c, a.recv().v(c)).inner = n; }
    strio_init(c, a.recv(), a)
});
/// detect_bom: (encoding, BOM length)
fn detect_bom(b: &[u8]) -> Option<(u8, i64)> {
    let f = |n: &str| en::find_enc(n.as_bytes());
    match b {
        [0xef, 0xbb, 0xbf, ..] => Some((ENC_UTF8, 3)),
        [0xfe, 0xff, ..] => Some((f("UTF-16BE")?, 2)),
        [0xff, 0xfe, 0, 0, ..] => Some((f("UTF-32LE")?, 4)),
        [0xff, 0xfe, ..] => Some((f("UTF-16LE")?, 2)),
        [0, 0, 0xfe, 0xff, ..] => Some((f("UTF-32BE")?, 4)),
        _ => None,
    }
}
fn set_encoding_by_bom(c: &mut Ctx, slf: Value) -> Option<u8> {
    let p = *st_mut(c, slf);
    let found = if p.string == NIL { None } else { detect_bom(c.str_bytes(p.string)) };
    if let Some((e, l)) = found {
        st_mut(c, slf).pos = l;
        if p.flags & FM_W != 0 { c.rstring_mut(p.string).set_enc(e); }
    }
    st_mut(c, slf).enc = found.map(|x| x.0);
    found.map(|x| x.0)
}
fn strio_init(c: &mut Ctx, slf: impl Rooted, a: crate::args::Args<'_>) -> RV {
    let (pos, kw) = a.kw_split(c);
    pos.check_argc(c, 0, 2)?;
    // the arguments are read from their slots where used (parse_mode and the lookups collect)
    let vmode_nil = pos.len() < 2 || pos.arg(1).v(c) == NIL;
    let vmode = if pos.len() > 1 { pos.arg(1).v(c) } else { NIL };
    let om = crate::builtins::io::parse_mode(c, &[vmode], kw.map(|k| k.v(c)))?;
    let mode_given = !vmode_nil || match kw { Some(h) => crate::hash::hash_get_opt(c, h.v(c), sym_value("mode"))?.is_some_and(|m| m != NIL), None => false };
    let acc = om.flags & 3;
    let mut flags = if acc == 0 { FM_R } else if acc == 1 { FM_W } else { FM_RW };
    if om.flags & 0o2000 != 0 { flags |= FM_APPEND; }
    if om.flags & 0o1000 != 0 { flags |= FM_TRUNC; }
    if om.bom { flags |= FM_BOM; }
    let conv_enc = match om.encs { Some((e, _)) => e, None if om.bin => Some(ENC_BINARY), None => en::default_internal().filter(|&i| i != en::default_external()) };
    let mut string = if pos.is_empty() { NIL } else { pos.arg(0).v(c) };
    if string != NIL { string = expect_str(c, string)?; }
    else if pos.is_empty() { string = c.str_new_enc(b"", en::default_external()); }
    if string != NIL && is_frozen(string) {
        if flags & FM_W != 0 { return Err(errno_exc(c, "EACCES", None)); }
    } else if !mode_given { flags |= FM_W; }
    if string != NIL && flags & FM_TRUNC != 0 { c.str_modify(string)?.b.clear(); }
    let enc = if pos.len() == 1 && string != NIL { Some(c.str_enc(string)) } else { conv_enc };
    *st_mut(c, slf.v(c)) = SState { string, enc, pos: 0, lineno: 0, flags };
    if flags & FM_BOM != 0 { set_encoding_by_bom(c, slf.v(c)); }
    let o = obj_mut(c, slf.v(c));
    o.rd = flags & FM_R != 0; o.wr = flags & FM_W != 0;
    Ok(slf.v(c))
}
fn class_new(c: &mut Ctx, klass: Value, a: crate::args::Args<'_>) -> RV {
    let o = crate::builtins::object::alloc_instance(c, klass)?;
    // the new object is parked across #initialize; the arguments are read from their slots after the allocation
    crate::args::rooted(c, o, |c, r| {
        let v = a.vals(c);
        funcall_kw(c, r.v(c), s::initialize, &v, nb(), kw_arg(c, &v).is_some())?;
        Ok(r.v(c))
    })
}
cfa!(sio_s_new, |c, a, blk| {
    if !blk.is_null() {
        let n = class_path(c, a.recv().v(c));
        let loc = backtrace_lines(c, 0).first().map(|l| l.split(":in ").next().unwrap_or("").to_string()).unwrap_or_default();
        crate::builtins::kernel::warning_write(c, format!("{}: warning: {}::new() does not take block; use {}::open() instead\n", loc, n, n).as_bytes())?;
    }
    class_new(c, a.recv().v(c), a)
});
cfa!(sio_s_open, |c, a, blk| {
    let o = class_new(c, a.recv().v(c), a)?;
    if blk.is_null() { return Ok(o); }
    // the object (0) and the block's result (1) are parked: the block runs Ruby
    c.park(2, |c, q| {
        q.set(0, o);
        let r = yield1(c, blk, q.get(0));
        if let Ok(v) = r { q.set(1, v); }
        // strio_finalize (rb_ensure)
        if let Ok(_) = strio(c, q.get(0)) { let p = st_mut(c, q.get(0)); p.string = NIL; p.flags &= !FM_RW; }
        match r { Ok(_) => Ok(q.get(1)), Err(e) => Err(e) }
    })
});

// ---- trivial / state ----------------------------------------------------------------------------

cfa!(sio_false, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(FALSE) });
cfa!(sio_nil, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(NIL) });
cfa!(sio_self, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(_a.recv().v(c)) });
cfa!(sio_zero, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(Value::fix(0)) });
cfa!(sio_first, |c, a, _b| { strio(c, a.recv().v(c))?; Ok(a.arg(0).v(c)) });
cfa!(sio_true, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(TRUE) });
cfa!(sio_fcntl, |c, _a, _b| {
    strio(c, _a.recv().v(c))?;
    err(c, c.vm().c_not_impl_error.get(), "fcntl() function is unimplemented on this machine")
});
cfa!(sio_string, |c, _a, _b| Ok(strio(c, _a.recv().v(c))?.string));
cfa!(sio_set_string, |c, a, _b| {
    strio(c, a.recv().v(c))?;
    st_mut(c, a.recv().v(c)).flags &= !FM_RW;
    let s2 = expect_str(c, a.arg(0).v(c))?;
    let p = st_mut(c, a.recv().v(c));
    p.flags = if is_frozen(s2) { FM_R } else { FM_RW };
    p.pos = 0; p.lineno = 0; p.string = s2;
    Ok(s2)
});
cfa!(sio_close, |c, _a, _b| { strio(c, _a.recv().v(c))?; let o = obj_mut(c, _a.recv().v(c)); o.rd = false; o.wr = false; Ok(NIL) });
cfa!(sio_close_read, |c, _a, _b| {
    let p = strio(c, _a.recv().v(c))?;
    if p.flags & FM_R == 0 { return err(c, c.vm().c_io_error.get(), "closing non-duplex IO for reading"); }
    obj_mut(c, _a.recv().v(c)).rd = false; Ok(NIL)
});
cfa!(sio_close_write, |c, _a, _b| {
    let p = strio(c, _a.recv().v(c))?;
    if p.flags & FM_W == 0 { return err(c, c.vm().c_io_error.get(), "closing non-duplex IO for writing"); }
    obj_mut(c, _a.recv().v(c)).wr = false; Ok(NIL)
});
cfa!(sio_closed, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(Value::bool(closed(c, _a.recv().v(c)))) });
cfa!(sio_closed_read, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(Value::bool(!mode_set(c, _a.recv().v(c), FM_R))) });
cfa!(sio_closed_write, |c, _a, _b| { strio(c, _a.recv().v(c))?; Ok(Value::bool(!mode_set(c, _a.recv().v(c), FM_W))) });
/// strio_to_read: readable and not at the end.
fn to_read(c: &mut Ctx, slf: Value) -> Result<Option<SState>, Esc> { let p = readable(c, slf)?; Ok(if eos(c, &p) { None } else { Some(p) }) }
cfa!(sio_eof, |c, _a, _b| Ok(Value::bool(to_read(c, _a.recv().v(c))?.is_none())));
cfa!(sio_copy, |c, a, _b| {
    let orig = a.arg(0);
    if c.data::<RStrIO>(orig.v(c)).is_none() {
        let r = if orig.v(c).is_heap() && respond_to(c, orig.v(c), intern(b"to_strio"), true) { funcall(c, orig.v(c), intern(b"to_strio"), &[], nb())? } else { NIL };
        if c.data::<RStrIO>(r).is_none() {
            let from = crate::builtins::kernel::class_name_for_err(c, orig.v(c));
            if r == NIL && !(orig.v(c).is_heap() && respond_to(c, orig.v(c), intern(b"to_strio"), true)) { return type_err(c, format!("no implicit conversion of {} into StringIO", from)); }
            return type_err(c, format!("can't convert {} into StringIO ({}#to_strio gives {})", class_path(c, real_class_of(c, orig.v(c))), class_path(c, real_class_of(c, orig.v(c))), class_path(c, real_class_of(c, r))));
        }
        // the conversion's result is parked
        return crate::args::rooted(c, r, |c, rr| sio_copy_from(c, a.recv(), rr));
    }
    sio_copy_from(c, a.recv(), orig)
});
fn sio_copy_from(c: &mut Ctx, slf: impl Rooted, orig: impl Rooted) -> RV {
    if orig.v(c) == slf.v(c) { return Ok(slf.v(c)); }
    strio(c, orig.v(c))?;
    strio_parts(c, slf.v(c))?;
    let (inner, rd, wr) = strio_parts(c, orig.v(c))?;
    let o = obj_mut(c, slf.v(c));
    o.inner = inner; o.rd = rd; o.wr = wr;
    Ok(slf.v(c))
}
cfa!(sio_lineno, |c, _a, _b| Ok(Value::fix(strio(c, _a.recv().v(c))?.lineno)));
cfa!(sio_set_lineno, |c, a, _b| { strio(c, a.recv().v(c))?; let n = num_to_long(c, a.arg(0).v(c))?; st_mut(c, a.recv().v(c)).lineno = n; Ok(a.arg(0).v(c)) });
cfa!(sio_binmode, |c, _a, _b| {
    let p = strio(c, _a.recv().v(c))?;
    st_mut(c, _a.recv().v(c)).enc = Some(ENC_BINARY);
    if mode_set(c, _a.recv().v(c), FM_W) && p.string != NIL { c.rstring_mut(p.string).set_enc(ENC_BINARY); }
    Ok(_a.recv().v(c))
});
cfa!(sio_reopen, |c, a, b| {
    check_frozen(c, a.recv().v(c))?;
    if a.len() == 1 && !is_string(a.arg(0).v(c)) { return sio_copy(c, a.recv().v(c), &a.vals(c), b); }
    strio(c, a.recv().v(c))?;
    strio_init(c, a.recv(), a)
});
cfa!(sio_pos, |c, _a, _b| Ok(Value::fix(strio(c, _a.recv().v(c))?.pos)));
cfa!(sio_set_pos, |c, a, _b| {
    strio(c, a.recv().v(c))?;
    let p = num_to_long(c, a.arg(0).v(c))?;
    if p < 0 { return error_inval(c, None); }
    st_mut(c, a.recv().v(c)).pos = p;
    Ok(a.arg(0).v(c))
});
cfa!(sio_rewind, |c, _a, _b| { strio(c, _a.recv().v(c))?; let p = st_mut(c, _a.recv().v(c)); p.pos = 0; p.lineno = 0; Ok(Value::fix(0)) });
cfa!(sio_seek, |c, a, _b| {
    strio(c, a.recv().v(c))?;
    a.check_argc(c, 1, 2)?;
    let amount = num_to_long(c, a.arg(0).v(c))?;
    if closed(c, a.recv().v(c)) { return err(c, c.vm().c_io_error.get(), "closed stream"); }
    let whence = match a.get(1) { Some(w) if w.v(c) != NIL => num_to_long(c, w.v(c))?, _ => 0 };
    let p = strio(c, a.recv().v(c))?;
    let offset = match whence { 0 => 0, 1 => p.pos, 2 => slen(c, &p), _ => return error_inval(c, Some("invalid whence")) };
    if amount > i64::MAX - offset || amount + offset < 0 { return error_inval(c, None); }
    st_mut(c, a.recv().v(c)).pos = amount + offset;
    Ok(Value::fix(0))
});

// ---- reading --------------------------------------------------------------------------------

cfa!(sio_each_byte, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_byte"), &a.vals(c), NIL); }
    while let Some(p) = to_read(c, a.recv().v(c))? {
        let x = c.str_bytes(p.string)[p.pos as usize];
        st_mut(c, a.recv().v(c)).pos += 1;
        yield1(c, blk, Value::fix(x as i64))?;
    }
    Ok(a.recv().v(c))
});
cfa!(sio_getc, |c, _a, _b| {
    let p = readable(c, _a.recv().v(c))?;
    if eos(c, &p) { return Ok(NIL); }
    let enc = enc_or_default(get_enc(c, &p));
    let b = c.str_bytes(p.string);
    let l = en::mbclen(enc, b, p.pos as usize).min(b.len() - p.pos as usize).max(1);
    let ch = b[p.pos as usize..p.pos as usize + l].to_vec();
    st_mut(c, _a.recv().v(c)).pos += l as i64;
    Ok(c.str_from_vec_enc(ch, enc))
});
cfa!(sio_getbyte, |c, _a, _b| {
    let p = readable(c, _a.recv().v(c))?;
    if eos(c, &p) { return Ok(NIL); }
    let x = c.str_bytes(p.string)[p.pos as usize];
    st_mut(c, _a.recv().v(c)).pos += 1;
    Ok(Value::fix(x as i64))
});
/// strio_unget_bytes; `cp` None: the stream's own String (copied after it is resized).
fn unget_bytes(c: &mut Ctx, slf: Value, cp: Option<&[u8]>, cl: usize) -> RV {
    c.park(1, |c, q| {
    q.set(0, slf);
    let pos0 = st_mut(c, q.get(0)).pos as usize;
    room(c, pos0.saturating_add(cl))?;
    let p = *st_mut(c, q.get(0));   // read again: room may collect
    let pos = p.pos as usize;
    let r = c.str_modify(p.string)?;
    let len = r.b.len();
    let npos;
    if cl > pos {
        let mut nb2 = r.b[..cl.min(len)].to_vec();
        nb2.resize(cl, 0);
        if pos < len { nb2.extend_from_slice(&r.b[pos..]); }
        r.set_bytes(nb2.into());
        npos = 0;
    } else {
        if pos > len { r.b.resize(pos, 0); }
        npos = pos - cl;
    }
    let src: Vec<u8> = match cp { Some(b) => b.to_vec(), None => r.b[..cl].to_vec() };
    r.b[npos..npos + cl].copy_from_slice(&src);
    st_mut(c, q.get(0)).pos = npos as i64;
    Ok(NIL)
    })
}
cfa!(sio_ungetc, |c, a, _b| {
    let p = readable(c, a.recv().v(c))?;
    check_modifiable(c, &p)?;
    if p.string == NIL || a.arg(0).v(c) == NIL { return Ok(NIL); }
    let x = a.arg(0);
    if x.v(c).is_fixnum() || (x.v(c).is_heap() && matches!(c.body_of(x.v(c)), Body::Bignum(_))) {
        let cc = num_to_long(c, x.v(c))?;
        if cc < i32::MIN as i64 || cc > i32::MAX as i64 { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'int'", cc, if cc < 0 { "small" } else { "big" })); }
        let ps = strio(c, a.recv().v(c))?.string;   // read again: to_int may collect
        let enc = c.str_enc(ps);
        let cp = cc as u32;
        // rb_enc_codelen + rb_enc_mbcput (UTF-8's 0xfe / 0xff are one byte), rb_enc_uint_chr's error otherwise
        let wide = !en::is_single_byte(enc) && en::kind(enc) != en::EK::Utf8;
        let bs = if en::kind(enc) == en::EK::Utf8 && cp >= 0xffff_fffe { vec![cp as u8] } else if let Some(bs) = if wide { en::onig_mbcput(enc, cp) } else { en::code_to_bytes(enc, cp).filter(|_| !(en::is_single_byte(enc) && cp > 0xff)) } { bs } else {
            let m = match crate::builtins::numeric_methods::enc_chr(enc, cp as u64) {
                Err(true) => format!("{} out of char range", cp),
                _ => format!("invalid codepoint 0x{:X} in {}", cp, en::enc_name(enc)),
            };
            return err(c, c.vm().c_range_error.get(), m);
        };
        return unget_bytes(c, a.recv().v(c), Some(&bs), bs.len());
    }
    let s2 = expect_str(c, x.v(c))?;
    if c.str_bytes(s2).is_empty() { return Ok(NIL); }
    c.park(1, |c, q| {
        q.set(0, s2);
        let ps = strio(c, a.recv().v(c))?.string;
        let (enc, enc2) = (c.str_enc(ps), c.str_enc(q.get(0)));
        if enc != enc2 && enc != ENC_BINARY { let n = conv_enc(c, q.get(0), enc2, enc); q.set(0, n); }
        unget_string(c, a.recv().v(c), q.get(0))?;
        Ok(NIL)
    })
});
fn unget_string(c: &mut Ctx, slf: Value, s2: Value) -> RV {
    let cl = c.str_bytes(s2).len();
    if cl == 0 { return Ok(NIL); }
    if s2 == st_mut(c, slf).string { return unget_bytes(c, slf, None, cl); }
    let b = c.str_bytes(s2).to_vec();
    unget_bytes(c, slf, Some(&b), cl)
}
cfa!(sio_ungetbyte, |c, a, _b| {
    let p = readable(c, a.recv().v(c))?;
    check_modifiable(c, &p)?;
    if p.string == NIL || a.arg(0).v(c) == NIL { return Ok(NIL); }
    let x = a.arg(0);
    if x.v(c).is_fixnum() || (x.v(c).is_heap() && matches!(c.body_of(x.v(c)), Body::Bignum(_))) {
        let v = funcall(c, x.v(c), intern(b"&"), &[Value::fix(0xff)], nb())?;
        let b = (num_to_long(c, v)? & 0xff) as u8;
        return unget_bytes(c, a.recv().v(c), Some(&[b]), 1);
    }
    let s2 = expect_str(c, x.v(c))?;
    unget_string(c, a.recv().v(c), s2)
});
cfa!(sio_readchar, |c, _a, _b| {
    let r = funcall(c, _a.recv().v(c), intern(b"getc"), &[], nb())?;
    if r == NIL { return eof_error(c); }
    Ok(r)
});
cfa!(sio_readbyte, |c, _a, _b| {
    let r = funcall(c, _a.recv().v(c), intern(b"getbyte"), &[], nb())?;
    if r == NIL { return eof_error(c); }
    Ok(r)
});
cfa!(sio_each_char, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_char"), &a.vals(c), NIL); }
    loop { let ch = sio_getc(c, a.recv().v(c), &[], nb())?; if ch == NIL { break; } yield1(c, blk, ch)?; }
    Ok(a.recv().v(c))
});
cfa!(sio_each_codepoint, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_codepoint"), &a.vals(c), NIL); }
    let p = readable(c, a.recv().v(c))?;
    let enc = enc_or_default(get_enc(c, &p));
    while let Some(p) = to_read(c, a.recv().v(c))? {
        let b = c.str_bytes(p.string);
        let i = p.pos as usize;
        let Some(n) = en::precise_len(enc, b, i) else { return arg_err(c, format!("invalid byte sequence in {}", en::enc_name(enc))) };
        let cp = en::char_code(enc, &b[i..i + n]);
        st_mut(c, a.recv().v(c)).pos += n as i64;
        yield1(c, blk, Value::fix(cp as i64))?;
    }
    Ok(a.recv().v(c))
});

struct GetlineArg { rs: Value, limit: i64, chomp: bool }
fn check_string_type(c: &mut Ctx, v: Value) -> RV {
    if is_string(v) { return Ok(v); }
    if v.is_heap() && respond_to(c, v, s::to_str, true) { return expect_str(c, v); }
    Ok(NIL)
}
fn prepare_getline_args(c: &mut Ctx, a: crate::args::Args<'_>) -> Result<GetlineArg, Esc> {
    let (pos, kw) = a.kw_split(c);
    pos.check_argc(c, 0, 2)?;
    // slots: $/ and the separator being chosen (each conversion may collect; the arguments are read from their slots)
    c.park(2, |c, q| {
        let rs_g = gvar_get_rs(c)?;
        q.set(0, rs_g);
        q.set(1, rs_g);
        let mut limit = -1;
        let respect_chomp = pos.is_empty() || pos.arg(0).v(c) != NIL;
        match pos.len() {
            1 => {
                q.set(1, pos.arg(0).v(c));
                if q.get(1) != NIL && !is_string(q.get(1)) {
                    let t = check_string_type(c, pos.arg(0).v(c))?;
                    if t == NIL { limit = num_to_long(c, pos.arg(0).v(c))?; q.set(1, q.get(0)); } else { q.set(1, t); }
                }
            }
            2 => {
                q.set(1, pos.arg(0).v(c));
                if q.get(1) != NIL { let r = expect_str(c, pos.arg(0).v(c))?; q.set(1, r); }
                if pos.arg(1).v(c) != NIL { limit = num_to_long(c, pos.arg(1).v(c))?; }
            }
            _ => {}
        }
        let p = *st_mut(c, a.recv().v(c));
        if p.string != NIL && q.get(1) != NIL {
            let enc_rs = c.str_enc(q.get(1));
            let enc_io = enc_or_default(get_enc(c, &p));
            if enc_rs != enc_io && (!is_7bit(c, q.get(1)) || (!c.str_bytes(q.get(1)).is_empty() && !en::ascii_compat(enc_io))) {
                if q.get(1) == q.get(0) {
                    let n = match en::code_to_bytes(enc_io, b'\n' as u32) { Some(b) => c.str_from_vec_enc(b, enc_io), None => c.str_new_enc(b"\n", enc_io) };
                    q.set(1, n);
                } else {
                    return arg_err(c, format!("encoding mismatch: {} IO with {} RS", en::enc_name(enc_io), en::enc_name(enc_rs)));
                }
            }
        }
        let mut chomp = false;
        if let Some(h) = kw {
            let keys: Vec<Value> = c.hash_pairs(h.v(c)).into_iter().map(|p| p.0).collect();
            if let Some(k) = keys.into_iter().find(|&k| k != sym_value("chomp")) { let ks = inspect_str(c, k)?; return arg_err(c, format!("unknown keyword: {}", ks)); }
            if let Some(v) = crate::hash::hash_get_opt(c, h.v(c), sym_value("chomp"))? { if respect_chomp { chomp = v.truthy(); } }
        }
        Ok(GetlineArg { rs: q.get(1), limit, chomp })
    })
}
fn gvar_get_rs(c: &mut Ctx) -> RV { crate::builtins::kernel::gvar_get(c, intern(b"$/")) }
fn chomp_newline_width(b: &[u8], s: usize, e: usize) -> usize {
    if e > s && b[e - 1] == b'\n' { if e - 1 > s && b[e - 2] == b'\r' { return 2; } return 1; }
    0
}
/// strio_getline
fn getline(c: &mut Ctx, slf: impl Rooted, arg: &GetlineArg) -> RV {
    let p = *st_mut(c, slf.v(c));
    if p.string == NIL || p.pos >= slen(c, &p) { return Ok(NIL); }
    let enc = enc_or_default(get_enc(c, &p));
    let b = c.str_bytes(p.string).to_vec();
    let mut s = p.pos as usize;
    let mut e = b.len();
    if arg.limit > 0 && (arg.limit as usize) < e - s {
        let lim = s + arg.limit as usize;
        let offs = char_offsets_of(&b[s..], enc);
        e = offs.iter().map(|&o| o + s).find(|&o| o >= lim).unwrap_or(e);
    }
    let mut w = 0usize;
    let str;
    if arg.rs == NIL {
        if arg.chomp { w = chomp_newline_width(&b, s, e); }
        str = substr(c, &p, p.pos, (e - s - w) as i64, enc);
    } else {
        let rsb = c.str_bytes(arg.rs).to_vec();
        let n = rsb.len();
        if n == 0 {
            let mut q = s;
            while b[q] == b'\n' { q += 1; if q == e { return Ok(NIL); } }
            s = q;
            let mut paragraph_end = None;
            while let Some(off) = b[q..e].iter().position(|&x| x == b'\n') {
                q += off + 1;
                if !((q < e && b[q] == b'\n') || (q + 1 < e && b[q] == b'\r' && b[q + 1] == b'\n')) { continue; }
                paragraph_end = Some(q - if q >= 2 && b[q - 2] == b'\r' { 2 } else { 1 });
                while (q < e && b[q] == b'\n') || (q + 1 < e && b[q] == b'\r' && b[q + 1] == b'\n') { q += if b[q] == b'\r' { 2 } else { 1 }; }
                e = q;
                break;
            }
            if arg.chomp { if let Some(pe) = paragraph_end { w = e - pe; } }
            str = substr(c, &p, s as i64, (e - s - w) as i64, enc);
        } else if n == 1 {
            if let Some(off) = b[s..e].iter().position(|&x| x == rsb[0]) {
                let q = s + off;
                e = q + 1;
                w = if arg.chomp { (q > s && b[q - 1] == b'\r') as usize + 1 } else { 0 };
            }
            str = substr(c, &p, p.pos, (e - s - w) as i64, enc);
        } else {
            if n < e - s + arg.chomp as usize {
                if e - s < 1024 || n == e - s {
                    let mut q = s;
                    while q + n <= e {
                        if b[q..q + n] == rsb[..] { e = q + n; w = if arg.chomp { n } else { 0 }; break; }
                        q += 1;
                    }
                } else if let Some(off) = crate::builtins::string_methods::find_bytes(&b[s..e], &rsb, 0) {
                    e = s + off + if arg.chomp { 0 } else { n };
                }
            }
            str = substr(c, &p, p.pos, (e - s - w) as i64, enc);
        }
    }
    let m = st_mut(c, slf.v(c));
    m.pos = e as i64;
    m.lineno += 1;
    Ok(str)
}
fn set_last_line(c: &mut Ctx, v: Value) -> Result<(), Esc> { crate::builtins::kernel::gvar_set(c, intern(b"$_"), v)?; Ok(()) }
cfa!(sio_gets, |c, a, _b| {
    let p = readable(c, a.recv().v(c))?;
    let arg = prepare_getline_args(c, a)?;
    if arg.limit == 0 {
        if p.string == NIL { return Ok(NIL); }
        let e = enc_or_default(get_enc(c, &p));
        return Ok(c.str_new_enc(b"", e));
    }
    let r = getline(c, a.recv(), &arg)?;
    crate::args::rooted(c, r, |c, rr| { set_last_line(c, rr.v(c))?; Ok(rr.v(c)) })
});
cfa!(sio_readline, |c, a, _b| {
    let r = funcall_kw(c, a.recv().v(c), intern(b"gets"), &a.vals(c), nb(), kw_arg(c, &a.vals(c)).is_some())?;
    if r == NIL { return eof_error(c); }
    Ok(r)
});
cfa!(sio_each, |c, a, blk| {
    let p = readable(c, a.recv().v(c))?;
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_line"), &a.vals(c), NIL); }
    let arg = prepare_getline_args(c, a)?;
    if arg.limit == 0 { return arg_err(c, "invalid limit: 0 for each_line"); }
    // the separator String is parked: each line and the block allocate
    c.park(1, |c, q| {
        q.set(0, arg.rs);
        loop { let l = getline(c, a.recv(), &GetlineArg { rs: q.get(0), limit: arg.limit, chomp: arg.chomp })?; if l == NIL { break; } yield1(c, blk, l)?; }
        Ok(())
    })?;
    Ok(a.recv().v(c))
});
cfa!(sio_readlines, |c, a, _b| {
    let p = readable(c, a.recv().v(c))?;
    let arg = prepare_getline_args(c, a)?;
    if arg.limit == 0 { return arg_err(c, "invalid limit: 0 for readlines"); }
    // the separator String is parked first: the result Array and each line allocate
    c.park(1, |c, q| {
        q.set(0, arg.rs);
        crate::gc::result_slot(c, |c, s| {
            let out = c.ary_new();
            s.set(out);
            loop { let l = getline(c, a.recv(), &GetlineArg { rs: q.get(0), limit: arg.limit, chomp: arg.chomp })?; if l == NIL { break; } c.ary_push(s.get(), l); }
            Ok(s.get())
        })
    })
});
/// strio_read
fn read_impl(c: &mut Ctx, slf: impl Rooted, a: crate::args::Args<'_>) -> RV {
    readable(c, slf.v(c))?;
    if a.len() > 2 { return argc_err(c, a.len(), 0, 2); }
    // the buffer String (expect_str may have made it) is parked and the state is read again after each conversion
    c.park(1, |c, q| {
        let mut has_buf = false;
        let mut binary = false;
        let len: i64;
        if a.len() == 2 && a.arg(1).v(c) != NIL { let b = expect_str(c, a.arg(1).v(c))?; q.set(0, b); check_frozen(c, q.get(0))?; has_buf = true; }
        if !a.is_empty() && a.arg(0).v(c) != NIL {
            let l = num_to_long(c, a.arg(0).v(c))?;
            if l < 0 { return arg_err(c, format!("negative length {} given", l)); }
            let p = strio(c, slf.v(c))?;
            if eos(c, &p) {
                if has_buf { c.rstring_mut(q.get(0)).b.clear(); }
                return Ok(if l > 0 { NIL } else { c.str_new_enc(b"", ENC_BINARY) });
            }
            len = l; binary = true;
        } else {
            let p = strio(c, slf.v(c))?;
            if p.string == NIL { return Ok(NIL); }
            let total = slen(c, &p);
            if total <= p.pos {
                let enc = get_enc(c, &p);
                let r = if !has_buf { c.str_new_enc(b"", ENC_BINARY) } else { c.rstring_mut(q.get(0)).b.clear(); q.get(0) };
                if let Some(e) = enc { c.rstring_mut(r).set_enc(e); }
                return Ok(r);
            }
            len = total - p.pos;
        }
        let p = strio(c, slf.v(c))?;
        let r = if !has_buf {
            let enc = if binary { ENC_BINARY } else { enc_or_default(get_enc(c, &p)) };
            substr(c, &p, p.pos, len, enc)
        } else {
            let rest = slen(c, &p) - p.pos;
            let l = len.min(rest).max(0) as usize;
            let data = c.str_bytes(p.string)[p.pos as usize..p.pos as usize + l].to_vec();
            let se = c.str_enc(p.string);
            let r = c.rstring_mut(q.get(0));
            r.set_bytes(data.into());
            if !binary { r.set_enc(se); }
            q.get(0)
        };
        let n = c.str_bytes(r).len() as i64;
        st_mut(c, slf.v(c)).pos += n;
        Ok(r)
    })
}
cfa!(sio_read, |c, a, _b| read_impl(c, a.recv(), a));
cfa!(sio_pread, |c, a, _b| {
    a.check_argc(c, 2, 3)?;
    let len = num_to_long(c, a.arg(0).v(c))?;
    let off = num_to_long(c, a.arg(1).v(c))?;
    let has_buf = a.get(2).is_some_and(|b| b.v(c) != NIL);
    if len < 0 { let s2 = inspect_str(c, a.arg(0).v(c))?; return arg_err(c, format!("negative string size (or size too big): {}", s2)); }
    if len == 0 { return Ok(if !has_buf { c.str_new_enc(b"", ENC_BINARY) } else { a.arg(2).v(c) }); }
    if off < 0 { let s2 = inspect_str(c, a.arg(1).v(c))?; return error_inval(c, Some(&format!("pread: Invalid offset argument: {}", s2))); }
    let p = readable(c, a.recv().v(c))?;
    if outside(c, &p, off) { return eof_error(c); }
    if !has_buf { return Ok(substr(c, &p, off, len, ENC_BINARY)); }
    let buf = expect_str(c, a.arg(2).v(c))?;
    // buf is parked and the state read again: nothing below allocates, but the checks above did
    crate::args::rooted(c, buf, |c, bufr| {
        let p = strio(c, a.recv().v(c))?;
        let l = len.min(slen(c, &p) - off) as usize;
        let data = c.str_bytes(p.string)[off as usize..off as usize + l].to_vec();
        let r = c.str_modify(bufr.v(c))?;
        r.set_bytes(data.into()); r.set_enc(ENC_BINARY);
        Ok(bufr.v(c))
    })
});
cfa!(sio_sysread, |c, a, _b| {
    let r = funcall_kw(c, a.recv().v(c), intern(b"read"), &a.vals(c), nb(), kw_arg(c, &a.vals(c)).is_some())?;
    if r == NIL { return eof_error(c); }
    Ok(r)
});
cfa!(sio_read_nonblock, |c, a, _b| {
    let (pos, kw) = a.kw_split(c);
    pos.check_argc(c, 1, 2)?;
    let r = read_impl(c, a.recv(), pos)?;
    if r == NIL {
        if let Some(h) = kw { if crate::hash::hash_get_opt(c, h.v(c), sym_value("exception"))? == Some(FALSE) { return Ok(NIL); } }
        return eof_error(c);
    }
    Ok(r)
});

// ---- writing --------------------------------------------------------------------------------

/// strio_write
fn write_one(c: &mut Ctx, slf: impl Rooted, x: impl Rooted) -> Result<i64, Esc> {
    writable(c, slf.v(c))?;
    let s0 = if is_string(x.v(c)) { x.v(c) } else { crate::rt::srb_tostr(c, x.v(c))? };
    // the String to write (s2) is parked and the state is read again after it: srb_tostr / conv_enc collect
    crate::args::rooted(c, s0, |c, s2| {
        let p = strio(c, slf.v(c))?;
        let Some(enc) = get_enc(c, &p) else { return Ok(0) };
        let enc2 = c.str_enc(s2.v(c));
        if enc != enc2 && enc != ENC_BINARY && enc != ENC_ASCII {
            let conv = conv_enc(c, s2.v(c), enc2, enc);
            if conv == s2.v(c) && enc2 != ENC_BINARY && enc2 != ENC_ASCII && !(is_7bit(c, s2.v(c)) && en::ascii_compat(enc)) {
                return Err(en::compat_error(c, enc, enc2));
            }
            s2.set(conv);
        }
        let data = c.str_bytes(s2.v(c)).to_vec();
        let len = data.len();
        if len == 0 { return Ok(0); }
        let p = strio(c, slf.v(c))?;
        check_modifiable(c, &p)?;
        let olen = slen(c, &p);
        if p.flags & FM_APPEND != 0 { st_mut(c, slf.v(c)).pos = olen; }
        let pos = st_mut(c, slf.v(c)).pos;
        if pos == olen {
            let de = if enc == ENC_BINARY || enc2 == ENC_BINARY { enc } else { c.str_enc(s2.v(c)) };
            cat_enc(c, p.string, &data, de)?;
        } else {
            room(c, (pos as usize).saturating_add(len))?;
            let r = c.str_modify(p.string)?;
            let pu = pos as usize;
            if pu + len > r.b.len() { r.b.resize(pu + len, 0); }
            r.b[pu..pu + len].copy_from_slice(&data);
        }
        st_mut(c, slf.v(c)).pos += len as i64;
        Ok(len as i64)
    })
}
cfa!(sio_write, |c, a, _b| {
    let mut n = 0;
    for i in 0..a.len() { n += write_one(c, a.recv(), a.arg(i))?; }
    Ok(Value::fix(n))
});
cfa!(sio_putc, |c, a, _b| {
    let p = writable(c, a.recv().v(c))?;
    check_modifiable(c, &p)?;
    let ch = a.arg(0);
    let s2 = if is_string(ch.v(c)) {
        if p.string == NIL { return Ok(ch.v(c)); }
        let f = c.chars_of(ch.v(c)).into_iter().next().unwrap_or_default();
        let e = c.str_enc(ch.v(c));
        c.str_new_enc(&f, e)
    } else {
        let n = num_to_long(c, ch.v(c))? as u8;
        if p.string == NIL { return Ok(ch.v(c)); }
        c.str_new_enc(&[n], ENC_BINARY)
    };
    crate::args::rooted(c, s2, |c, r| write_one(c, a.recv(), r))?;
    Ok(ch.v(c))
});
/// rb_io_write: `io.write(str)`.
fn io_write(c: &mut Ctx, io: Value, s2: Value) -> RV { funcall(c, io, intern(b"write"), &[s2], nb()) }
/// rb_io_writev for a non-IO: one write call, or one per piece when #write takes one argument.
fn io_writev(c: &mut Ctx, io: Value, pieces: &[Value]) -> Result<(), Esc> {
    if pieces.len() > 1 {
        let me = lookup_method(c, class_of(io), intern(b"write"));
        if !me.is_null() && crate::builtins::proc::method_arity(c, me) == 1 {
            // the default build's machine-stack scan roots the pieces
            if PRECISE { return writev_each(c, io, pieces); }
            return c.park(1, |c, q| { q.set(0, io); for &x in pieces { io_write(c, q.get(0), x)?; } Ok(()) });
        }
    }
    funcall(c, io, intern(b"write"), pieces, nb())?;
    Ok(())
}
/// A one-argument #write per piece; the pieces (a Rust array of the caller's) parked, as each #write may collect.
#[cold]
#[inline(never)]
fn writev_each(c: &mut Ctx, io: Value, pieces: &[Value]) -> Result<(), Esc> {
    // the stream and the pieces parked: each #write may collect
    c.park(1 + pieces.len(), |c, q| {
        q.set(0, io);
        for (i, &x) in pieces.iter().enumerate() { q.set(1 + i, x); }
        for i in 0..pieces.len() { io_write(c, q.get(0), q.get(1 + i))?; }
        Ok(())
    })
}
fn default_rs(c: &mut Ctx) -> Value { c.str_new_enc(b"\n", ENC_ASCII) }
fn ends_with_newline(c: &Ctx, s2: Value) -> bool {
    let (b, e) = (c.str_bytes(s2), c.str_enc(s2));
    match en::code_to_bytes(e, b'\n' as u32) { Some(nl) if !en::ascii_compat(e) => b.ends_with(&nl), _ => b.last() == Some(&b'\n') }
}
fn puts_one(c: &mut Ctx, io: impl Rooted, x: impl Rooted) -> Result<(), Esc> {
    use crate::args::rooted;
    let line = check_string_type(c, x.v(c))?;
    if line == NIL {
        if let Some(ary) = crate::array::check_array(c, x.v(c))? {
            return rooted(c, ary, |c, ar| {
                if !crate::builtins::kernel::rec_enter(c, ar.v(c), s::puts)? { let r = c.str_new(b"[...]"); return rooted(c, r, |c, rr| puts_one(c, io, rr)); }
                let n = c.ary_len(ar.v(c));
                let mut res = Ok(());
                for i in 0..n { let e = c.ary_get(ar.v(c), i); res = rooted(c, e, |c, er| puts_one(c, io, er)); if res.is_err() { break; } }
                crate::builtins::kernel::rec_leave(c, ar.v(c), s::puts);
                res
            });
        }
        let line = crate::rt::srb_tostr(c, x.v(c))?;
        return rooted(c, line, |c, lr| puts_line(c, io, lr));
    }
    rooted(c, line, |c, lr| puts_line(c, io, lr))
}
/// puts_one of a line #to_str / #to_s made: parked while the newline is made.
#[cold]
#[inline(never)]
/// The line (parked) and its newline written to `io`.
fn puts_line(c: &mut Ctx, io: impl Rooted, line: impl Rooted) -> Result<(), Esc> {
    if c.str_bytes(line.v(c)).is_empty() || !ends_with_newline(c, line.v(c)) { let rs = default_rs(c); io_writev(c, io.v(c), &[line.v(c), rs]) } else { io_writev(c, io.v(c), &[line.v(c)]) }
}
cfa!(sio_puts, |c, a, _b| {
    if a.is_empty() { let rs = default_rs(c); io_write(c, a.recv().v(c), rs)?; return Ok(NIL); }
    for i in 0..a.len() { puts_one(c, a.recv(), a.arg(i))?; }
    Ok(NIL)
});
cfa!(sio_print, |c, a, _b| {
    // $, (0), $\ (1) and $_ (2, when no argument is given) are parked: the lookups and each write may collect
    c.park(3, |c, q| {
        if a.is_empty() { let l = crate::builtins::kernel::gvar_get(c, intern(b"$_"))?; q.set(2, l); }
        let fs = crate::builtins::kernel::gvar_get(c, intern(b"$,"))?;
        q.set(0, fs);
        let n = if a.is_empty() { 1 } else { a.len() };
        for i in 0..n {
            if i > 0 && q.get(0) != NIL { io_write(c, a.recv().v(c), q.get(0))?; }
            let x = if a.is_empty() { q.get(2) } else { a.arg(i).v(c) };
            io_write(c, a.recv().v(c), x)?;
        }
        let ors = crate::builtins::kernel::gvar_get(c, intern(b"$\\"))?;
        q.set(1, ors);
        if q.get(1) != NIL { io_write(c, a.recv().v(c), q.get(1))?; }
        Ok(NIL)
    })
});
cfa!(sio_printf, |c, a, _b| {
    if a.is_empty() { return arg_err(c, "too few arguments"); }
    let s2 = crate::builtins::sprintf::format(c, a.arg(0).v(c), &a.from(1).vals(c))?;
    io_write(c, a.recv().v(c), s2)?;
    Ok(NIL)
});
cfa!(sio_addstr, |c, a, _b| { io_write(c, a.recv().v(c), a.arg(0).v(c))?; Ok(a.recv().v(c)) });
cfa!(sio_syswrite, |c, a, _b| io_write(c, a.recv().v(c), a.arg(0).v(c)));
cfa!(sio_write_nonblock, |c, a, _b| {
    let (pos, _) = a.kw_split(c);
    pos.check_argc(c, 1, 1)?;
    io_write(c, a.recv().v(c), pos.arg(0).v(c))
});
cfa!(sio_size, |c, _a, _b| { let p = strio(c, _a.recv().v(c))?; Ok(Value::fix(slen(c, &p))) });
/// NoMemoryError for a buffer CRuby's malloc would refuse (> 1 TiB).
fn room(c: &mut Ctx, n: usize) -> Result<(), Esc> {
    if n >= i64::MAX as usize { return arg_err(c, "string size too big"); }
    if n > 1usize << 40 { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    Ok(())
}
cfa!(sio_truncate, |c, a, _b| {
    writable(c, a.recv().v(c))?;
    let l = num_to_long(c, a.arg(0).v(c))?;
    if l < 0 { return error_inval(c, Some("negative length")); }
    // the stream's String is read again: to_int may collect
    let ps = strio(c, a.recv().v(c))?.string;
    if ps == NIL { return Ok(FALSE); }
    room(c, l as usize)?;
    c.str_modify(ps)?.b.resize(l as usize, 0);
    Ok(Value::fix(0))
});
cfa!(sio_external_encoding, |c, _a, _b| {
    let p = strio(c, _a.recv().v(c))?;
    Ok(match get_enc(c, &p) { Some(e) => en::encoding_value(c, e), None => NIL })
});
cfa!(sio_internal_encoding, |_c, _a, _b| Ok(NIL));
cfa!(sio_set_encoding, |c, a, _b| {
    strio(c, a.recv().v(c))?;
    let (pos, _) = a.kw_split(c);
    pos.check_argc(c, 1, 2)?;
    let ext = pos.arg(0);
    let enc = if ext.v(c) == NIL { Some(en::default_external()) } else {
        match en::to_enc_opt(c, ext.v(c))? {
            Ok(e) => Some(e),
            Err(_) => {
                let es = expect_str(c, ext.v(c))?;
                let mut m = b"r:".to_vec(); m.extend_from_slice(c.str_bytes(es));
                let ms = c.str_new(&m);
                let om = crate::builtins::io::parse_mode(c, &[ms], None)?;
                om.encs.and_then(|e| e.1)
            }
        }
    };
    st_mut(c, a.recv().v(c)).enc = enc;
    // the stream's String is read again from the state (the conversions above collect)
    let ps = strio(c, a.recv().v(c))?.string;
    if let Some(e) = enc { if ps != NIL && mode_set(c, a.recv().v(c), FM_W) && !is_frozen(ps) && crate::heap::obj_flags(ps) & crate::object::FL_CHILLED_ANY == 0 { c.rstring_mut(ps).set_enc(e); } }
    Ok(a.recv().v(c))
});
cfa!(sio_set_encoding_by_bom, |c, _a, _b| {
    strio(c, _a.recv().v(c))?;
    Ok(match set_encoding_by_bom(c, _a.recv().v(c)) { Some(e) => en::encoding_value(c, e), None => NIL })
});

// ---- io/console's generic_readable methods ------------------------------------------------------

cfa!(gr_getch, |c, a, _b| funcall(c, a.recv().v(c), intern(b"getc"), &a.vals(c), nb()));
cfa!(gr_getpass, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    if let Some(pr) = a.get(0) { if pr.v(c) != NIL { let s2 = expect_str(c, pr.v(c))?; io_write(c, a.recv().v(c), s2)?; } }
    if respond_to(c, a.recv().v(c), intern(b"flush"), false) { funcall(c, a.recv().v(c), intern(b"flush"), &[], nb())?; }
    let r = funcall(c, a.recv().v(c), intern(b"gets"), &[], nb());
    // the line (0) and the newline (1) are parked across the writes
    c.park(2, |c, q| {
        if let Ok(v) = r { q.set(0, v); }
        let rs = default_rs(c);
        q.set(1, rs);
        io_write(c, a.recv().v(c), q.get(1))?;
        r?;
        if q.get(0) != NIL { funcall(c, q.get(0), intern(b"chomp!"), &[q.get(1)], nb())?; }
        Ok(q.get(0))
    })
});
/// The part of io/console that is not about terminals.
pub fn init_console(c: &mut Ctx) {
    let io = c.vm().c_io.get();
    let gr = const_get_at(c, io, intern(b"generic_readable")).unwrap_or_else(|| define_module_under(c, io, "generic_readable"));
    define_cfunc(c, gr, "getch", gr_getch, -1);
    define_cfunc(c, gr, "getpass", gr_getpass, -1);
}

/// StringIO is built by `require "stringio"` (CRuby: not preloaded).
pub fn init_once(c: &mut Ctx) { if !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) { init(c); } }
static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn init(c: &mut Ctx) {
    cfa_pairs!(sio_initialize, sio_s_new, sio_s_open, sio_false, sio_nil, sio_self, sio_zero, sio_first, sio_true, sio_fcntl, sio_string, sio_set_string, sio_close, sio_close_read, sio_close_write, sio_closed, sio_closed_read, sio_closed_write, sio_eof, sio_copy, sio_lineno, sio_set_lineno, sio_binmode, sio_reopen, sio_pos, sio_set_pos, sio_rewind, sio_each_byte, sio_getc, sio_getbyte, sio_ungetc, sio_ungetbyte, sio_readchar, sio_readbyte, sio_each_char, sio_each_codepoint, sio_gets, sio_readline, sio_each, sio_readlines, sio_read, sio_sysread, sio_putc, sio_printf, sio_addstr, sio_syswrite, sio_size, sio_truncate, sio_external_encoding, sio_internal_encoding, sio_set_encoding_by_bom, gr_getch, sio_seek, sio_pread, sio_write, sio_puts, sio_print, sio_write_nonblock, sio_read_nonblock, sio_set_encoding, gr_getpass);
    let vmr = c.vm();
    let k = define_class(c, "StringIO", vmr.c_object.get());
    class_set_alloc(c, k, AllocKind::None);
    ivar_set_generic(k, hidden_mark(), TRUE);
    let io = vmr.c_io.get();
    for (n, v) in [("SEEK_SET", 0), ("SEEK_CUR", 1), ("SEEK_END", 2)] {
        if const_get_at(c, io, intern(n.as_bytes())).is_none() { const_set(c, io, intern(n.as_bytes()), Value::fix(v)); }
    }
    include_module(c, k, vmr.m_enumerable.get());
    let v = c.alloc(vmr.c_string.get(), Body::String(RString::new(crate::sbuf::SBuf::from_slice(b"3.2.0"), ENC_UTF8)));
    const_set(c, k, intern(b"VERSION"), v);
    const_set(c, k, intern(b"MAX_LENGTH"), Value::fix(i64::MAX >> 1));
    define_singleton_cfunc(c, k, "new", sio_s_new, -1);
    define_singleton_cfunc(c, k, "open", sio_s_open, -1);
    define_private_cfunc(c, k, "initialize", sio_initialize, -1);
    define_private_cfunc(c, k, "initialize_copy", sio_copy, 1);
    let d = |c: &mut Ctx, n: &str, f: CFunc, ar: i32| define_cfunc(c, k, n, f, ar);
    d(c, "reopen", sio_reopen, -1); d(c, "string", sio_string, 0); d(c, "string=", sio_set_string, 1); d(c, "lineno", sio_lineno, 0); d(c, "lineno=", sio_set_lineno, 1);
    d(c, "binmode", sio_binmode, 0); d(c, "close", sio_close, 0); d(c, "close_read", sio_close_read, 0); d(c, "close_write", sio_close_write, 0);
    d(c, "closed?", sio_closed, 0); d(c, "closed_read?", sio_closed_read, 0); d(c, "closed_write?", sio_closed_write, 0); d(c, "eof", sio_eof, 0); d(c, "eof?", sio_eof, 0);
    d(c, "fcntl", sio_fcntl, -1); d(c, "flush", sio_self, 0); d(c, "fsync", sio_zero, 0); d(c, "pos", sio_pos, 0); d(c, "pos=", sio_set_pos, 1);
    d(c, "rewind", sio_rewind, 0); d(c, "seek", sio_seek, -1); d(c, "sync", sio_true, 0); d(c, "sync=", sio_first, 1); d(c, "tell", sio_pos, 0);
    d(c, "each", sio_each, -1); d(c, "each_line", sio_each, -1); d(c, "each_byte", sio_each_byte, 0); d(c, "each_char", sio_each_char, 0); d(c, "each_codepoint", sio_each_codepoint, 0);
    d(c, "getc", sio_getc, 0); d(c, "ungetc", sio_ungetc, 1); d(c, "ungetbyte", sio_ungetbyte, 1); d(c, "getbyte", sio_getbyte, 0); d(c, "gets", sio_gets, -1);
    d(c, "readlines", sio_readlines, -1); d(c, "read", sio_read, -1); d(c, "pread", sio_pread, -1); d(c, "write", sio_write, -1); d(c, "putc", sio_putc, 1);
    d(c, "isatty", sio_false, 0); d(c, "tty?", sio_false, 0); d(c, "pid", sio_nil, 0); d(c, "fileno", sio_nil, 0); d(c, "size", sio_size, 0); d(c, "length", sio_size, 0);
    d(c, "truncate", sio_truncate, 1); d(c, "external_encoding", sio_external_encoding, 0); d(c, "internal_encoding", sio_internal_encoding, 0);
    d(c, "set_encoding", sio_set_encoding, -1); d(c, "set_encoding_by_bom", sio_set_encoding_by_bom, 0);
    // io/console may have made it (and added getch / getpass) first
    let gr = const_get_at(c, io, intern(b"generic_readable")).unwrap_or_else(|| define_module_under(c, io, "generic_readable"));
    let r = |c: &mut Ctx, n: &str, f: CFunc, ar: i32| define_cfunc(c, gr, n, f, ar);
    r(c, "readchar", sio_readchar, 0); r(c, "readbyte", sio_readbyte, 0); r(c, "readline", sio_readline, -1); r(c, "sysread", sio_sysread, -1);
    r(c, "readpartial", sio_sysread, -1); r(c, "read_nonblock", sio_read_nonblock, -1);
    include_module(c, k, gr);
    let gw = define_module_under(c, io, "generic_writable");
    let w = |c: &mut Ctx, n: &str, f: CFunc, ar: i32| define_cfunc(c, gw, n, f, ar);
    w(c, "<<", sio_addstr, 1); w(c, "print", sio_print, -1); w(c, "printf", sio_printf, -1); w(c, "puts", sio_puts, -1); w(c, "syswrite", sio_syswrite, 1); w(c, "write_nonblock", sio_write_nonblock, -1);
    include_module(c, k, gw);
}
