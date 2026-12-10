// String methods.
// Heap access goes through the context (heap.rs, docs/safe_heap.md): bytes borrowed from a
// String cannot be held across a call that takes `c`; what is needed across one is copied.
#![forbid(unsafe_code)]
use crate::args::{Args, Rooted};
use crate::array::*;
use crate::builtins::kernel::*;
use crate::builtins::numeric_methods::{num_to_int32, num_to_long};
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::regexp;
use crate::string::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;
use crate::cfa;

/// Character index → byte offset (None if out of range); `i` may equal the length.
fn char_to_byte(c: &Ctx, v: Value, i: usize) -> Option<usize> {
    let r = c.rstring(v);
    if enc_single(&r.b, r.enc()) { return if i <= r.b.len() { Some(i) } else { None }; }
    let mut pos = 0; let mut n = 0;
    while n < i { if pos >= r.b.len() { return None; } pos += enc_char_len(&r.b, pos, r.enc()); n += 1; }
    Some(pos)
}
fn byte_to_char(c: &Ctx, v: Value, off: usize) -> usize {
    let r = c.rstring(v);
    if enc_single(&r.b, r.enc()) { return off; }
    enc_strlen(&r.b[..off], r.enc())
}
fn need_ascii_compat(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    let e = c.str_enc(v);
    if !crate::builtins::encoding::ascii_compat(e) { return err(c, c.vm().c_compat_error.get(), format!("ASCII incompatible encoding: {}", crate::builtins::encoding::enc_name(e))); }
    Ok(())
}
/// Encoding of `a + b` or CompatibilityError.
fn compat(c: &mut Ctx, a: Value, x: Value) -> Result<u8, Esc> { crate::builtins::encoding::check_compatible(c, a, x) }
/// Decode a string into (code, byte range) per character.
fn codes_of(c: &Ctx, v: Value) -> Vec<(u32, usize, usize)> {
    let r = c.rstring(v);
    // hoisted: the buffer's deref and the encoding, once instead of per character
    let (b, enc) = (&r.b[..], r.enc());
    let off = char_offsets_of(b, enc);
    (0..off.len() - 1).map(|k| (crate::builtins::encoding::char_code(enc, &b[off[k]..off[k + 1]]), off[k], off[k + 1])).collect()
}
/// Raise ArgumentError for a broken string (tr/delete/count/squeeze etc.).
fn check_valid(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    let r = c.rstring(v);
    let enc = r.enc();
    if !crate::builtins::encoding::is_valid(enc, &r.b) { return arg_err(c, format!("invalid byte sequence in {}", crate::builtins::encoding::enc_name(enc))); }
    Ok(())
}

/// char_to_byte for an index that was valid when the length was read; IndexError if a conversion
/// shrank the string since.
fn char_to_byte_at(c: &mut Ctx, v: Value, i: usize) -> Result<usize, Esc> {
    match char_to_byte(c, v, i) { Some(x) => Ok(x), None => err(c, c.vm().c_index_error.get(), format!("index {} out of string", i)) }
}
/// "string modified": a block or a conversion changed the receiver under an iteration.
fn str_mod_check(c: &mut Ctx, v: Value, len: usize) -> Result<(), Esc> {
    if c.str_len(v) != len { return err(c, c.vm().c_runtime_error.get(), "string modified"); }
    Ok(())
}
/// substring by char start/len
fn substr(c: &mut Ctx, v: Value, start: i64, len: i64) -> Option<Value> {
    let n = c.str_char_len(v) as i64;
    let mut st = start;
    if st < 0 { st += n; }
    if st < 0 || st > n || len < 0 { return None; }
    let e = st.saturating_add(len).min(n);
    let bs = char_to_byte(c, v, st as usize)?; let be = char_to_byte(c, v, e as usize)?;
    Some(c.str_from_vec_enc(c.str_bytes(v)[bs..be].to_vec(), c.str_enc(v)))
}

/// str_aref for a moving build with an argument that may run Ruby (to_int, Range ends): the receiver and arguments
/// are read from park slots after each conversion.
#[cold]
#[inline(never)]
fn str_aref_parked(c: &mut Ctx, slf: Value, a: &[Value]) -> RV {
    c.park(4, |c, p| {
        p.set(0, slf); p.set(1, a[0]); if a.len() == 2 { p.set(2, a[1]); }
        if a.len() == 2 {
            if regexp::is_regexp(c, p.get(1)) {
                let m = regexp::search(c, p.get(1), p.get(0), 0, true)?;
                if m == NIL { return Ok(NIL); }
                if p.get(2).is_sym() || is_string(p.get(2)) { return regexp::named_match_strict(c, m, p.get(2)); }
                p.set(3, m);
                let i = num_to_long(c, p.get(2))?;
                return Ok(regexp::nth_match(c, p.get(3), i));
            }
            let st = num_to_long(c, p.get(1))?; let ln = num_to_long(c, p.get(2))?;
            return Ok(substr(c, p.get(0), st, ln).unwrap_or(NIL));
        }
        if p.get(1).is_fixnum() {
            let i = p.get(1).as_fix();
            let n = c.str_char_len(p.get(0)) as i64;
            let i = if i < 0 { i + n } else { i };
            if i < 0 || i >= n { return Ok(NIL); }
            return Ok(substr(c, p.get(0), i, 1).unwrap_or(NIL));
        }
        if is_range(p.get(1)) {
            let n = c.str_char_len(p.get(0)) as i64;
            return match crate::range::range_beg_len(c, p.get(1), n, 0)? { Some((st, ln)) => Ok(substr(c, p.get(0), st, ln).unwrap_or(NIL)), None => Ok(NIL) };
        }
        if is_string(p.get(1)) {
            return Ok(if find_at_head(c.str_bytes(p.get(0)), c.str_bytes(p.get(1)), 0, c.str_enc(p.get(0))).is_some() { c.str_new_like(p.get(1), c.str_bytes(p.get(1)).to_vec()) } else { NIL });
        }
        if regexp::is_regexp(c, p.get(1)) {
            let m = regexp::search(c, p.get(1), p.get(0), 0, true)?;
            return Ok(if m == NIL { NIL } else { regexp::nth_match(c, m, 0) });
        }
        let i = num_to_long(c, p.get(1))?;
        Ok(str_index1(c, p.get(0), i))
    })
}
pub fn str_aref(c: &mut Ctx, slf: Value, a: &[Value]) -> RV {
    check_argc(c, a, 1, 2)?;
    // Fixnum indices and a String needle run no Ruby code; anything else (Regexp, Range, to_int) reads from park slots
    if !(a.iter().all(|v| v.is_fixnum()) || (a.len() == 1 && is_string(a[0]))) { return str_aref_parked(c, slf, a); }
    if a.len() == 2 { return Ok(substr(c, slf, a[0].as_fix(), a[1].as_fix()).unwrap_or(NIL)); }
    let x = a[0];
    if x.is_fixnum() {
        let i = x.as_fix();
        let n = c.str_char_len(slf) as i64;
        let i = if i < 0 { i + n } else { i };
        if i < 0 || i >= n { return Ok(NIL); }
        return Ok(substr(c, slf, i, 1).unwrap_or(NIL));
    }
    Ok(if find_at_head(c.str_bytes(slf), c.str_bytes(x), 0, c.str_enc(slf)).is_some() { c.str_new_like(x, c.str_bytes(x).to_vec()) } else { NIL })
}
fn str_index1(c: &mut Ctx, slf: Value, i: i64) -> Value {
    let n = c.str_char_len(slf) as i64;
    let i = if i < 0 { i + n } else { i };
    if i < 0 || i >= n { return NIL; }
    substr(c, slf, i, 1).unwrap_or(NIL)
}

pub fn find_bytes(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    if n.is_empty() { return if from <= h.len() { Some(from) } else { None }; }
    if from >= h.len() || n.len() > h.len() - from { return None; }
    let first = n[0];
    let mut i = from;
    while i + n.len() <= h.len() {
        match h[i..h.len() - n.len() + 1].iter().position(|&x| x == first) {
            None => return None,
            Some(p) => { i += p; if &h[i..i + n.len()] == n { return Some(i); } i += 1; }
        }
    }
    None
}
/// Can a needle hit start inside a character (not UTF-8, not single-byte)?
#[inline]
pub fn mb_heads(enc: u8) -> bool { enc != ENC_UTF8 && !crate::builtins::encoding::is_single_byte(enc) }
/// rb_str_index's search: find_bytes, skipping hits inside a character; `from` is a character head.
#[inline]
pub fn find_at_head(h: &[u8], n: &[u8], from: usize, enc: u8) -> Option<usize> {
    if mb_heads(enc) { find_mb_head(h, n, from, enc) } else { find_bytes(h, n, from) }
}
#[inline(never)]
fn find_mb_head(h: &[u8], n: &[u8], from: usize, enc: u8) -> Option<usize> {
    let (mut i, mut hd) = (from, from);
    loop {
        let q = find_bytes(h, n, i)?;
        while hd < q { hd += crate::builtins::encoding::mbclen(enc, h, hd); }
        if hd == q { return Some(q); }
        i = hd;
    }
}
/// find_bytes, but only hits that start on a character boundary of `slf`.
fn find_on_boundary(c: &Ctx, slf: Value, o: Value, from: usize) -> Option<usize> {
    use crate::builtins::encoding as en;
    let r = c.rstring(slf);
    let n = c.str_bytes(o);
    if enc_single(&r.b, r.enc()) { return find_bytes(&r.b, n, from); }
    // rb_strseq_index: a broken needle never matches
    let oe = c.str_enc(o);
    let valid = en::is_valid(oe, n);
    if !valid { return None; }
    if en::kind(r.enc()) == en::EK::Utf8 && (oe == r.enc() || en::is_valid(r.enc(), n)) { return find_bytes(&r.b, n, from); }
    let cesu = en::kind(r.enc()) == en::EK::Cesu8;   // its heads are the UTF-8 lead bytes (as in check_char_boundary)
    let off = if cesu { vec![] } else { char_offsets_of(&r.b, r.enc()) };
    let mut i = from;
    loop {
        let p = find_bytes(&r.b, n, i)?;
        if if cesu { p >= r.b.len() || (r.b[p] & 0xc0) != 0x80 } else { off.binary_search(&p).is_ok() } { return Some(p); }
        i = p + 1;
    }
}
fn rfind_bytes(h: &[u8], n: &[u8], upto: usize) -> Option<usize> {
    if n.len() > h.len() { return None; }
    let mut i = upto.min(h.len() - n.len()) as i64;
    while i >= 0 { if &h[i as usize..i as usize + n.len()] == n { return Some(i as usize); } i -= 1; }
    None
}

cfa!(s_initialize, |c, a, blk| {
    let slf = a.recv();
    let np = if kw_arg(c, &a.vals(c)).is_some() { a.len() - 1 } else { a.len() };
    if np > 1 { return argc_err(c, np, 0, 1); }
    if np == 1 {
        let sv = expect_str(c, a.arg(0).v(c))?;
        if sv == slf.v(c) { check_frozen(c, slf.v(c))?; }
        else { let nb = c.str_bytes(sv).to_vec(); let e = c.str_enc(sv); let r = c.str_modify(slf.v(c))?; r.set_bytes(nb.into()); r.set_enc(e); }
    }
    if np < a.len() {
        let h = a.arg(np);
        if let Some(e) = crate::hash::hash_get_opt(c, h.v(c), sym_value("encoding"))? { let e = crate::builtins::encoding::to_enc(c, e)?; c.str_modify(slf.v(c))?.set_enc(e); }
        if let Some(cap) = crate::hash::hash_get_opt(c, h.v(c), sym_value("capacity"))? { let n = num_to_long(c, cap)?; if n == i64::MAX { return err(c, c.vm().c_no_memory_error.get(), "too large allocation size"); } if n > 1 << 40 { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); } }
    }
    Ok(slf.v(c))
});
cfa!(s_s_new, |c, a, blk| {
    let o = crate::builtins::object::alloc_instance(c, a.recv().v(c))?;
    if is_string(o) { c.rstring_mut(o).set_enc(ENC_BINARY); }
    // the new String parked; the arguments read after its allocation
    crate::args::rooted(c, o, |c, o| { let kw = kw_arg(c, &a.vals(c)).is_some(); funcall_kw(c, o.get(), s::initialize, &a.vals(c), blk, kw)?; Ok(o.get()) })
});
// by value: inline_builtin calls these three on a value, and their bodies cannot collect
cfa!(#[inline] s_length, |c, a, b_| Ok(Value::fix(c.str_char_len(a.recv().v(c)) as i64)));
cfa!(#[inline] s_bytesize, |c, a, b_| Ok(Value::fix(c.str_bytes(a.recv().v(c)).len() as i64)));
cfa!(s_plus, |c, a, b_| {
    let o = expect_str(c, a.arg(0).v(c))?;
    let enc = compat(c, a.recv().v(c), o)?;
    let mut v = c.str_bytes(a.recv().v(c)).to_vec(); v.extend_from_slice(c.str_bytes(o));
    Ok(c.str_from_vec_enc(v, enc))
});
cfa!(s_mul, |c, a, b_| {
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative argument"); }
    let Some(total) = c.str_bytes(a.recv().v(c)).len().checked_mul(n as usize).filter(|&t| t <= isize::MAX as usize) else { return arg_err(c, "argument too big") };
    let mut out = reserve_bytes(c, total)?;
    if total > 0 {
        out.extend_from_slice(c.str_bytes(a.recv().v(c)));
        while out.len() < total { let k = out.len().min(total - out.len()); out.extend_from_within(..k); }
    }
    Ok(c.str_new_like(a.recv().v(c), out))
});
cfa!(s_mod, |c, a, b_| {
    let x = a.arg(0);
    let arr = if is_array(x.v(c)) { x.v(c) } else if crate::rt::conv_target(x.v(c)) && !is_string(x.v(c)) && respond_to(c, x.v(c), intern(b"to_ary"), true) {
        let r = funcall(c, x.v(c), intern(b"to_ary"), &[], std::ptr::null())?;
        if is_array(r) || r == NIL { r } else { return type_err(c, format!("can't convert {} into Array ({}#to_ary gives {})", class_name_for_err(c, x.v(c)), class_name_for_err(c, x.v(c)), class_name_for_err(c, r))); }
    } else { NIL };
    // the elements stay reachable through `arr`, kept alive past the call
    let args: Vec<Value> = if arr != NIL { c.ary(arr).to_vec() } else { vec![x.v(c)] };
    let r = crate::builtins::sprintf::format_ary(c, a.recv().v(c), &args, arr);
    std::hint::black_box(arr);
    r
});
cfa!(s_eq, |c, a, b_| {
    let o = a.arg(0);
    if is_string(o.v(c)) { return Ok(Value::bool(c.str_eq(a.recv().v(c), o.v(c)))); }
    if !o.v(c).is_heap() { return Ok(FALSE); }
    // rb_respond_to honours a user-defined respond_to?
    let rt = intern(b"respond_to?");
    let ok = if respond_to(c, o.v(c), rt, true) { funcall(c, o.v(c), rt, &[Value::sym(s::to_str)], std::ptr::null())?.truthy() } else { respond_to(c, o.v(c), s::to_str, true) };
    if ok { let r = funcall(c, o.v(c), s::eq, &[a.recv().v(c)], std::ptr::null())?; return Ok(Value::bool(r.truthy())); }
    Ok(FALSE)
});
cfa!(s_eql, |c, a, b_| Ok(Value::bool(is_string(a.arg(0).v(c)) && c.str_eq(a.recv().v(c), a.arg(0).v(c)))));
cfa!(s_hash, |c, a, b_| Ok(Value::fix((c.str_hash(a.recv().v(c)) >> 2) as i64)));
fn str_cmp_enc(c: &Ctx, a: Value, b: Value) -> i64 { c.str_cmp(a, b) as i64 }
cfa!(s_cmp, |c, a, b_| {
    if is_string(a.arg(0).v(c)) { return Ok(Value::fix(str_cmp_enc(c, a.recv().v(c), a.arg(0).v(c)))); }
    if a.arg(0).v(c).is_heap() && respond_to(c, a.arg(0).v(c), s::to_str, true) {
        let t = funcall(c, a.arg(0).v(c), s::to_str, &[], std::ptr::null())?;
        if is_string(t) { return Ok(Value::fix(str_cmp_enc(c, a.recv().v(c), t))); }
    }
    if a.arg(0).v(c).is_heap() && respond_to(c, a.arg(0).v(c), s::cmp, true) {
        // rb_invcmp: the same receiver asked again from inside is nil (a Time's <=> asks back), not a stack overflow
        if !rec_enter(c, a.recv().v(c), s::cmp)? { return Ok(NIL); }
        let r = funcall(c, a.arg(0).v(c), s::cmp, &[a.recv().v(c)], std::ptr::null());
        rec_leave(c, a.recv().v(c), s::cmp);
        let r = r?;
        if r == NIL { return Ok(NIL); }
        let pos = if r.is_fixnum() { r.as_fix() > 0 } else if is_bignum(r) { !c.big(r).neg } else { funcall(c, r, intern(b">"), &[Value::fix(0)], std::ptr::null())?.truthy() };
        let neg = !pos && if r.is_fixnum() { r.as_fix() < 0 } else if is_bignum(r) { c.big(r).neg } else { funcall(c, r, intern(b"<"), &[Value::fix(0)], std::ptr::null())?.truthy() };
        return Ok(Value::fix(if pos { -1 } else if neg { 1 } else { 0 }));
    }
    Ok(NIL)
});
cfa!(s_match_op, |c, a, b_| {
    let (slf, p) = (a.recv(), a.arg(0));
    if is_string(p.v(c)) { return type_err(c, "wrong argument type String (expected Regexp)"); }
    if regexp::is_regexp(c, p.v(c)) {
        let m = regexp::search(c, p.v(c), slf.v(c), 0, true)?;
        if m == NIL { return Ok(NIL); }
        let (st, _) = regexp::rmatch(c, m).unwrap().groups[0].unwrap();
        return Ok(Value::fix(byte_to_char(c, slf.v(c), st) as i64));
    }
    funcall(c, p.v(c), s::match_op, &[slf.v(c)], std::ptr::null())
});
cfa!(s_match, |c, a, blk| {
    if a.is_empty() { return argc_err(c, 0, 1, 2); }   // more than 2: Regexp#match's check, after get_pat
    // rb_str_match_m: pat.match(self, ...), the String pattern not escaped
    let p = get_pat(c, a.arg(0))?;
    let re = if is_string(p) { regexp::regcomp(c, p)? } else { p };
    let mut args = a.vals(c).to_vec();
    args[0] = a.recv().v(c);
    let m = funcall(c, re, intern(b"match"), &args, std::ptr::null())?;
    if m != NIL && !blk.is_null() { return yield1(c, blk, m); }
    Ok(m)
});
cfa!(s_match_p, |c, a, b_| { a.check_argc(c, 1, 2)?;
    let p = get_pat_v(c, a.arg(0).v(c))?;
    let re = if is_string(p) { regexp::regcomp(c, p)? } else { p };
    let md = regexp::prepare(c, re, a.recv().v(c))?;
    let pos = if a.len() > 1 { let p = num_to_long(c, a.arg(1).v(c))?.max(0) as usize; char_to_byte(c, a.recv().v(c), p).unwrap_or(usize::MAX) } else { 0 };
    Ok(Value::bool(regexp::search_raw_e(c, re, c.str_bytes(a.recv().v(c)), pos, md).is_some()))
});
cfa!(s_aref, |c, a, b_| str_aref(c, a.recv().v(c), &a.vals(c)));
/// rb_str_update: replace `len` chars at char index `beg` with `vraw`; the result takes the compatible encoding.
fn str_update(c: &mut Ctx, slf: impl Rooted, beg: i64, len: i64, vraw: Value) -> Result<(), Esc> {
    if len < 0 { return err(c, c.vm().c_index_error.get(), format!("negative length {}", len)); }
    let val = expect_str(c, vraw)?;
    let enc = compat(c, slf.v(c), val)?;
    let n = c.str_char_len(slf.v(c)) as i64;
    if n < beg || (beg < 0 && beg + n < 0) { return err(c, c.vm().c_index_error.get(), format!("index {} out of string", beg)); }
    let beg = if beg < 0 { beg + n } else { beg };
    let len = len.min(n - beg);
    let (bs, be) = (char_to_byte_at(c, slf.v(c), beg as usize)?, char_to_byte_at(c, slf.v(c), (beg + len) as usize)?);
    splice_enc(c, slf.v(c), bs, be, val, enc)
}
fn splice_enc(c: &mut Ctx, slf: Value, bs: usize, be: usize, val: Value, enc: u8) -> Result<(), Esc> {
    let vb = c.str_bytes(val).to_vec();
    let r = c.str_modify(slf)?;
    r.b.splice(bs..be, vb);
    r.set_enc(enc);
    Ok(())
}
cfa!(s_aset, |c, a, b_| {
    a.check_argc(c, 2, 3)?;
    let vi = a.len() - 1;
    if regexp::is_regexp(c, a.arg(0).v(c)) {
        // rb_str_subpat_set: the match is checked before a.arg(vi).v(c) is converted
        let m = regexp::search(c, a.arg(0).v(c), a.recv().v(c), 0, true)?;
        if m == NIL { return err(c, c.vm().c_index_error.get(), "regexp not matched"); }
        // the MatchData parked: the group's #to_int and the value's #to_str run
        return crate::args::rooted(c, m, |c, m| {
        let ng = regexp::rmatch(c, m.get()).unwrap().groups.len() as i64;
        let g = if a.len() == 2 { 0 }
            else if a.arg(1).v(c).is_sym() || is_string(a.arg(1).v(c)) { crate::builtins::regexp_methods::group_index(c, m.get(), a.arg(1).v(c))?.unwrap_or(0) as i64 }
            else {
                let g = num_to_long(c, a.arg(1).v(c))?;
                if g >= ng || (g < 0 && -g >= ng) { return err(c, c.vm().c_index_error.get(), format!("index {} out of regexp", g)); }
                if g < 0 { g + ng } else { g }
            };
        let (bs, be) = match regexp::rmatch(c, m.get()).unwrap().groups[g as usize] { Some(x) => x, None => return err(c, c.vm().c_index_error.get(), format!("regexp group {} not matched", g)) };
        let sv = expect_str(c, a.arg(vi).v(c))?;
        if be > c.str_len(a.recv().v(c)) { return err(c, c.vm().c_runtime_error.get(), "string modified"); }
        let enc = compat(c, a.recv().v(c), sv)?;
        splice_enc(c, a.recv().v(c), bs, be, sv, enc)?;
        Ok(a.arg(vi).v(c))
        });
    }
    if a.len() == 3 {
        let (st, ln) = (num_to_long(c, a.arg(0).v(c))?, num_to_long(c, a.arg(1).v(c))?);
        str_update(c, a.recv(), st, ln, a.arg(vi).v(c))?;
        return Ok(a.arg(vi).v(c));
    }
    if is_string(a.arg(0).v(c)) {
        compat(c, a.recv().v(c), a.arg(0).v(c))?;
        let p = match find_on_boundary(c, a.recv().v(c), a.arg(0).v(c), 0) { Some(p) => p, None => return err(c, c.vm().c_index_error.get(), "string not matched") };
        let beg = byte_to_char(c, a.recv().v(c), p) as i64;
        let ln = c.str_char_len(a.arg(0).v(c)) as i64;
        str_update(c, a.recv(), beg, ln, a.arg(vi).v(c))?;
        return Ok(a.arg(vi).v(c));
    }
    if is_range(a.arg(0).v(c)) {
        let n = c.str_char_len(a.recv().v(c)) as i64;
        if let Some((st, ln)) = crate::range::range_beg_len(c, a.arg(0).v(c), n, 2)? { str_update(c, a.recv(), st, ln, a.arg(vi).v(c))?; }
        return Ok(a.arg(vi).v(c));
    }
    let i = num_to_long(c, a.arg(0).v(c))?;
    str_update(c, a.recv(), i, 1, a.arg(vi).v(c))?;
    Ok(a.arg(vi).v(c))
});
cfa!(s_concat, |c, a, b_| {
    let slf = a.recv();
    check_frozen(c, slf.v(c))?;
    // one argument: nothing to keep (no parts Array either)
    if a.len() == 1 { let p = concat_part(c, slf.v(c), a.arg(0).v(c))?; str_append_str(c, slf.v(c), p)?; return Ok(slf.v(c)); }
    // convert everything first: concat(self, self) appends the original contents; the parts parked while the later
    // ones are converted
    c.park(1, |c, ps| {
        ps.set(0, c.ary_new());
        for i in 0..a.len() { let p = concat_part(c, slf.v(c), a.arg(i).v(c))?; c.ary_push(ps.get(0), p); }
        for i in 0..c.ary_len(ps.get(0)) { let p = c.ary_get(ps.get(0), i); str_append_str(c, slf.v(c), p)?; }
        Ok(slf.v(c))
    })
});
/// An argument of #concat as the String appended: an Integer's character, or a copy of the String.
fn concat_part(c: &mut Ctx, slf: Value, x: Value) -> RV {
    if x.is_fixnum() || is_bignum(x) { return int_to_char_str(c, slf, x); }
    let s2 = expect_str(c, x)?;
    Ok(c.str_copy(s2))
}
/// Integer argument of << / concat: the character with that code in self's encoding.
fn int_to_char_str(c: &mut Ctx, slf: Value, x: Value) -> RV {
    use crate::builtins::encoding as en;
    let enc = c.str_enc(slf);
    if x.is_fixnum() && x.as_fix() < 0 || is_bignum(x) {
        let s = crate::builtins::kernel::inspect_str(c, x)?;
        return err(c, c.vm().c_range_error.get(), format!("{} out of char range", s));
    }
    let i = x.as_fix();
    if enc == ENC_BINARY || enc == ENC_ASCII {
        if i > 255 { return err(c, c.vm().c_range_error.get(), format!("{} out of char range", i)); }
        if enc == ENC_ASCII && i > 127 { c.rstring_mut(slf).set_enc(ENC_BINARY); }
        return Ok(c.str_new_enc(&[i as u8], c.str_enc(slf)));
    }
    match crate::builtins::numeric_methods::enc_chr(enc, i as u64) {
        Ok(v) => Ok(c.str_new_enc(&v, enc)),
        Err(true) => err(c, c.vm().c_range_error.get(), format!("{} out of char range", i)),
        Err(false) => err(c, c.vm().c_range_error.get(), format!("invalid codepoint 0x{:X} in {}", i, en::enc_name(enc))),
    }
}
cfa!(#[inline] s_ltlt, |c, a, b_| {
    let x = a.arg(0);
    if is_string(x.v(c)) {
        // the chilled warning allocates: do it first so both operands are read after it (moving builds only)
        if crate::gc::PRECISE && obj_flags(a.recv().v(c)) & FL_MODIFY_CHECK != 0 { check_frozen(c, a.recv().v(c))?; }
        str_append_str(c, a.recv().v(c), x.v(c))?; return Ok(a.recv().v(c));
    }
    if x.v(c).is_fixnum() || is_bignum(x.v(c)) { check_frozen(c, a.recv().v(c))?; let s2 = int_to_char_str(c, a.recv().v(c), x.v(c))?; str_append_str(c, a.recv().v(c), s2)?; return Ok(a.recv().v(c)); }
    let s2 = expect_str(c, x.v(c))?;
    str_append_str(c, a.recv().v(c), s2)?;
    Ok(a.recv().v(c))
});
cfa!(s_to_s, |c, a, b_| {
    if obj_klass(a.recv().v(c)) == c.vm().c_string.get() { return Ok(a.recv().v(c)); }
    Ok(c.str_copy(a.recv().v(c)))
});
// UTF-8 first, with nothing to do after intern (a broken UTF-8 String is not checked: a scan per call)
cfa!(s_to_sym, |c, a, b_| { if c.str_enc(a.recv().v(c)) == ENC_UTF8 { return utf8_to_sym(c, a.recv().v(c)); } s_to_sym_enc(c, a.recv().v(c)) });
/// A UTF-8 String's Symbol; EncodingError when it is not valid UTF-8.
#[inline]
pub fn utf8_to_sym(c: &mut Ctx, s: Value) -> RV {
    let b = c.str_bytes(s);
    if b.is_ascii() || std::str::from_utf8(b).is_ok() { return Ok(Value::sym(intern(b))); }
    sym_enc_err(c, s)
}
#[inline(never)]
fn s_to_sym_enc(c: &mut Ctx, slf: Value) -> RV {
    if c.str_enc(slf) == ENC_UTF8 { return sym_enc_err(c, slf); }   // broken UTF-8 (s_to_sym checked)
    let s = c.str_intern(slf); if s == crate::symbol::BAD_SYM { return sym_enc_err(c, slf); } Ok(Value::sym(s)) }
#[cold]
#[inline(never)]
fn sym_enc_err(c: &mut Ctx, s: Value) -> RV {
    // s parked: inspect_str allocates (cold path)
    c.park(1, |c, p| {
        p.set(0, s);
        let i = crate::builtins::kernel::inspect_str(c, p.get(0))?;
        let m = format!("invalid symbol in encoding {} :{}", crate::builtins::encoding::enc_name(c.str_enc(p.get(0))), i);
        err(c, c.vm().c_encoding_error.get(), m)
    })
}
cfa!(s_to_i, |c, a, b_| { a.check_argc(c, 0, 1)?;
    need_ascii_compat(c, a.recv().v(c))?;
    let base = if a.is_empty() { 10 } else { num_to_int32(c, a.arg(0).v(c))? };
    if base == 1 || base > 36 || base < 0 { return arg_err(c, format!("invalid radix {}", base)); }
    let n = str_to_big(c.str_bytes(a.recv().v(c)), base as u32, false);
    Ok(n.map_or(Value::fix(0), |n| c.big_to_value(n)))
});
cfa!(s_to_f, |c, a, b_| { need_ascii_compat(c, a.recv().v(c))?; Ok(c.float_new(str_to_f(c.str_bytes(a.recv().v(c))))) });
cfa!(s_inspect, |c, a, b_| {
    // rb_str_inspect: in the result encoding, US-ASCII when that is not ASCII-compatible
    let r = crate::string::inspect_resenc();
    let e = if crate::builtins::encoding::ascii_compat(r) { r } else { ENC_ASCII };
    Ok(c.str_new_enc(&crate::string::inspect_vec(c.str_bytes(a.recv().v(c)), c.str_enc(a.recv().v(c))), e))
});
cfa!(s_dump, |c, a, b_| {
    use crate::builtins::encoding as en;
    let v = c.str_bytes(a.recv().v(c)); let enc = c.str_enc(a.recv().v(c));
    let u8m = en::kind(enc) == en::EK::Utf8;
    let mut out = String::from("\"");
    let mut i = 0;
    while i < v.len() {
        let x = v[i];
        match x {
            b'"' => out.push_str("\\\""), b'\\' => out.push_str("\\\\"), b'\n' => out.push_str("\\n"), b'\t' => out.push_str("\\t"), b'\r' => out.push_str("\\r"),
            0x0c => out.push_str("\\f"), 0x0b => out.push_str("\\v"), 0x08 => out.push_str("\\b"), 0x07 => out.push_str("\\a"), 0x1b => out.push_str("\\e"),
            b'#' => { if i + 1 < v.len() && matches!(v[i + 1], b'$' | b'@' | b'{') { out.push_str("\\#"); } else { out.push('#'); } }
            0x20..=0x7e => out.push(x as char),
            _ if u8m && x >= 0x80 => match en::utf8_precise(&v[i..]) {
                Some(l) => { let cp = decode_utf8(v, i).0; if cp > 0xffff { out.push_str(&format!("\\u{{{:X}}}", cp)); } else { out.push_str(&format!("\\u{:04X}", cp)); } i += l; continue; }
                None => out.push_str(&format!("\\x{:02X}", x)),
            },
            _ => out.push_str(&format!("\\x{:02X}", x)),
        }
        i += 1;
    }
    out.push('"');
    if !en::ascii_compat(enc) { out.push_str(&format!(".dup.force_encoding(\"{}\")", en::enc_name(enc))); return Ok(c.str_new_enc(out.as_bytes(), ENC_BINARY)); }
    Ok(c.str_new_enc(out.as_bytes(), enc))
});
/// check_case_options: returns (ascii, turkic, fold).
fn case_opts(c: &mut Ctx, a: &[Value], fold_ok: bool) -> Result<(bool, bool, bool), Esc> {
    if a.is_empty() { return Ok((false, false, false)); }
    if a.len() > 2 { return arg_err(c, "too many options"); }
    let is = |v: Value, n: &[u8]| v.is_sym() && crate::symbol::sym_bytes(v.as_sym()) == n;
    if is(a[0], b"turkic") || is(a[0], b"lithuanian") {
        let other: &[u8] = if is(a[0], b"turkic") { b"lithuanian" } else { b"turkic" };
        if a.len() == 2 && !is(a[1], other) { return arg_err(c, "invalid second option"); }
        // :lithuanian adds nothing over the default mapping
        return Ok((false, is(a[0], b"turkic") || a.len() == 2, false));
    }
    if a.len() > 1 { return arg_err(c, "too many options"); }
    if is(a[0], b"ascii") { return Ok((true, false, false)); }
    if is(a[0], b"fold") { return if fold_ok { Ok((false, false, true)) } else { arg_err(c, "option :fold only allowed for downcasing") }; }
    arg_err(c, "invalid option")
}
/// ASCII-only case mapping: in an ASCII-compatible multibyte encoding (Shift_JIS) a trail byte that looks like a letter is not one.
fn ascii_case_map(b: &[u8], enc: u8, f: impl Fn(u8) -> u8) -> Vec<u8> {
    if enc == ENC_UTF8 || enc_single(b, enc) || !crate::builtins::encoding::ascii_compat(enc) { return b.iter().map(|&x| f(x)).collect(); }
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() { let l = enc_char_len(b, i, enc).max(1); if l == 1 { out[i] = f(b[i]); } i += l; }
    out
}
fn case_apply(b: &[u8], enc: u8, which: u8, o: (bool, bool, bool)) -> Vec<u8> {
    if o.0 || enc != ENC_UTF8 {
        return match which {
            b'u' => ascii_case_map(b, enc, |x| x.to_ascii_uppercase()),
            b'd' => ascii_case_map(b, enc, |x| x.to_ascii_lowercase()),
            b's' => ascii_case_map(b, enc, |x| if x.is_ascii_uppercase() { x.to_ascii_lowercase() } else { x.to_ascii_uppercase() }),
            _ => { let mut v = ascii_case_map(b, enc, |x| x.to_ascii_lowercase()); if !b.is_empty() && enc_char_len(b, 0, enc) == 1 { v[0] = v[0].to_ascii_uppercase(); } v }
        };
    }
    if o.2 { return fold_case(b, enc); }
    if o.1 {
        let t = true;
        let r = match which {
            b'u' => map_utf8(b, |ch, o| up_char(ch, t, o), |ch, o| up_char(ch, t, o)),
            b'd' => map_utf8(b, |ch, o| down_char(ch, t, o), |ch, o| down_char(ch, t, o)),
            b's' => map_utf8(b, |ch, o| swap_char(ch, t, o), |ch, o| swap_char(ch, t, o)),
            _ => map_utf8(b, |ch, o| title_char(ch, t, o), |ch, o| down_char(ch, t, o)),
        };
        if let Some(v) = r { return v; }
    }
    match which { b'u' => upcase(b, enc), b'd' => downcase(b, enc), b's' => swapcase(b, enc), _ => capitalize(b, enc) }
}
macro_rules! case_m { ($name:ident, $bang:ident, $w:expr) => {
    cfa!($name, |c, a, b_| { let o = case_opts(c, &a.vals(c), $w == b'd')?; let r = c.rstring(a.recv().v(c)); let nv = case_apply(&r.b, r.enc(), $w, o); Ok(c.str_new_like(a.recv().v(c), nv)) });
    cfa!($bang, |c, a, b_| { let o = case_opts(c, &a.vals(c), $w == b'd')?; check_frozen(c, a.recv().v(c))?; let r = c.rstring(a.recv().v(c)); let nv = case_apply(&r.b, r.enc(), $w, o); if nv[..] == r.b[..] { return Ok(NIL); } c.str_modify(a.recv().v(c))?.set_bytes(nv.into()); Ok(a.recv().v(c)) });
}; }
case_m!(s_upcase, s_upcase_b, b'u');
case_m!(s_downcase, s_downcase_b, b'd');
case_m!(s_swapcase, s_swapcase_b, b's');
case_m!(s_capitalize, s_capitalize_b, b'c');
fn reverse_bytes(bv: &[u8], enc: u8) -> Vec<u8> {
    if enc_single(bv, enc) { let mut v = bv.to_vec(); v.reverse(); return v; }
    let off = char_offsets_of(bv, enc);
    let mut out = Vec::with_capacity(bv.len());
    for k in (0..off.len() - 1).rev() { out.extend_from_slice(&bv[off[k]..off[k + 1]]); }
    out
}
cfa!(s_reverse, |c, a, b_| { let r = c.rstring(a.recv().v(c)); let nv = reverse_bytes(&r.b, r.enc()); Ok(c.str_new_like(a.recv().v(c), nv)) });
cfa!(s_reverse_b, |c, a, b_| { let r = c.str_modify(a.recv().v(c))?; let nv = reverse_bytes(&r.b, r.enc()); r.set_bytes(nv.into()); Ok(a.recv().v(c)) });
cfa!(s_include, |c, a, b_| { let o = expect_str(c, a.arg(0).v(c))?; compat(c, a.recv().v(c), o)?; Ok(Value::bool(find_on_boundary(c, a.recv().v(c), o, 0).is_some())) });
cfa!(s_start_with, |c, a, b_| {
    for i in 0..a.len() { let x = a.arg(i);
        if regexp::is_regexp(c, x.v(c)) { let md = regexp::prepare(c, x.v(c), a.recv().v(c))?; if let Some(g) = regexp::match_at_e(c, x.v(c), c.str_bytes(a.recv().v(c)), 0, md) { let m = regexp::match_new(c, x.v(c), a.recv().v(c), g); crate::builtins::svar::set_last_match(c, m); return Ok(TRUE); } crate::builtins::svar::set_last_match(c, NIL); continue; }
        let o = expect_str(c, x.v(c))?; compat(c, a.recv().v(c), o)?; if c.str_bytes(a.recv().v(c)).starts_with(c.str_bytes(o)) && c.char_offsets(a.recv().v(c)).binary_search(&c.str_bytes(o).len()).is_ok() { return Ok(TRUE); }
    }
    Ok(FALSE)
});
cfa!(s_end_with, |c, a, b_| { for i in 0..a.len() { let x = a.arg(i); let o = expect_str(c, x.v(c))?; compat(c, a.recv().v(c), o)?; if c.str_bytes(a.recv().v(c)).ends_with(c.str_bytes(o)) && c.char_offsets(a.recv().v(c)).binary_search(&(c.str_bytes(a.recv().v(c)).len() - c.str_bytes(o).len())).is_ok() { return Ok(TRUE); } } Ok(FALSE) });
cfa!(s_index, |c, a, b_| { a.check_argc(c, 1, 2)?;
    let mut st = if a.len() > 1 { num_to_long(c, a.arg(1).v(c))? } else { 0 };
    if st != 0 {
        let n = c.str_char_len(a.recv().v(c)) as i64;
        if st < 0 { st += n; if st < 0 { if regexp::is_regexp(c, a.arg(0).v(c)) { crate::builtins::svar::set_last_match(c, NIL); } return Ok(NIL); } }
        if st > n { if regexp::is_regexp(c, a.arg(0).v(c)) { crate::builtins::svar::set_last_match(c, NIL); } return Ok(NIL); }
    }
    let bs = char_to_byte(c, a.recv().v(c), st as usize).unwrap();
    if regexp::is_regexp(c, a.arg(0).v(c)) {
        let m = regexp::search(c, a.arg(0).v(c), a.recv().v(c), bs, true)?;
        if m == NIL { return Ok(NIL); }
        return Ok(Value::fix(byte_to_char(c, a.recv().v(c), regexp::rmatch(c, m).unwrap().groups[0].unwrap().0) as i64));
    }
    let o = expect_str(c, a.arg(0).v(c))?;
    compat(c, a.recv().v(c), o)?;
    Ok(match find_on_boundary(c, a.recv().v(c), o, bs) { Some(p) => Value::fix(byte_to_char(c, a.recv().v(c), p) as i64), None => NIL })
});
/// rb_reg_search backward from byte `bs` (\G at `bs`), over character starts; sets $~.
fn reg_rsearch(c: &mut Ctx, re: impl Rooted, slf: impl Rooted, bs: usize) -> Result<Option<(usize, usize)>, Esc> {
    let md = regexp::prepare(c, re.v(c), slf.v(c))?;
    let offs = c.char_offsets(slf.v(c));
    for &p in offs.iter().rev().filter(|&&p| p <= bs) {
        if let Some(g) = regexp::match_at_gpos_e(c, re.v(c), c.str_bytes(slf.v(c)), p, bs, md) {
            let r = g[0].unwrap();
            let m = regexp::match_new(c, re.v(c), slf.v(c), g); crate::builtins::svar::set_last_match(c, m);
            return Ok(Some(r));
        }
    }
    crate::builtins::svar::set_last_match(c, NIL);
    Ok(None)
}
/// rb_str_rindex on bytes: the last hit of `o` starting at or before byte `upto` on a character boundary.
fn rindex_bytes(c: &Ctx, slf: Value, o: Value, upto: usize) -> Option<usize> {
    if !crate::builtins::encoding::is_valid(c.str_enc(o), c.str_bytes(o)) { return None; }   // a broken needle never matches
    let mut upto = upto;
    loop {
        let p = rfind_bytes(c.str_bytes(slf), c.str_bytes(o), upto)?;
        let r = c.rstring(slf);
        if enc_single(&r.b, r.enc()) || { let mut i = 0; while i < p { i += enc_char_len(&r.b, i, r.enc()); } i == p } { return Some(p); }
        if p == 0 { return None; }
        upto = p - 1;
    }
}
cfa!(s_rindex, |c, a, b_| {
    a.check_argc(c, 1, 2)?;
    let n = c.str_char_len(a.recv().v(c)) as i64;
    let is_re = regexp::is_regexp(c, a.arg(0).v(c));
    let mut st = n;
    if a.len() > 1 {
        st = num_to_long(c, a.arg(1).v(c))?;
        if st < 0 { st += n; if st < 0 { if is_re { crate::builtins::svar::set_last_match(c, NIL); } return Ok(NIL); } }
        if st > n { st = n; }
    }
    let bs = char_to_byte(c, a.recv().v(c), st as usize).unwrap();
    if is_re { return Ok(match reg_rsearch(c, a.arg(0), a.recv(), bs)? { Some((p, _)) => Value::fix(byte_to_char(c, a.recv().v(c), p) as i64), None => NIL }); }
    let o = expect_str(c, a.arg(0).v(c))?;
    compat(c, a.recv().v(c), o)?;
    Ok(match rindex_bytes(c, a.recv().v(c), o, bs) { Some(p) => Value::fix(byte_to_char(c, a.recv().v(c), p) as i64), None => NIL })
});
fn is_ws(x: u8) -> bool { x == b' ' || (9..=13).contains(&x) || x == 0 }
/// strip core; `sel` = tr-style selector sets (empty: whitespace and NUL).
fn strip_range(c: &Ctx, v: Value, sel: &[(bool, Vec<u32>)], l: bool, r: bool) -> (usize, usize) {
    let x = c.rstring(v);
    let bv: &[u8] = &x.b;
    let (mut s, mut e) = (0, bv.len());
    if sel.is_empty() {
        if l { while s < e && is_ws(bv[s]) { s += 1; } }
        if r { while e > s && is_ws(bv[e - 1]) { e -= 1; } }
        return (s, e);
    }
    let off = char_offsets_of(bv, x.enc());
    let cp = |k: usize| crate::builtins::encoding::char_code(x.enc(), &bv[off[k]..off[k + 1]]);
    let (mut i, mut j) = (0, off.len() - 1);
    if l { while i < j && in_sets(cp(i), sel) { i += 1; } }
    if r { while j > i && in_sets(cp(j - 1), sel) { j -= 1; } }
    s = off[i]; e = off[j];
    (s, e)
}
macro_rules! strip_m { ($name:ident, $bang:ident, $l:expr, $r:expr) => {
    cfa!($name, |c, a, b_| { let sel = sets_of(c, a)?; let (s, e) = strip_range(c, a.recv().v(c), &sel, $l, $r); Ok(c.str_sub(a.recv().v(c), s..e)) });
    cfa!($bang, |c, a, b_| {
        let sel = sets_of(c, a)?;
        let (s, e) = strip_range(c, a.recv().v(c), &sel, $l, $r);
        let r = c.str_modify(a.recv().v(c))?;
        if s == 0 && e == r.b.len() { return Ok(NIL); }
        r.b.truncate(e); r.b.remove_front(s);
        Ok(a.recv().v(c))
    });
}; }
strip_m!(s_strip, s_strip_b, true, true);
strip_m!(s_lstrip, s_lstrip_b, true, false);
strip_m!(s_rstrip, s_rstrip_b, false, true);
/// "\n" in its own encoding (chomp's smart newline, in any encoding as CRuby)
fn is_newline(c: &Ctx, v: Value) -> bool {
    let r = c.rstring(v);
    &r.b[..] == b"\n" || (crate::builtins::encoding::min_len(r.enc()) > 1 && crate::builtins::encoding::code_to_bytes(r.enc(), 10).is_some_and(|nl| r.b[..] == nl[..]))
}
fn chomp_impl(c: &mut Ctx, slf: impl Rooted, a: &[Value]) -> Result<Vec<u8>, Esc> {
    check_argc(c, a, 0, 1)?;
    if c.str_bytes(slf.v(c)).is_empty() { if !a.is_empty() && a[0] != NIL { expect_str(c, a[0])?; } return Ok(vec![]); }
    if a.is_empty() && crate::builtins::kernel::RS_SET.load(std::sync::atomic::Ordering::Relaxed) {
        let rs = global_get("$/");
        if !(is_string(rs) && c.str_bytes(rs) == b"\n") { return chomp_impl(c, slf, &[rs]); }
    }
    // convert once: an object whose to_str is "\n" is the default separator too
    let a0 = if !a.is_empty() && a[0] != NIL { expect_str(c, a[0])? } else { NIL };
    if a.is_empty() || (a0 != NIL && is_newline(c, a0)) {
        let v = c.str_bytes(slf.v(c));
        if v.ends_with(b"\r\n") { return Ok(v[..v.len() - 2].to_vec()); }
        if v.ends_with(b"\n") || v.ends_with(b"\r") { return Ok(v[..v.len() - 1].to_vec()); }
        return Ok(v.to_vec());
    }
    if a[0] == NIL { return Ok(c.str_bytes(slf.v(c)).to_vec()); }
    let suf = a0;
    // read self after the conversion: to_str may have changed it
    let (v, sb) = (c.str_bytes(slf.v(c)), c.str_bytes(suf));
    if sb.is_empty() { let mut e = v.len(); while e > 0 && v[e - 1] == b'\n' { e -= 1; if e > 0 && v[e - 1] == b'\r' { e -= 1; } } return Ok(v[..e].to_vec()); }
    let cut = v.ends_with(sb) && crate::builtins::encoding::is_valid(c.str_enc(suf), sb) && c.char_offsets(slf.v(c)).binary_search(&(v.len() - sb.len())).is_ok();
    let keep = if cut { v.len() - sb.len() } else { v.len() };
    if cut { compat(c, slf.v(c), suf)?; }
    Ok(c.str_bytes(slf.v(c))[..keep].to_vec())
}
cfa!(s_chomp, |c, a, b_| { let v = chomp_impl(c, a.recv(), &a.vals(c))?; Ok(c.str_new_like(a.recv().v(c), v)) });
cfa!(s_chomp_b, |c, a, b_| { check_frozen(c, a.recv().v(c))?; if a.len() <= 1 && c.str_bytes(a.recv().v(c)).is_empty() { return Ok(NIL); } let v = chomp_impl(c, a.recv(), &a.vals(c))?; if v.len() == c.str_bytes(a.recv().v(c)).len() { return Ok(NIL); } c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c)) });
fn chop_impl(v: &[u8], enc: u8) -> Vec<u8> {
    if v.is_empty() { return vec![]; }
    if v.ends_with(b"\r\n") { return v[..v.len() - 2].to_vec(); }
    let off = char_offsets_of(v, enc);
    v[..off[off.len() - 2]].to_vec()
}
cfa!(s_chop, |c, a, b_| Ok(c.str_new_like(a.recv().v(c), chop_impl(c.str_bytes(a.recv().v(c)), c.str_enc(a.recv().v(c))))));
cfa!(s_chop_b, |c, a, b_| { check_frozen(c, a.recv().v(c))?; if c.str_bytes(a.recv().v(c)).is_empty() { return Ok(NIL); } let v = chop_impl(c.str_bytes(a.recv().v(c)), c.str_enc(a.recv().v(c))); c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c)) });
cfa!(s_chr, |c, a, b_| { let v = c.str_bytes(a.recv().v(c)); if v.is_empty() { return Ok(c.str_new_like(a.recv().v(c), vec![])); } let l = enc_char_len(v, 0, c.str_enc(a.recv().v(c))); Ok(c.str_new_like(a.recv().v(c), v[..l].to_vec())) });
cfa!(s_chars, |c, a, blk| {
    let parts = c.chars_of(a.recv().v(c));
    if !blk.is_null() { for p in parts { let s2 = c.str_new_like(a.recv().v(c), p); yield1(c, blk, s2)?; } return Ok(a.recv().v(c)); }
    Ok(c.ary_of_strs(parts, c.str_enc(a.recv().v(c))))
});
cfa!(s_each_char, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_char"), &[], NIL); }
    s_chars::call(c, a.recv().v(c), &a.vals(c), blk)
});
cfa!(s_bytes, |c, a, blk| {
    if !blk.is_null() { let mut i = 0; while let Some(&x) = c.str_bytes(a.recv().v(c)).get(i) { yield1(c, blk, Value::fix(x as i64))?; i += 1; } return Ok(a.recv().v(c)); }
    Ok(c.ary_from_vec(c.str_bytes(a.recv().v(c)).iter().map(|&x| Value::fix(x as i64)).collect()))
});
cfa!(s_each_byte, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_byte"), &[], NIL); }
    s_bytes::call(c, a.recv().v(c), &a.vals(c), blk)
});
/// How lines are cut (rb_str_enumerate_lines): `rs` empty is paragraph mode; `nl` / `cr` are "\n" / "\r"
/// in the string's encoding when `rs` is that newline (chomp then also drops a "\r" before it).
struct LineSep { rs: Vec<u8>, nl: bool, cr: Vec<u8> }
fn lines_of(v: &[u8], enc: u8, ls: &LineSep, chomp: bool) -> Vec<Vec<u8>> {
    let mut out = vec![];
    let len = v.len();
    if len == 0 { return out; }
    let clen = |p: usize| if p < len { enc_char_len(v, p, enc).min(len - p) } else { 0 };
    if ls.rs.is_empty() {
        // paragraph mode, transcribed from string.c
        let (mut subptr, mut eol): (Option<usize>, Option<usize>) = (Some(0), None);
        let mut subend = 0usize;
        while subend < len {
            let mut chomp_rslen: i64 = 0;
            let mut rslen: usize;
            loop {
                let n = if v[subend] == b'\r' { 1 } else { 0 };
                rslen = n + clen(subend + n);
                if subend + n < len && v[subend + n] == b'\n' {
                    if eol == Some(subend) { break; }
                    subend += rslen;
                    if subptr.is_some() { eol = Some(subend); chomp_rslen = -(rslen as i64); }
                } else {
                    if subptr.is_none() { subptr = Some(subend); }
                    subend += rslen;
                }
                rslen = 0;
                if subend >= len { break; }
            }
            let Some(sp) = subptr else { break };
            if rslen == 0 { chomp_rslen = 0; }
            let e = (subend as i64 + if chomp { chomp_rslen } else { rslen as i64 }).clamp(sp as i64, len as i64) as usize;
            out.push(v[sp..e].to_vec());
            subptr = None; eol = None;
        }
        return out;
    }
    let rs = &ls.rs[..];
    let chomp_nl = |st: usize, mut e: usize| {
        if v[st..e].ends_with(rs) { e -= rs.len(); if v[st..e].ends_with(&ls.cr) { e -= ls.cr.len(); } }
        e
    };
    let (mut subptr, mut from) = (0, 0);
    while from < len {
        let Some(hit) = find_bytes(v, rs, from) else { break };
        // a hit inside a character: search again from the next character head (CRuby also moves the
        // line start there, dropping those bytes; the line keeps them here)
        let mut adj = subptr; while adj < hit { adj += clen(adj).max(1); }
        if adj != hit { from = adj; continue; }
        let next = hit + rs.len();
        let e = if !chomp { next } else if ls.nl { chomp_nl(subptr, next) } else { hit };
        out.push(v[subptr..e].to_vec());
        subptr = next; from = next;
    }
    if subptr < len {
        let mut e = len;
        if chomp { if ls.nl { e = chomp_nl(subptr, e); } else if v[subptr..].ends_with(rs) { e -= rs.len(); } }
        out.push(v[subptr..e].to_vec());
    }
    out
}
/// The separator of lines / each_line: None for a nil one (the whole string is one line).
/// ArgumentError for any keyword other than chomp:
fn only_chomp_kw(c: &mut Ctx, h: Value) -> Result<(), Esc> {
    let mut bad = vec![];
    crate::hash::hash_each(c, h, |c, k, _| { if k != sym_value("chomp") { bad.push(inspect_str(c, k)?); } Ok(()) })?;
    if bad.is_empty() { return Ok(()); }
    arg_err(c, format!("unknown keyword{}: {}", if bad.len() > 1 { "s" } else { "" }, bad.join(", ")))
}
fn lines_args(c: &mut Ctx, a: Args) -> Result<(Option<LineSep>, bool), Esc> {
    use crate::builtins::encoding as en;
    let mut chomp = false;
    let (pos, kw) = a.kw_split(c);
    pos.check_argc(c, 0, 1)?;
    if let Some(h) = kw { only_chomp_kw(c, h.v(c))?; if let Some(v) = crate::hash::hash_get_opt(c, h.v(c), sym_value("chomp"))? { chomp = v.truthy(); } }
    // the separator is read again at each use (the argument slot or $/): allocations below may move it
    let rs_arg = |c: &mut Ctx| -> Result<Value, Esc> { match pos.get(0) { Some(x) => Ok(x.v(c)), None => gvar_get(c, intern(b"$/")) } };
    if rs_arg(c)? == NIL { return Ok((None, chomp)); }
    let enc = c.str_enc(a.recv().v(c));
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok((Some(LineSep { rs: vec![], nl: false, cr: vec![] }), chomp)); }
    let rs = { let rv = rs_arg(c)?; expect_str(c, rv)? };
    let default_rs = pos.is_empty() && c.str_bytes(rs) == b"\n";
    let rsb = if default_rs && !en::ascii_compat(enc) {
        // the default "\n" in the string's encoding (a dummy UTF-16 gets a BOM; no converter raises)
        c.park(1, |c, p| {
            p.set(0, c.str_new(b"\n"));
            let ev = en::encoding_value(c, enc);
            let x = funcall(c, p.get(0), intern(b"encode"), &[ev], std::ptr::null())?;
            Ok(c.str_bytes(x).to_vec())
        })?
    } else {
        if !default_rs { compat(c, a.recv().v(c), rs)?; }
        c.str_bytes(rs).to_vec()
    };
    let nlb = en::code_to_bytes(enc, 10).unwrap_or_else(|| b"\n".to_vec());
    let nl = rsb.len() == en::min_len(enc) && rsb == nlb;
    let cr = en::code_to_bytes(enc, 13).unwrap_or_else(|| b"\r".to_vec());
    Ok((Some(LineSep { rs: rsb, nl, cr }), chomp))
}
cfa!(s_lines, |c, a, blk| {
    let (ls, chomp) = lines_args(c, a)?;
    let enc = c.str_enc(a.recv().v(c));
    let ls = match ls { None => vec![c.str_bytes(a.recv().v(c)).to_vec()], Some(ls) => lines_of(c.str_bytes(a.recv().v(c)), enc, &ls, chomp) };
    if !blk.is_null() { for l in ls { let s2 = c.str_new_like(a.recv().v(c), l); yield1(c, blk, s2)?; } return Ok(a.recv().v(c)); }
    Ok(c.ary_of_strs(ls, enc))
});
cfa!(s_each_line, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_line"), &a.vals(c), NIL); }
    s_lines::call(c, a.recv().v(c), &a.vals(c), blk)
});
cfa!(s_split, |c, a, blk| {
    let slf = a.recv();
    a.check_argc(c, 0, 2)?;
    let limit = if a.len() > 1 { num_to_long(c, a.arg(1).v(c))? } else { 0 };
    if limit > i32::MAX as i64 || limit < i32::MIN as i64 { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'int'", limit, if limit > 0 { "big" } else { "small" })); }
    if limit == 1 {
        let arr = if c.str_bytes(slf.v(c)).is_empty() { c.ary_new() } else { let d = c.str_copy(slf.v(c)); c.ary_from_vec(vec![d]) };
        if !blk.is_null() { if c.ary_len(arr) > 0 { let x = c.ary_get(arr, 0); yield1(c, blk, x)?; } return Ok(slf.v(c)); }
        return Ok(arr);
    }
    // the pattern ($; warns) is settled before an empty receiver returns
    let pat = if a.is_empty() || a.arg(0).v(c) == NIL {
        let fs = gvar_get(c, intern(b"$;"))?;
        if fs == NIL { c.str_new(b" ") } else { crate::args::rooted(c, fs, |c, r| { warn_deprecated(c, "$; is set to non-nil value")?; Ok(r.get()) })? }
    } else { a.arg(0).v(c) };
    let pat = get_pat_v(c, pat)?;
    let pat_str = is_string(pat);
    if c.str_bytes(slf.v(c)).is_empty() {
        if a.get(0).is_some_and(|p| split_searches(c, p.v(c))) { crate::builtins::svar::set_last_match(c, NIL); }   // the one search fails
        return Ok(if blk.is_null() { c.ary_new() } else { slf.v(c) });
    }
    let mut out: Vec<Vec<u8>> = vec![];
    if is_string(pat) { check_valid(c, pat)?; }
    check_valid(c, slf.v(c))?;
    let default_pat = a.is_empty() || a.arg(0).v(c) == NIL;
    if is_string(pat) && !(default_pat && c.str_bytes(pat) == b" ") { compat(c, slf.v(c), pat)?; }
    // " " in an ASCII-compatible encoding is the one-space pattern without decoding it
    let awk = is_string(pat) && (c.str_bytes(pat) == b" " && (default_pat || crate::builtins::encoding::ascii_compat(c.str_enc(pat))) || { let cs = codes_of(c, pat); cs.len() == 1 && cs[0].0 == 32 });
    // the string pattern's bytes copied before the later steps that may collect (on the stack when short)
    let psnap = if pat_str && !awk { Some(ByteSnap::new(c.str_bytes(pat))) } else { None };
    let re = if pat_str { NIL } else { regexp::to_regexp(c, pat)? };
    let md = if re != NIL { regexp::prepare_valid(c, re, slf.v(c))? } else { crate::regex_engine::Enc::UTF8 };
    let sp = |x: u8| matches!(x, 9..=13 | 32);
    if awk && c.str_enc(slf.v(c)) <= ENC_ASCII && limit == 0 && blk.is_null() {
        // the common call: build the result directly (short pieces need no malloc)
        // the pieces are allocated while scanning, so scan a copy (on the stack when short)
        let src = ByteSnap::new(c.str_bytes(slf.v(c)));
        let (v, enc): (&[u8], u8) = (&src, c.str_enc(slf.v(c)));
        let n = v.len();
        // the result parked while its pieces are made
        return c.park(1, |c, sa| {
            let arr = c.ary_new();
            sa.set(0, arr);
            let mut k = 0;
            while k < n && sp(v[k]) { k += 1; }
            while k < n {
                let st = k;
                while k < n && !sp(v[k]) { k += 1; }
                let piece = c.str_new_enc(&v[st..k], enc);
                c.ary_push(sa.get(0), piece);
                while k < n && sp(v[k]) { k += 1; }
            }
            Ok(sa.get(0))
        });
    }
    // from here to the end of the scan nothing takes the context
    let v = c.str_bytes(slf.v(c));
    if awk && c.str_enc(slf.v(c)) <= ENC_ASCII {
        // UTF-8 / binary / US-ASCII: whitespace bytes are whitespace characters
        let n = v.len();
        let mut k = 0;
        while k < n && sp(v[k]) { k += 1; }
        while k < n {
            if limit > 0 && out.len() as i64 == limit - 1 { out.push(v[k..].to_vec()); break; }
            let st = k;
            while k < n && !sp(v[k]) { k += 1; }
            let en = k;
            out.push(v[st..en].to_vec());
            while k < n && sp(v[k]) { k += 1; }
            if k >= n && en < n { out.push(vec![]); }
        }
    } else if awk {
        // awk mode: split on ASCII whitespace characters (code units for wide encodings)
        let cs = codes_of(c, slf.v(c));
        let sp = |x: u32| matches!(x, 9..=13 | 32);
        let mut k = 0;
        while k < cs.len() && sp(cs[k].0) { k += 1; }
        while k < cs.len() {
            if limit > 0 && out.len() as i64 == limit - 1 { out.push(v[cs[k].1..].to_vec()); break; }
            let st = cs[k].1;
            while k < cs.len() && !sp(cs[k].0) { k += 1; }
            let en = if k < cs.len() { cs[k].1 } else { v.len() };
            out.push(v[st..en].to_vec());
            while k < cs.len() && sp(cs[k].0) { k += 1; }
            if k >= cs.len() && en < v.len() { out.push(vec![]); }
        }
    } else if pat_str {
        let p: &[u8] = psnap.as_deref().unwrap();
        if p.is_empty() {
            for ch in c.chars_of(slf.v(c)) { if limit > 0 && out.len() as i64 == limit - 1 { break; } out.push(ch); }
            let used: usize = out.iter().map(|x| x.len()).sum();
            if used < v.len() && limit > 0 { out.push(v[used..].to_vec()); } else if used == v.len() && limit != 0 { out.push(vec![]); }
        } else {
            let enc = c.str_enc(slf.v(c));
            let mb = mb_heads(enc);
            let mut i = 0;
            loop {
                if limit > 0 && out.len() as i64 == limit - 1 { out.push(v[i..].to_vec()); break; }
                match if mb { find_mb_head(v, p, i, enc) } else { find_bytes(v, p, i) } { Some(q) => { out.push(v[i..q].to_vec()); i = q + p.len(); } None => { out.push(v[i..].to_vec()); break; } }
            }
        }
    } else {
        // rb_str_split_m's regexp loop: an empty match splits off one char; captures don't count toward limit
        let len = v.len();
        let enc = c.str_enc(slf.v(c));
        let (mut beg, mut start, mut last_null, mut cnt) = (0usize, 0usize, false, 1i64);
        let mut stop = None;   // the match the limit stopped at: $~ (else the failed search's nil)
        while start <= len {
            let Some(g) = regexp::search_raw_e(c, re, v, start, md) else { break };
            let (ms, me) = g[0].unwrap();
            if start == ms && ms == me {
                if last_null {
                    out.push(v[beg..beg + if enc == crate::object::ENC_UTF8 { char_len_at(v, beg) } else { step_len_other(v, beg, enc) }].to_vec());
                    beg = start;
                } else {
                    start += if start == len { 1 } else { if enc == crate::object::ENC_UTF8 { char_len_at(v, start) } else { step_len_other(v, start, enc) } };
                    last_null = true;
                    continue;
                }
            } else {
                out.push(v[beg..ms].to_vec());
                beg = me;
                start = me;
            }
            last_null = false;
            for gi in g.iter().skip(1) { if let Some((x, y)) = gi { out.push(v[*x..*y].to_vec()); } }
            if limit > 0 { cnt += 1; if limit <= cnt { stop = Some(g); break; } }
        }
        if len > 0 && (limit != 0 || len > beg) { out.push(v[beg..].to_vec()); }
        if split_searches(c, re) { let m = match stop { Some(g) => regexp::match_new(c, re, slf.v(c), g), None => NIL }; crate::builtins::svar::set_last_match(c, m); }
    }
    if limit == 0 { while out.last().map(|x| x.is_empty()).unwrap_or(false) { out.pop(); } }
    let arr = c.ary_of_strs(out, c.str_enc(slf.v(c)));
    if !blk.is_null() {
        return split_yield(c, slf, arr, blk);
    }
    Ok(arr)
});
/// String#split with a block under feature precise: each piece of `arr` (parked: only this call holds it) to the block.
#[cold]
#[inline(never)]
fn split_yield(c: &mut Ctx, slf: impl Rooted, arr: Value, blk: Blk) -> RV {
    c.park(1, |c, q| {
        q.set(0, arr);
        let (n, len) = (c.ary_len(arr), c.str_len(slf.v(c)));
        for i in 0..n { let x = c.ary_get(q.get(0), i); yield1(c, blk, x)?; str_mod_check(c, slf.v(c), len)?; }
        Ok(slf.v(c))
    })
}

/// split with this Regexp runs the search loop (rb_str_split_m: not // and / /, which split as Strings).
fn split_searches(c: &Ctx, p: Value) -> bool { regexp::rregexp(c, p).is_some_and(|r| r.src != b"" && r.src != b" ") }
/// Pattern argument of sub/gsub/split: a Regexp or a String (via to_str).
fn get_pat_v(c: &mut Ctx, p: Value) -> RV { crate::args::rooted(c, p, |c, p| get_pat(c, p)) }
fn get_pat(c: &mut Ctx, p: impl Rooted) -> RV {
    if regexp::is_regexp(c, p.v(c)) || is_string(p.v(c)) { return Ok(p.v(c)); }
    if p.v(c).is_heap() { if let Some(r) = check_funcall(c, p.v(c), s::to_str)? { if is_string(r) { return Ok(r); } return expect_str(c, p.v(c)); } }
    type_err(c, format!("wrong argument type {} (expected Regexp)", class_name_for_err(c, p.v(c))))
}
/// What expand_repl can raise; it takes no context so that it can read the replacement in place.
enum ReplErr { Undefined(String), BadFormat }
impl ReplErr {
    fn raise(self, c: &mut Ctx) -> Esc {
        match self {
            ReplErr::Undefined(name) => raise_msg(c, c.vm().c_index_error.get(), &format!("undefined group name reference: {}", name)),
            ReplErr::BadFormat => raise_msg(c, c.vm().c_runtime_error.get(), "invalid group name reference format"),
        }
    }
}
/// Expand a replacement string with \1 \0 \& \k<name> \` \' \\
fn expand_repl(c: &Ctx, rep: &[u8], m_bytes: &[u8], groups: &[Option<(usize, usize)>], re: Value) -> Result<Vec<u8>, ReplErr> {
    let mut out = vec![];
    let mut i = 0;
    while i < rep.len() {
        let x = rep[i];
        if x == b'\\' && i + 1 < rep.len() {
            let y = rep[i + 1];
            let grp = |n: usize, out: &mut Vec<u8>| { if let Some(Some((a, b))) = groups.get(n) { out.extend_from_slice(&m_bytes[*a..*b]); } };
            match y {
                b'0'..=b'9' => { grp((y - b'0') as usize, &mut out); i += 2; }
                b'&' => { grp(0, &mut out); i += 2; }
                b'+' => { if let Some(n) = (1..groups.len()).rev().find(|&n| groups[n].is_some()) { grp(n, &mut out); } i += 2; }
                b'`' => { if let Some((a, _)) = groups[0] { out.extend_from_slice(&m_bytes[..a]); } i += 2; }
                b'\'' => { if let Some((_, b)) = groups[0] { out.extend_from_slice(&m_bytes[b..]); } i += 2; }
                b'\\' => { out.push(b'\\'); i += 2; }
                b'k' if i + 2 < rep.len() && rep[i + 2] == b'<' => {
                    if let Some(e) = rep[i + 3..].iter().position(|&z| z == b'>') {
                        let name = String::from_utf8_lossy(&rep[i + 3..i + 3 + e]).into_owned();
                        let idx = regexp::rregexp(c, re).map(|r| r.re.as_ref().unwrap().group_index(&name)).unwrap_or_default();
                        if idx.is_empty() { return Err(ReplErr::Undefined(name)); }
                        for &gi in idx.iter().rev() { if groups.get(gi).map(|g| g.is_some()).unwrap_or(false) { grp(gi, &mut out); break; } }
                        i += 4 + e;
                    } else { return Err(ReplErr::BadFormat); }
                }
                _ => { out.push(x); out.push(y); i += 2; }
            }
        } else { out.push(x); i += 1; }
    }
    Ok(out)
}

/// sub/gsub core: returns (new bytes, changed)
fn subst(c: &mut Ctx, a: Args<'_>, blk: Blk, global: bool, bang: bool) -> Result<Option<(Vec<u8>, u8)>, Esc> {
    if a.is_empty() || a.len() > 2 { return argc_err(c, a.len(), 1, 2); }
    let slf = a.recv();
    // sub works on a copy taken before its arguments are converted (CRuby dups first)
    let early = if !bang && !global { Some(c.str_bytes(slf.v(c)).to_vec()) } else { None };
    let hash_rep = a.len() == 2 && is_hash(a.arg(1).v(c));
    let str_rep = a.len() == 2 && !hash_rep;
    if a.len() == 1 && blk.is_null() { return arg_err(c, "wrong number of arguments (given 1, expected 2)"); }
    // parked: q0 the pattern (#to_str's), q1 the Regexp, q2 the shared source copy, q3 the MatchData, q4 the
    // replacement, q5 the block's value; the block or the hash's #[] can replace $~, after which nothing else holds them
    c.park(6, |c, q| {
    if str_rep { q.set(4, expect_str(c, a.arg(1).v(c))?); }
    q.set(0, get_pat(c, a.arg(0))?);
    let lit = if is_string(q.get(0)) { Some(c.str_bytes(q.get(0)).to_vec()) } else { None };
    if lit.is_none() { q.set(1, regexp::to_regexp(c, q.get(0))?); }
    if lit.is_some() { compat(c, slf.v(c), q.get(0))?; } else { check_valid(c, slf.v(c))?; }
    let md = if lit.is_none() { regexp::prepare_valid(c, q.get(1), slf.v(c))? } else { crate::regex_engine::Enc::UTF8 };
    let src = match early { Some(v) => v, None => c.str_bytes(slf.v(c)).to_vec() };
    let enc = c.str_enc(slf.v(c));
    let mut renc = enc;
    let src_ascii = is_ascii(&src);
    let mb = mb_heads(enc);
    // CRuby checks the receiver after a block or a hash lookup, except in sub (which works on its copy)
    let watch = bang || global;
    let mut out = vec![];
    // gsub: CRuby's dest buffer, its encoding settled at each append (o7: ASCII only so far)
    let (mut oe, mut o7) = (enc, None);
    let mut i = 0; let mut last = 0; let mut changed = false;
    loop {
        let g: Vec<Option<(usize, usize)>> = if let Some(l) = &lit {
            match if mb { find_mb_head(&src, l, i, enc) } else { find_bytes(&src, l, i) } { Some(p) => vec![Some((p, p + l.len()))], None => break }
        } else {
            match regexp::search_raw_e(c, q.get(1), &src, i, md) { Some(g) => g, None => break }
        };
        let (ms, me) = g[0].unwrap();
        if global { buf_cat(c, &mut out, &mut oe, &mut o7, &src[last..ms], enc)?; } else { out.extend_from_slice(&src[last..ms]); }
        if q.get(1) == NIL { q.set(1, regexp::to_regexp(c, q.get(0))?); }
        // the frozen copy of the source shared by every MatchData
        if q.get(2) == NIL { let sv = c.str_new_like(slf.v(c), src.clone()); obj_set_flags(sv, FL_FROZEN); q.set(2, sv); }
        q.set(3, regexp::match_new(c, q.get(1), q.get(2), g.clone()));
        crate::builtins::svar::set_last_match(c, q.get(3));
        if hash_rep {
            let key = c.str_new_like(slf.v(c), src[ms..me].to_vec());
            let v = crate::hash::hash_aref(c, a.arg(1).v(c), key)?;
            let sv = crate::rt::srb_tostr(c, v)?;
            q.set(5, sv);
            if watch { str_mod_check(c, slf.v(c), src.len())?; }
            let sv = q.get(5);
            if global { let (b, e) = (c.str_bytes(sv).to_vec(), c.str_enc(sv)); buf_cat(c, &mut out, &mut oe, &mut o7, &b, e)?; }
            else { renc = join_enc(c, renc, src_ascii, sv)?; out.extend_from_slice(c.str_bytes(q.get(5))); }
        } else if str_rep {
            let ex = match expand_repl(c, c.str_bytes(q.get(4)), &src, &g, q.get(1)) { Ok(ex) => ex, Err(e) => return Err(e.raise(c)) };
            if global {
                // rb_reg_regsub: the expansion takes the replacement's encoding unless only the groups are non-ASCII
                let re_ = c.str_enc(q.get(4));
                let e = if is_ascii(&ex) || !is_ascii(c.str_bytes(q.get(4))) { re_ } else { enc };
                buf_cat(c, &mut out, &mut oe, &mut o7, &ex, e)?;
            } else { renc = join_enc(c, renc, src_ascii, q.get(4))?; out.extend(ex); }
        } else {
            let mstr = c.str_new_like(slf.v(c), src[ms..me].to_vec());
            q.set(5, yield1(c, blk, mstr)?);
            if bang && c.str_bytes(slf.v(c)) != &src[..] { return err(c, c.vm().c_runtime_error.get(), "string modified"); }
            if watch { str_mod_check(c, slf.v(c), src.len())?; }
            crate::builtins::svar::set_last_match(c, q.get(3));
            let sv = crate::rt::srb_tostr(c, q.get(5))?;
            q.set(5, sv);
            if global { let (b, e) = (c.str_bytes(sv).to_vec(), c.str_enc(sv)); buf_cat(c, &mut out, &mut oe, &mut o7, &b, e)?; }
            else { renc = join_enc(c, renc, src_ascii, sv)?; out.extend_from_slice(c.str_bytes(q.get(5))); }
        }
        changed = true;
        last = me;
        if me == ms {
            if ms < src.len() {
                let l = enc_char_len(&src, ms, enc);
                if global { buf_cat(c, &mut out, &mut oe, &mut o7, &src[ms..ms + l], enc)?; } else { out.extend_from_slice(&src[ms..ms + l]); }
                last = ms + l; i = ms + l;
            } else { i = ms + 1; }
        } else { i = me; }
        if !global || i > src.len() { break; }
    }
    if !changed { crate::builtins::svar::set_last_match(c, NIL); return Ok(None); }
    if last < src.len() { if global { buf_cat(c, &mut out, &mut oe, &mut o7, &src[last..], enc)?; } else { out.extend_from_slice(&src[last..]); } }
    Ok(Some((out, if global { oe } else { renc })))
    })
}
/// rb_enc_cr_str_buf_cat: append `b` (encoding `e`) to `out` (encoding `*oe`; `*o7`: ASCII only so far,
/// None until an append of another encoding needs it).
fn buf_cat(c: &mut Ctx, out: &mut Vec<u8>, oe: &mut u8, o7: &mut Option<bool>, b: &[u8], e: u8) -> Result<(), Esc> {
    if *oe != e { buf_cat_enc(c, out, oe, o7, b, e)?; } else { *o7 = None; }
    out.extend_from_slice(b);
    Ok(())
}
#[cold]
fn buf_cat_enc(c: &mut Ctx, out: &mut Vec<u8>, oe: &mut u8, o7: &mut Option<bool>, b: &[u8], e: u8) -> Result<(), Esc> {
    use crate::builtins::encoding as en;
    if !en::ascii_compat(*oe) || !en::ascii_compat(e) {
        if b.is_empty() { return Ok(()); }
        if out.is_empty() { *oe = e; *o7 = Some(false); return Ok(()); }
        return Err(en::compat_error(c, *oe, e));
    }
    let a7 = o7.unwrap_or_else(|| is_ascii(out));
    let p7 = is_ascii(b);
    if !a7 && !p7 { return Err(en::compat_error(c, *oe, e)); }
    if a7 && !p7 { *oe = e; }
    *o7 = Some(a7 && p7);
    Ok(())
}
/// Result encoding after splicing replacement `rv` into a subject (rb_enc_check rules).
fn join_enc(c: &mut Ctx, renc: u8, src_ascii: bool, rv: Value) -> Result<u8, Esc> {
    use crate::builtins::encoding as en;
    let re = c.str_enc(rv);
    if re == renc || (is_ascii(c.str_bytes(rv)) && en::ascii_compat(renc) && en::ascii_compat(re)) { return Ok(renc); }
    if src_ascii && en::ascii_compat(renc) && en::ascii_compat(re) { return Ok(re); }
    Err(en::compat_error(c, renc, re))
}
fn sub_result(c: &mut Ctx, slf: Value, r: Option<(Vec<u8>, u8)>) -> Value {
    match r { Some((v, e)) => c.str_from_vec_enc(v, e), None => c.str_copy(slf) }
}
/// sub! / gsub!: the receiver takes the result.
fn sub_bang(c: &mut Ctx, slf: impl Rooted, r: Option<(Vec<u8>, u8)>) -> RV {
    match r { Some((v, e)) => { let s = c.str_modify(slf.v(c))?; s.set_bytes(v.into()); s.set_enc(e); Ok(slf.v(c)) } None => Ok(NIL) }
}
cfa!(s_sub, |c, a, blk| { let r = subst(c, a, blk, false, false)?; Ok(sub_result(c, a.recv().v(c), r)) });
cfa!(s_gsub, |c, a, blk| {
    if a.len() == 1 && blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"gsub"), &a.vals(c), NIL); }
    let r = subst(c, a, blk, true, false)?; Ok(sub_result(c, a.recv().v(c), r))
});
cfa!(s_sub_b, |c, a, blk| { check_frozen(c, a.recv().v(c))?; if a.len() == 1 && blk.is_null() { return argc_err(c, 1, 2, 2); } let r = subst(c, a, blk, false, true)?; sub_bang(c, a.recv(), r) });
cfa!(s_gsub_b, |c, a, blk| { if a.len() == 1 && blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"gsub!"), &a.vals(c), NIL); } check_frozen(c, a.recv().v(c))?; let r = subst(c, a, blk, true, true)?; sub_bang(c, a.recv(), r) });
/// The byte length of the character at `i` in a non-UTF-8 encoding (an empty match steps over it), at most to the end.
#[cold]
#[inline(never)]
fn step_len_other(b: &[u8], i: usize, enc: u8) -> usize { enc_char_len(b, i, enc).min(b.len() - i) }
cfa!(s_scan, |c, a, blk| {
    let p0 = a.arg(0);
    if !regexp::is_regexp(c, p0.v(c)) && !is_string(p0.v(c)) && !(p0.v(c).is_heap() && respond_to(c, p0.v(c), s::to_str, true)) {
        return type_err(c, format!("wrong argument type {} (expected Regexp)", class_name_for_err(c, p0.v(c))));
    }
    let p = if regexp::is_regexp(c, p0.v(c)) { p0.v(c) } else { expect_str(c, p0.v(c))? };
    if is_string(p) { compat(c, a.recv().v(c), p)?; }
    check_valid(c, a.recv().v(c))?;
    let re = regexp::to_regexp(c, p)?;
    // parked: the Regexp (maybe new), the result, the match and a groups Array (each allocates more)
    c.park(4, |c, pk| {
    pk.set(0, re);
    let md = regexp::prepare_valid(c, re, a.recv().v(c))?;
    let src = c.str_bytes(a.recv().v(c)).to_vec();
    pk.set(1, c.ary_new());
    let mut i = 0;
    let enc = c.str_enc(a.recv().v(c));
    let mut any = false;
    let mut last = None;   // without a block only the last match becomes $~ (each MatchData snapshots the string)
    while i <= src.len() {
        let Some(g) = regexp::search_raw_e(c, pk.get(0), &src, i, md) else { break };
        let (ms, me) = g[0].unwrap();
        let m = if blk.is_null() { last = Some(g.clone()); NIL } else { let m = regexp::match_new(c, pk.get(0), a.recv().v(c), g.clone()); pk.set(2, m); crate::builtins::svar::set_last_match(c, pk.get(2)); pk.get(2) };
        pk.set(2, m);
        let item = if g.len() == 1 { c.str_new_like(a.recv().v(c), src[ms..me].to_vec()) } else {
            pk.set(3, c.ary_new());
            for gi in g.iter().skip(1) { let it = match gi { Some((x, y)) => c.str_new_like(a.recv().v(c), src[*x..*y].to_vec()), None => NIL }; c.ary_push(pk.get(3), it); }
            pk.get(3)
        };
        if !blk.is_null() { yield1(c, blk, item)?; str_mod_check(c, a.recv().v(c), src.len())?; crate::builtins::svar::set_last_match(c, pk.get(2)); any = true; } else { c.ary_push(pk.get(1), item); }
        i = if me == ms { me + if me < src.len() { if enc == crate::object::ENC_UTF8 { char_len_at(&src, me) } else { step_len_other(&src, me, enc) } } else { 1 } } else { me };
    }
    if !any && last.is_none() { crate::builtins::svar::set_last_match(c, NIL); }   // CRuby: no match leaves $~ nil
    if !blk.is_null() { return Ok(a.recv().v(c)); }
    if let Some(g) = last { let m = regexp::match_new(c, pk.get(0), a.recv().v(c), g); crate::builtins::svar::set_last_match(c, m); }
    Ok(pk.get(1))
    })
});
/// tr-style character set: (negated, codes).
type TrSet = (bool, Vec<u32>);
fn tr_set(c: &mut Ctx, v: Value, allow_neg: bool) -> Result<TrSet, Esc> {
    check_valid(c, v)?;
    let chars: Vec<u32> = codes_of(c, v).into_iter().map(|x| x.0).collect();
    let (neg, chars) = if allow_neg && chars.len() > 1 && chars[0] == '^' as u32 { (true, &chars[1..]) } else { (false, &chars[..]) };
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        let (a0, adv) = if chars[i] == '\\' as u32 && i + 1 < chars.len() { (chars[i + 1], 2) } else { (chars[i], 1) };
        if i + adv + 1 < chars.len() && chars[i + adv] == '-' as u32 {
            let j = i + adv + 1;
            let (b0, adv2) = if chars[j] == '\\' as u32 && j + 1 < chars.len() { (chars[j + 1], 2) } else { (chars[j], 1) };
            if a0 > b0 {
                let enc = c.str_enc(v);
                let mut rs = code_to_bytes_lossy(enc, a0); rs.push(b'-'); rs.extend(code_to_bytes_lossy(enc, b0));
                let shown = inspect_bytes(&rs, enc);
                return arg_err(c, format!("invalid range {} in string transliteration", shown));
            }
            for x in a0..=b0 { out.push(x); }
            i = j + adv2;
        } else { out.push(a0); i += adv; }
    }
    Ok((neg, out))
}
fn code_to_bytes_lossy(enc: u8, cp: u32) -> Vec<u8> { crate::builtins::encoding::code_to_bytes(enc, cp).unwrap_or_default() }
fn tr_impl(c: &mut Ctx, a: Args<'_>, squeeze: bool) -> Result<(Vec<u8>, bool), Esc> {
    // the converted `from` / `to` parked while the other is converted; the receiver is read after the last conversion
    let (neg, f, t) = c.park(2, |c, p| {
        let from = expect_str(c, a.arg(0).v(c))?; p.set(0, from);
        let to = expect_str(c, a.arg(1).v(c))?; p.set(1, to);
        compat(c, a.recv().v(c), p.get(0))?; compat(c, a.recv().v(c), p.get(1))?;
        let (neg, f) = tr_set(c, p.get(0), true)?;
        let (_, t) = tr_set(c, p.get(1), false)?;
        Ok((neg, f, t))
    })?;
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok((vec![], false)); }
    check_valid(c, a.recv().v(c))?;
    let enc = c.str_enc(a.recv().v(c));
    let mut out = Vec::with_capacity(c.str_bytes(a.recv().v(c)).len());
    let mut last: Option<u32> = None; let mut hit = false;
    for (cp, s, e) in codes_of(c, a.recv().v(c)) {
        let pos = f.iter().position(|&x| x == cp);
        let mapped = if neg { if pos.is_none() { Some(t.last().copied()) } else { None } }
                     else { pos.map(|p| if t.is_empty() { None } else { Some(*t.get(p).unwrap_or(t.last().unwrap())) }) };
        hit |= mapped.is_some();
        match mapped {
            Some(None) => { last = None; }
            Some(Some(m)) => {
                if squeeze && last == Some(m) { continue; }
                match crate::builtins::encoding::code_to_bytes(enc, m) { Some(bs) => out.extend(bs), None => out.extend_from_slice(&c.str_bytes(a.recv().v(c))[s..e]) }
                last = Some(m);
            }
            None => { out.extend_from_slice(&c.str_bytes(a.recv().v(c))[s..e]); last = None; }
        }
    }
    Ok((out, hit))
}
/// String#tr(hash): each key (one character) maps to its value String (empty deletes); the
/// pairs are copied into an Array so the to_str conversions can run Ruby code.
fn tr_hash_impl(c: &mut Ctx, a: Args<'_>) -> Result<(Vec<u8>, bool), Esc> {
    let table: std::collections::HashMap<u32, Vec<u8>> = c.park(2, |c, q| {
        let arr = c.ary_new_capa(2 * c.hash_len(a.arg(0).v(c)));
        q.set(0, arr);
        // walked by index, each value re-read after the key's push (a push may collect)
        let mut i = 0;
        while let Some((k, _)) = c.hash_entry_at(a.arg(0).v(c), i) {
            if k != UNDEF {
                c.ary_push(q.get(0), k);
                let v = c.hash_entry_at(a.arg(0).v(c), i).map_or(NIL, |e| e.1);
                c.ary_push(q.get(0), v);
            }
            i += 1;
        }
        let mut t = std::collections::HashMap::new();
        for i in 0..c.ary_len(q.get(0)) / 2 {
            let k = c.ary_get(q.get(0), 2 * i);
            let ks = expect_str(c, k)?; q.set(1, ks);
            let v = c.ary_get(q.get(0), 2 * i + 1);
            let vs = expect_str(c, v)?;
            let cps = codes_of(c, q.get(1));
            if cps.len() != 1 { return arg_err(c, "keys must be of size 1"); }
            t.insert(cps[0].0, c.str_bytes(vs).to_vec());
        }
        Ok(t)
    })?;
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok((vec![], false)); }
    check_valid(c, a.recv().v(c))?;
    let mut out = Vec::with_capacity(c.str_bytes(a.recv().v(c)).len());
    let mut hit = false;
    for (cp, s, e) in codes_of(c, a.recv().v(c)) {
        match table.get(&cp) { Some(r) => { hit = true; out.extend_from_slice(r); } None => out.extend_from_slice(&c.str_bytes(a.recv().v(c))[s..e]) }
    }
    Ok((out, hit))
}
fn tr_args(c: &mut Ctx, a: Args<'_>) -> Result<(Vec<u8>, bool), Esc> {
    if a.len() == 1 {
        if !is_hash(a.arg(0).v(c)) { return type_err(c, format!("wrong argument type {} (expected Hash)", class_name_for_err(c, a.arg(0).v(c)))); }
        return tr_hash_impl(c, a);
    }
    if a.len() != 2 { return argc_err(c, a.len(), 1, 2); }
    tr_impl(c, a, false)
}
cfa!(s_tr, |c, a, b_| { let (v, _) = tr_args(c, a)?; Ok(c.str_new_like(a.recv().v(c), v)) });
cfa!(s_tr_b, |c, a, b_| { let (v, hit) = tr_args(c, a)?; check_frozen(c, a.recv().v(c))?; if !hit { return Ok(NIL); } c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c)) });
cfa!(s_tr_s, |c, a, b_| { let (v, _) = tr_impl(c, a, true)?; Ok(c.str_new_like(a.recv().v(c), v)) });
cfa!(s_tr_s_b, |c, a, b_| { let (v, hit) = tr_impl(c, a, true)?; check_frozen(c, a.recv().v(c))?; if !hit { return Ok(NIL); } c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c)) });
fn in_sets(ch: u32, sets: &[TrSet]) -> bool { sets.iter().all(|(neg, s)| s.contains(&ch) != *neg) }
fn sets_of(c: &mut Ctx, a: Args<'_>) -> Result<Vec<TrSet>, Esc> {
    let mut v = vec![];
    for i in 0..a.len() { let s2 = expect_str(c, a.arg(i).v(c))?; compat(c, a.recv().v(c), s2)?; v.push(tr_set(c, s2, true)?); }
    Ok(v)
}
/// Bytes of slf without (keep=false) / only (keep=true) the characters in the sets.
fn filter_chars(c: &mut Ctx, slf: Value, sets: &[TrSet]) -> Result<Vec<u8>, Esc> {
    check_valid(c, slf)?;
    let mut out = vec![];
    for (cp, s, e) in codes_of(c, slf) { if !in_sets(cp, sets) { out.extend_from_slice(&c.str_bytes(slf)[s..e]); } }
    Ok(out)
}
cfa!(s_delete, |c, a, b_| {
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok(c.str_new_like(a.recv().v(c), vec![])); }
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    let sets = sets_of(c, a)?;
    let v = filter_chars(c, a.recv().v(c), &sets)?;
    Ok(c.str_new_like(a.recv().v(c), v))
});
cfa!(s_delete_b, |c, a, b_| {
    // rb_str_delete_bang: an empty receiver first, then the sets, then str_modify
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok(NIL); }
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    let sets = sets_of(c, a)?;
    check_frozen(c, a.recv().v(c))?;
    let v = filter_chars(c, a.recv().v(c), &sets)?;
    if v.len() == c.str_bytes(a.recv().v(c)).len() { return Ok(NIL); }
    c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c))
});
cfa!(s_count, |c, a, b_| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    let sets = sets_of(c, a)?;
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok(Value::fix(0)); }
    check_valid(c, a.recv().v(c))?;
    Ok(Value::fix(codes_of(c, a.recv().v(c)).into_iter().filter(|x| in_sets(x.0, &sets)).count() as i64))
});
fn squeeze_impl(c: &mut Ctx, a: Args<'_>) -> Result<Vec<u8>, Esc> {
    let sets = sets_of(c, a)?;
    if c.str_bytes(a.recv().v(c)).is_empty() { return Ok(vec![]); }
    check_valid(c, a.recv().v(c))?;
    let mut out = vec![]; let mut last = None;
    for (cp, s, e) in codes_of(c, a.recv().v(c)) {
        if Some(cp) == last && (sets.is_empty() || in_sets(cp, &sets)) { continue; }
        out.extend_from_slice(&c.str_bytes(a.recv().v(c))[s..e]); last = Some(cp);
    }
    Ok(out)
}
cfa!(s_squeeze, |c, a, b_| { let v = squeeze_impl(c, a)?; Ok(c.str_new_like(a.recv().v(c), v)) });
cfa!(s_squeeze_b, |c, a, b_| { let v = squeeze_impl(c, a)?; check_frozen(c, a.recv().v(c))?; if v.len() == c.str_bytes(a.recv().v(c)).len() { return Ok(NIL); } c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c)) });
/// A Vec with room for `n` bytes, or NoMemoryError (CRuby's failed malloc).
fn reserve_bytes(c: &mut Ctx, n: usize) -> Result<Vec<u8>, Esc> {
    let mut v = Vec::new();
    // ruby_xmalloc: a size (with the terminator) that is negative as ssize_t
    if n as u64 >= i64::MAX as u64 { return err(c, c.vm().c_no_memory_error.get(), "too large allocation size"); }
    if v.try_reserve_exact(n).is_err() { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    Ok(v)
}
fn justify(c: &mut Ctx, a: Args<'_>, mode: u8) -> RV {
    a.check_argc(c, 1, 2)?;
    let w = num_to_long(c, a.arg(0).v(c))?;
    let (padchars, enc) = if a.len() > 1 {
        let p = expect_str(c, a.arg(1).v(c))?;
        let enc = compat(c, a.recv().v(c), p)?;
        (c.chars_of(p), enc)
    } else { (vec![b" ".to_vec()], c.str_enc(a.recv().v(c))) };
    if padchars.is_empty() { return arg_err(c, "zero width padding"); }
    let n = c.str_char_len(a.recv().v(c)) as i64;
    if w <= n { return Ok(c.str_copy(a.recv().v(c))); }
    let total = (w - n) as usize;
    let maxw = padchars.iter().map(|p| p.len()).max().unwrap_or(1);
    let Some(bytes) = total.checked_mul(maxw).and_then(|t| t.checked_add(c.str_bytes(a.recv().v(c)).len())).filter(|&t| t < isize::MAX as usize) else { return arg_err(c, "argument too big") };
    let mut out = reserve_bytes(c, bytes)?;
    let mk = |out: &mut Vec<u8>, k: usize| { for i in 0..k { out.extend_from_slice(&padchars[i % padchars.len()]); } };
    let (l, r) = match mode { b'l' => (0, total), b'r' => (total, 0), _ => (total / 2, total - total / 2) };
    mk(&mut out, l); out.extend_from_slice(c.str_bytes(a.recv().v(c))); mk(&mut out, r);
    Ok(c.str_from_vec_enc(out, enc))
}
cfa!(s_ljust, |c, a, b_| justify(c, a, b'l'));
cfa!(s_rjust, |c, a, b_| justify(c, a, b'r'));
cfa!(s_center, |c, a, b_| justify(c, a, b'c'));
cfa!(#[inline] s_empty, |c, a, b_| Ok(Value::bool(c.str_bytes(a.recv().v(c)).is_empty())));
cfa!(s_replace, |c, a, b_| { let o = expect_str(c, a.arg(0).v(c))?; let nb = c.str_bytes(o).to_vec(); let e = c.str_enc(o); let r = c.str_modify(a.recv().v(c))?; r.set_bytes(nb.into()); r.set_enc(e); Ok(a.recv().v(c)) });
cfa!(s_clear, |c, a, b_| { c.str_modify(a.recv().v(c))?.b.clear(); Ok(a.recv().v(c)) });
cfa!(s_insert, |c, a, b_| {
    let pos = num_to_long(c, a.arg(0).v(c))?;
    let beg = if pos == -1 { c.str_char_len(a.recv().v(c)) as i64 } else if pos < 0 { pos + 1 } else { pos };
    str_update(c, a.recv(), beg, 0, a.arg(1).v(c))?;
    Ok(a.recv().v(c))
});
cfa!(s_prepend, |c, a, b_| { let mut pre = vec![]; for i in 0..a.len() { let x = a.arg(i); let o = expect_str(c, x.v(c))?; pre.extend_from_slice(c.str_bytes(o)); } c.str_modify(a.recv().v(c))?.b.splice(0..0, pre); Ok(a.recv().v(c)) });
cfa!(s_ord, |c, a, b_| {
    let v = c.str_bytes(a.recv().v(c));
    if v.is_empty() { return arg_err(c, "empty string"); }
    let enc = c.str_enc(a.recv().v(c));
    match crate::builtins::encoding::precise_len(enc, v, 0) {
        Some(l) => Ok(Value::fix(crate::builtins::encoding::char_code(enc, &v[..l]) as i64)),
        None => arg_err(c, format!("invalid byte sequence in {}", crate::builtins::encoding::enc_name(enc))),
    }
});
cfa!(s_sum, |c, a, b_| { a.check_argc(c, 0, 1)?; let bits = if a.is_empty() { 16 } else { num_to_int32(c, a.arg(0).v(c))? }; let s2: u64 = c.str_bytes(a.recv().v(c)).iter().map(|&x| x as u64).sum(); Ok(Value::fix(if bits > 0 && bits < 63 { (s2 & ((1 << bits) - 1)) as i64 } else { s2 as i64 })) });
cfa!(s_succ, |c, a, b_| Ok(c.str_new_like(a.recv().v(c), succ_enc(c.str_bytes(a.recv().v(c)), c.str_enc(a.recv().v(c))))));
cfa!(s_succ_b, |c, a, b_| { let v = succ_enc(c.str_bytes(a.recv().v(c)), c.str_enc(a.recv().v(c))); c.str_modify(a.recv().v(c))?.set_bytes(v.into()); Ok(a.recv().v(c)) });
cfa!(s_upto, |c, a, blk| { a.check_argc(c, 1, 2)?;
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), s::upto, &a.vals(c), NIL); }
    let last = expect_str(c, a.arg(0).v(c))?;
    compat(c, a.recv().v(c), last)?;
    let excl = a.len() > 1 && a.arg(1).v(c).truthy();
    let lb = c.str_bytes(last).to_vec();
    // numeric strings iterate numerically
    let all_digits = |v: &[u8]| !v.is_empty() && v.iter().all(|x| x.is_ascii_digit());
    if all_digits(c.str_bytes(a.recv().v(c))) && all_digits(&lb) && c.str_bytes(a.recv().v(c)).len() <= lb.len() {
        let (x, y): (i64, i64) = (String::from_utf8_lossy(c.str_bytes(a.recv().v(c))).parse().unwrap_or(0), String::from_utf8_lossy(&lb).parse().unwrap_or(0));
        let w = c.str_bytes(a.recv().v(c)).len();
        let mut i = x;
        while if excl { i < y } else { i <= y } { let s2 = c.str_new(format!("{:0w$}", i, w = w).as_bytes()); yield1(c, blk, s2)?; i += 1; }
        return Ok(a.recv().v(c));
    }
    if c.str_bytes(a.recv().v(c)).len() == 1 && lb.len() == 1 && c.str_bytes(a.recv().v(c))[0] < 0x80 && lb[0] < 0x80 {
        let (x, y) = (c.str_bytes(a.recv().v(c))[0], lb[0]);
        if x > y || (excl && x == y) { return Ok(a.recv().v(c)); }
        let mut ch = x;
        loop { if excl && ch == y { break; } let s2 = c.str_new_like(a.recv().v(c), vec![ch]); yield1(c, blk, s2)?; if ch == y { break; } ch += 1; }
        return Ok(a.recv().v(c));
    }
    let mut cur = c.str_bytes(a.recv().v(c)).to_vec();
    if cur > lb { return Ok(a.recv().v(c)); }
    // rb_str_upto_each: stop at end.succ (so "".upto("") is empty), and when the current string becomes empty
    let after_end = succ_enc(&lb, c.str_enc(a.recv().v(c)));
    loop {
        if cur == after_end { break; }
        if excl && cur == lb { break; }
        let s2 = c.str_new_like(a.recv().v(c), cur.clone());
        yield1(c, blk, s2)?;
        if !excl && cur == lb { break; }
        cur = succ_enc(&cur, c.str_enc(a.recv().v(c)));
        if excl && cur == lb { break; }
        if cur.len() > lb.len() || cur.is_empty() { break; }
    }
    Ok(a.recv().v(c))
});
cfa!(s_hex, |c, a, b_| { need_ascii_compat(c, a.recv().v(c))?; let n = str_to_big(c.str_bytes(a.recv().v(c)), 16, false); Ok(n.map_or(Value::fix(0), |n| c.big_to_value(n))) });
cfa!(s_oct, |c, a, b_| {
    need_ascii_compat(c, a.recv().v(c))?;
    // rb_str_to_inum(str, -8): octal unless a 0x / 0b / 0o / 0d prefix follows the sign
    let b = c.str_bytes(a.recv().v(c));
    let mut i = 0; while i < b.len() && (b[i] == b' ' || (9..=13).contains(&b[i])) { i += 1; }
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') { i += 1; }
    let base = if i + 1 < b.len() && b[i] == b'0' { match b[i + 1] | 0x20 { b'x' => 16, b'b' => 2, b'd' => 10, _ => 8 } } else { 8 };
    let n = str_to_big(b, base, false);
    Ok(n.map_or(Value::fix(0), |n| c.big_to_value(n)))
});
cfa!(s_freeze, |c, a, b_| {
    if obj_flags(a.recv().v(c)) & (FL_FROZEN | FL_TMPLOCK) == FL_TMPLOCK { return Err(raise_frozen_or_locked(c, a.recv().v(c))); }
    obj_set_flags(a.recv().v(c), FL_FROZEN); obj_clear_flags(a.recv().v(c), FL_CHILLED_ANY); Ok(a.recv().v(c))
});
cfa!(s_uplus, |c, a, b_| if obj_flags(a.recv().v(c)) & (FL_FROZEN | FL_CHILLED_ANY) != 0 { Ok(c.str_copy(a.recv().v(c))) } else { Ok(a.recv().v(c)) });
cfa!(s_uminus, |c, a, b_| {
    let has_iv = c.vm().gen_ivars.borrow().get(&(a.recv().v(c).raw() as usize)).map(|v| !v.is_empty()).unwrap_or(false);
    if obj_klass(a.recv().v(c)) != c.vm().c_string.get() || has_iv {
        if is_frozen(a.recv().v(c)) { return Ok(a.recv().v(c)); }
        let v = c.str_copy(a.recv().v(c)); obj_set_klass(v, obj_klass(a.recv().v(c))); obj_set_flags(v, FL_FROZEN); return Ok(v);
    }
    let key = c.str_bytes(a.recv().v(c)).to_vec();
    if let Some(&v) = c.vm().frozen_lits.borrow().get(&key) { if c.str_enc(v) == c.str_enc(a.recv().v(c)) { return Ok(v); } }
    // a bare frozen receiver becomes the pool entry itself
    let v = if is_frozen(a.recv().v(c)) { a.recv().v(c) } else { let v = c.str_new_enc(&key, c.str_enc(a.recv().v(c))); obj_set_flags(v, FL_FROZEN); crate::gc::fixed(c, v) };
    c.vm().frozen_lits.borrow_mut().insert(key, v);
    Ok(v)
});
cfa!(s_encoding, |c, a, b_| crate::builtins::misc::encoding_value(c, c.str_enc(a.recv().v(c))));
cfa!(s_force_encoding, |c, a, b_| { let e = crate::builtins::encoding::to_enc(c, a.arg(0).v(c))?; check_frozen(c, a.recv().v(c))?; c.rstring_mut(a.recv().v(c)).set_enc(e); Ok(a.recv().v(c)) });
cfa!(s_b, |c, a, b_| Ok(c.str_copy_enc(a.recv().v(c), ENC_BINARY)));
cfa!(s_valid_encoding, |c, a, b_| Ok(Value::bool(crate::builtins::encoding::is_valid(c.str_enc(a.recv().v(c)), c.str_bytes(a.recv().v(c))))));
cfa!(s_ascii_only, |c, a, b_| Ok(Value::bool(crate::builtins::encoding::ascii_compat(c.str_enc(a.recv().v(c))) && is_ascii(c.str_bytes(a.recv().v(c))))));
/// unicode_normalize_common: the work is done by the stdlib's unicode_normalize/normalize.rb.
fn unicode_normalize_common(c: &mut Ctx, a: crate::args::Args, id: &[u8]) -> RV {
    a.check_argc(c, 0, 1)?;
    let f = c.str_new(b"unicode_normalize/normalize.rb");
    crate::builtins::kernel::require_feature(c, f, false)?;
    let m = const_get_at(c, c.vm().c_object.get(), intern(b"UnicodeNormalize")).unwrap_or(NIL);
    // the receiver and arguments read after the last GC point
    let mut args = vec![a.recv().v(c)]; args.extend_from_slice(&a.vals(c));
    funcall(c, m, intern(id), &args, std::ptr::null())
}
cfa!(s_unicode_normalize, |c, a, b_| unicode_normalize_common(c, a, b"normalize"));
cfa!(s_unicode_normalize_b, |c, a, b_| { let r = unicode_normalize_common(c, a, b"normalize")?; s_replace::call(c, a.recv().v(c), &[r], b_) });
cfa!(s_unicode_normalized_p, |c, a, b_| unicode_normalize_common(c, a, b"normalized?"));
/// String#scrub with `rep` (nil: the default replacement); None if valid.
pub fn scrub_bytes(c: &mut Ctx, s: Value, rep: Value) -> Result<Option<Vec<u8>>, Esc> { crate::args::rooted(c, s, |c, s| scrub_impl(c, s, &[rep], Blk::NONE)) }
/// scrub core: None if the string is valid.
fn scrub_impl(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk) -> Result<Option<Vec<u8>>, Esc> {
    use crate::builtins::encoding as en;
    let enc = c.str_enc(slf.v(c));
    check_argc(c, a, 0, 1)?;
    if en::is_valid(enc, c.str_bytes(slf.v(c))) { return Ok(None); }
    let rep = match a.first() { Some(&r) if r != NIL => { let r = expect_str(c, r)?; Some(r) } _ => None };
    if let Some(r) = rep {
        let re = c.str_enc(r);
        if !en::is_valid(re, c.str_bytes(r)) { return arg_err(c, format!("replacement must be valid byte sequence '{}'", inspect_bytes(c.str_bytes(r), c.str_enc(r)))); }
        if re != enc && !(is_ascii(c.str_bytes(r)) && en::ascii_compat(enc)) { return Err(en::compat_error(c, enc, re)); }
    }
    // str_scrub: U+FFFD for UTF-8 / 16 / 32 only (not CESU-8)
    let default_rep = if en::is_unicode(enc) && en::kind(enc) != en::EK::Cesu8 { en::code_to_bytes(enc, 0xfffd).unwrap() } else { en::from_unicode(enc, '?' as u32).unwrap_or(vec![b'?']) };
    let src = c.str_bytes(slf.v(c)).to_vec();
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if let Some(l) = en::precise_len(enc, &src, i) { out.extend_from_slice(&src[i..i + l]); i += l; continue; }
        let n = en::invalid_len(enc, &src, i);
        if let Some(r) = rep { out.extend_from_slice(c.str_bytes(r)); }
        else if !blk.is_null() {
            let bad = c.str_new_enc(&src[i..i + n], enc);
            let v = yield1(c, blk, bad)?;
            let s2 = expect_str(c, v)?;
            str_mod_check(c, slf.v(c), src.len())?;
            if !en::is_valid(c.str_enc(s2), c.str_bytes(s2)) { return arg_err(c, format!("replacement must be valid byte sequence '{}'", inspect_bytes(c.str_bytes(s2), c.str_enc(s2)))); }
            out.extend_from_slice(c.str_bytes(s2));
        } else { out.extend_from_slice(&default_rep); }
        i += n;
    }
    Ok(Some(out))
}
cfa!(s_scrub, |c, a, blk| { let v = scrub_impl(c, a.recv(), &a.vals(c), blk)?; Ok(c.str_new_like(a.recv().v(c), v.unwrap_or_else(|| c.str_bytes(a.recv().v(c)).to_vec()))) });
cfa!(s_scrub_b, |c, a, blk| { if let Some(v) = scrub_impl(c, a.recv(), &a.vals(c), blk)? { c.str_modify(a.recv().v(c))?.set_bytes(v.into()); } Ok(a.recv().v(c)) });
/// to_str-convertible other string for casecmp, or None.
fn casecmp_other(c: &mut Ctx, slf: impl Rooted, o: Value) -> Result<Option<Value>, Esc> {
    let o = if is_string(o) { o } else if o.is_heap() && respond_to(c, o, s::to_str, true) { expect_str(c, o)? } else { return type_err(c, format!("no implicit conversion of {} into String", class_name_for_err(c, o))) };
    if crate::builtins::encoding::compatible(c, slf.v(c), o).is_none() { return Ok(None); }
    Ok(Some(o))
}
/// ASCII case folding for casecmp.
fn casefold_ascii(c: &Ctx, v: Value) -> Vec<u8> {
    let r = c.rstring(v);
    if crate::builtins::encoding::ascii_compat(r.enc()) { return r.b.iter().map(|c| c.to_ascii_lowercase()).collect(); }
    let mut out = vec![];
    for (cp, s0, e0) in codes_of(c, v) {
        if cp < 128 { out.extend(crate::builtins::encoding::code_to_bytes(r.enc(), (cp as u8).to_ascii_lowercase() as u32).unwrap_or_default()); }
        else { out.extend_from_slice(&r.b[s0..e0]); }
    }
    out
}
cfa!(s_casecmp, |c, a, b_| {
    if !is_string(a.arg(0).v(c)) && !(a.arg(0).v(c).is_heap() && respond_to(c, a.arg(0).v(c), s::to_str, true)) { return Ok(NIL); }
    let Some(o) = casecmp_other(c, a.recv(), a.arg(0).v(c))? else { return Ok(NIL) };
    let (x, y) = (casefold_ascii(c, a.recv().v(c)), casefold_ascii(c, o));
    Ok(Value::fix(x.cmp(&y) as i64))
});
cfa!(s_casecmp_p, |c, a, b_| {
    if !is_string(a.arg(0).v(c)) && !(a.arg(0).v(c).is_heap() && respond_to(c, a.arg(0).v(c), s::to_str, true)) { return Ok(NIL); }
    let Some(o) = casecmp_other(c, a.recv(), a.arg(0).v(c))? else { return Ok(NIL) };
    // a Unicode encoding other than UTF-8 folds by its characters too
    let f = |c: &Ctx, v: Value| { let r = c.rstring(v); if r.enc() != ENC_UTF8 && crate::builtins::encoding::is_unicode(r.enc()) && crate::builtins::encoding::is_valid(r.enc(), &r.b) { fold_case(&regexp::to_utf8_form(&r.b, r.enc()), ENC_UTF8) } else { fold_case(&r.b, r.enc()) } };
    Ok(Value::bool(f(c, a.recv().v(c)) == f(c, o)))
});
fn part3(c: &mut Ctx, slf: impl Rooted, ms: usize, me: usize, sep: Value) -> RV {
    // parked: q0 `sep` (a #to_str result only this call holds), q1 the result; each piece pushed as it is made
    c.park(2, |c, q| {
        q.set(0, sep);
        q.set(1, c.ary_new_capa(3));
        let x = c.str_sub(slf.v(c), 0..ms);
        c.ary_push(q.get(1), x);
        let y = if q.get(0) == NIL { c.str_sub(slf.v(c), ms..me) } else { q.get(0) };
        c.ary_push(q.get(1), y);
        let z = c.str_sub(slf.v(c), me..c.str_len(slf.v(c)));
        c.ary_push(q.get(1), z);
        Ok(q.get(1))
    })
}
/// [f0(), f1(), f2()] for partition's not-found results, each pushed as it is made.
fn three(c: &mut Ctx, slf: impl Rooted, f: [fn(&mut Ctx, Value) -> Value; 3]) -> RV {
    c.park(1, |c, q| {
        q.set(0, c.ary_new_capa(3));
        for g in f { let x = g(c, slf.v(c)); c.ary_push(q.get(0), x); }
        Ok(q.get(0))
    })
}
cfa!(s_partition, |c, a, b_| {
    let found = if regexp::is_regexp(c, a.arg(0).v(c)) {
        let m = regexp::search(c, a.arg(0).v(c), a.recv().v(c), 0, true)?;
        if m == NIL { None } else { let g = regexp::rmatch(c, m).unwrap().groups[0].unwrap(); Some((g.0, g.1, NIL)) }
    } else {
        let sep = get_pat_v(c, a.arg(0).v(c))?;
        compat(c, a.recv().v(c), sep)?;
        find_on_boundary(c, a.recv().v(c), sep, 0).map(|i| (i, i + c.str_len(sep), sep))
    };
    Ok(match found {
        Some((ms, me, sep)) => part3(c, a.recv(), ms, me, sep)?,
        None => three(c, a.recv(), [|c, s| c.str_copy(s), |c, s| c.str_sub(s, 0..0), |c, s| c.str_sub(s, 0..0)])?,
    })
});
cfa!(s_rpartition, |c, a, b_| {
    let len = c.str_len(a.recv().v(c));
    let found = if regexp::is_regexp(c, a.arg(0).v(c)) {
        reg_rsearch(c, a.arg(0), a.recv(), len)?.map(|(x, y)| (x, y, NIL))
    } else {
        let sep = get_pat_v(c, a.arg(0).v(c))?;
        compat(c, a.recv().v(c), sep)?;
        rindex_bytes(c, a.recv().v(c), sep, len).map(|i| (i, i + c.str_len(sep), sep))
    };
    Ok(match found {
        Some((ms, me, sep)) => part3(c, a.recv(), ms, me, sep)?,
        None => three(c, a.recv(), [|c, s| c.str_sub(s, 0..0), |c, s| c.str_sub(s, 0..0), |c, s| c.str_copy(s)])?,
    })
});
/// deleted_prefix_length / deleted_suffix_length: bytes to drop (0: none).
fn deleted_affix_len(c: &mut Ctx, slf: impl Rooted, x: Value, suffix: bool) -> Result<usize, Esc> {
    let p = expect_str(c, x)?;
    if !crate::builtins::encoding::is_valid(c.str_enc(p), c.str_bytes(p)) { return Ok(0); }
    compat(c, slf.v(c), p)?;
    let (v, pb) = (c.str_bytes(slf.v(c)), c.str_bytes(p));
    let n = pb.len();
    if n == 0 || v.len() < n { return Ok(0); }
    let at = if suffix { v.len() - n } else { n };
    if (if suffix { &v[at..] } else { &v[..n] }) != pb { return Ok(0); }
    let r = c.rstring(slf.v(c));
    if !enc_single(&r.b, r.enc()) { let mut i = 0; while i < at { i += enc_char_len(&r.b, i, r.enc()); } if i != at { return Ok(0); } }
    Ok(n)
}
cfa!(s_delete_prefix, |c, a, b_| { let n = deleted_affix_len(c, a.recv(), a.arg(0).v(c), false)?; let l = c.str_len(a.recv().v(c)); Ok(c.str_sub(a.recv().v(c), n..l)) });
cfa!(s_delete_suffix, |c, a, b_| { let n = deleted_affix_len(c, a.recv(), a.arg(0).v(c), true)?; let l = c.str_len(a.recv().v(c)); Ok(c.str_sub(a.recv().v(c), 0..l - n)) });
cfa!(s_delete_prefix_b, |c, a, b_| { check_frozen(c, a.recv().v(c))?; let n = deleted_affix_len(c, a.recv(), a.arg(0).v(c), false)?; if n == 0 { return Ok(NIL); } c.str_modify(a.recv().v(c))?.b.remove_front(n); Ok(a.recv().v(c)) });
cfa!(s_delete_suffix_b, |c, a, b_| { check_frozen(c, a.recv().v(c))?; let n = deleted_affix_len(c, a.recv(), a.arg(0).v(c), true)?; if n == 0 { return Ok(NIL); } let l = c.str_len(a.recv().v(c)); c.str_modify(a.recv().v(c))?.b.truncate(l - n); Ok(a.recv().v(c)) });
/// rb_str_subpos: char (start, len) -> byte range.
fn subpos(c: &Ctx, v: Value, start: i64, len: i64) -> Option<(usize, usize)> {
    let n = c.str_char_len(v) as i64;
    let st = if start < 0 { start + n } else { start };
    if st < 0 || st > n || len < 0 { return None; }
    Some((char_to_byte(c, v, st as usize)?, char_to_byte(c, v, st.saturating_add(len).min(n) as usize)?))
}
cfa!(s_slice_b, |c, a, b_| {
    a.check_argc(c, 1, 2)?;
    check_frozen(c, a.recv().v(c))?;
    let x = a.arg(0);
    let mut copy_x = false;   // the result is a copy of the String argument
    let (bs, be) = if regexp::is_regexp(c, x.v(c)) {
        let m = regexp::search(c, x.v(c), a.recv().v(c), 0, true)?;
        if m == NIL { return Ok(NIL); }
        // the MatchData parked: the group's #to_int and the copy of the receiver allocate / run Ruby
        let found = crate::args::rooted(c, m, |c, m| {
            let ng = regexp::rmatch(c, m.get()).unwrap().groups.len() as i64;
            let mut nth = 0;
            if a.len() > 1 {
                nth = if a.arg(1).v(c).is_sym() || is_string(a.arg(1).v(c)) { crate::builtins::regexp_methods::group_index(c, m.get(), a.arg(1).v(c))?.unwrap_or(0) as i64 } else { num_to_long(c, a.arg(1).v(c))? };
                if nth < 0 { nth += ng; if nth <= 0 { return Ok(Err(NIL)); } }
            }
            if nth >= ng { return Ok(Err(NIL)); }
            // $~ keeps the pre-mutation text
            if regexp::rmatch(c, m.get()).map(|md| md.str == a.recv().v(c)).unwrap_or(false) { let cp = c.str_copy(a.recv().v(c)); obj_set_flags(cp, FL_FROZEN); if let Some(md) = regexp::rmatch_mut(c, m.get()) { md.str = cp; } }
            Ok(match regexp::rmatch(c, m.get()).unwrap().groups[nth as usize] { Some(g) => Ok(g), None => Err(c.str_new_like(a.recv().v(c), vec![])) })
        })?;
        match found { Ok(g) => g, Err(v) => return Ok(v) }
    } else if a.len() == 2 {
        let (st, ln) = (num_to_long(c, x.v(c))?, num_to_long(c, a.arg(1).v(c))?);
        match subpos(c, a.recv().v(c), st, ln) { Some(r) => r, None => return Ok(NIL) }
    } else if is_string(x.v(c)) {
        compat(c, a.recv().v(c), x.v(c))?;   // raises even when the arg is absent
        let p = match find_on_boundary(c, a.recv().v(c), x.v(c), 0) { Some(p) => p, None => return Ok(NIL) };
        copy_x = true;
        (p, p + c.str_len(x.v(c)))
    } else {
        let r = if is_range(x.v(c)) {
            let n = c.str_char_len(a.recv().v(c)) as i64;
            match crate::range::range_beg_len(c, x.v(c), n, 0)? { Some((st, ln)) => subpos(c, a.recv().v(c), st, ln), None => return Ok(NIL) }
        } else {
            let i = if x.v(c).is_fixnum() { x.v(c).as_fix() } else { num_to_long(c, x.v(c))? };
            subpos(c, a.recv().v(c), i, 1).filter(|r| r.0 < r.1)
        };
        match r { Some(r) => r, None => return Ok(NIL) }
    };
    let res = if copy_x { c.str_copy(x.v(c)) } else { c.str_sub(a.recv().v(c), bs..be) };
    if be > bs {
        // the result parked across str_modify (a chilled receiver warns there)
        return c.park(1, |c, p| { p.set(0, res); c.str_modify(a.recv().v(c))?.b.splice(bs..be, std::iter::empty()); Ok(p.get(0)) });
    }
    Ok(res)
});
cfa!(s_getbyte, |c, a, b_| { let i = num_to_long(c, a.arg(0).v(c))?; let n = c.str_bytes(a.recv().v(c)).len() as i64; let i = if i < 0 { i + n } else { i }; Ok(if i >= 0 && i < n { Value::fix(c.str_bytes(a.recv().v(c))[i as usize] as i64) } else { NIL }) });
cfa!(s_setbyte, |c, a, b_| {
    let i = num_to_long(c, a.arg(0).v(c))?;
    let n = c.str_bytes(a.recv().v(c)).len() as i64;
    let i2 = if i < 0 { i + n } else { i };
    if i2 < 0 || i2 >= n { return err(c, c.vm().c_index_error.get(), format!("index {} out of string", i)); }
    // only the low byte matters: a bignum is masked, not range-checked
    let v = if !a.arg(1).v(c).is_fixnum() && is_integer(a.arg(1).v(c)) { funcall(c, a.arg(1).v(c), intern(b"&"), &[Value::fix(255)], std::ptr::null())?.as_fix() } else { num_to_long(c, a.arg(1).v(c))? };
    let n = c.str_bytes(a.recv().v(c)).len() as i64;
    let i2 = if i < 0 { i + n } else { i };
    if i2 < 0 || i2 >= n { return err(c, c.vm().c_index_error.get(), format!("index {} out of string", i)); }
    c.str_modify(a.recv().v(c))?.b[i2 as usize] = v as u8;
    Ok(a.arg(1).v(c))
});
cfa!(s_byteslice, |c, a, b_| {
    let n = c.str_bytes(a.recv().v(c)).len() as i64;
    a.check_argc(c, 1, 2)?;
    let single = a.len() == 1 && !is_range(a.arg(0).v(c));
    let (st, ln) = if a.len() == 2 { (num_to_long(c, a.arg(0).v(c))?, num_to_long(c, a.arg(1).v(c))?) } else if is_range(a.arg(0).v(c)) { match crate::range::range_beg_len(c, a.arg(0).v(c), n, 0)? { Some(x) => x, None => return Ok(NIL) } } else { (num_to_long(c, a.arg(0).v(c))?, 1) };
    let n = c.str_bytes(a.recv().v(c)).len() as i64;   // again: a conversion may have changed self
    let st = if st < 0 { st + n } else { st };
    if st < 0 || st > n || ln < 0 || (single && st == n) { return Ok(NIL); }
    let e = st.saturating_add(ln).min(n);
    Ok(c.str_sub(a.recv().v(c), st as usize..e as usize))
});
cfa!(s_unpack, |c, a, b_| crate::builtins::pack::unpack(c, a.recv().v(c), &a.vals(c), b_, false));
cfa!(s_unpack1, |c, a, b_| crate::builtins::pack::unpack(c, a.recv().v(c), &a.vals(c), Blk::NONE, true));
cfa!(s_crypt, |c, a, b_| {
    let salt = expect_str(c, a.arg(0).v(c))?;
    for v in [a.recv().v(c), salt] { if crate::builtins::encoding::min_len(c.str_enc(v)) > 1 { let n = crate::builtins::encoding::enc_name(c.str_enc(v)); return arg_err(c, format!("wide char encoding: {}", n)); } }
    if c.str_bytes(a.recv().v(c)).contains(&0) { return arg_err(c, "string contains null byte"); }
    let sb = c.str_bytes(salt);
    if sb.len() < 2 || sb[0] == 0 || sb[1] == 0 { return arg_err(c, "salt too short (need >=2 bytes)"); }
    match crate::builtins::crypt::crypt(c.str_bytes(a.recv().v(c)), sb) {
        Some(h) => Ok(c.str_from_vec_enc(h, ENC_BINARY)),
        None => err(c, c.vm().c_not_impl_error.get(), "crypt: only the traditional DES scheme (2-character salt) is supported"),
    }
});
/// Extended grapheme clusters (approximation of UAX #29: CRLF, combining marks, ZWJ
/// sequences, variation selectors, emoji modifiers, regional-indicator pairs, Hangul).
fn graphemes(c: &Ctx, v: Value) -> Vec<(usize, usize)> {
    let r = c.rstring(v);
    let off = char_offsets_of(&r.b, r.enc());
    let n = off.len() - 1;
    let uni = crate::builtins::encoding::is_unicode(r.enc());
    let cp = |k: usize| if uni && crate::builtins::encoding::precise_len(r.enc(), &r.b, off[k]) == Some(off[k + 1] - off[k]) { Some(crate::builtins::encoding::char_code(r.enc(), &r.b[off[k]..off[k + 1]])) } else { None };
    let extend = |u: u32| matches!(u, 0x300..=0x36f | 0x483..=0x489 | 0x591..=0x5bd | 0x610..=0x61a | 0x64b..=0x65f | 0x900..=0x903 | 0x93a..=0x94f
        | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200c | 0x20d0..=0x20ff | 0x302a..=0x302f | 0x3099 | 0x309a | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f
        | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f | 0xe0100..=0xe01ef);
    let hangul_l = |u: u32| (0x1100..=0x115f).contains(&u);
    let hangul_vt = |u: u32| (0x1160..=0x11ff).contains(&u);
    let mut out = vec![];
    let mut k = 0;
    while k < n {
        let st = k;
        let c0 = cp(k);
        k += 1;
        if c0 == Some(0x0d) && k < n && cp(k) == Some(0x0a) { k += 1; out.push((off[st], off[k])); continue; }
        if matches!(c0, Some(0x0a) | Some(0x0d)) || c0.map(|u| u < 0x20 || u == 0x7f).unwrap_or(true) { out.push((off[st], off[k])); continue; }
        if let Some(u) = c0 {
            if (0x1f1e6..=0x1f1ff).contains(&u) && k < n && cp(k).map(|w| (0x1f1e6..=0x1f1ff).contains(&w)).unwrap_or(false) { k += 1; }
            if hangul_l(u) { while k < n && cp(k).map(|w| hangul_l(w) || hangul_vt(w) || (0xac00..=0xd7a3).contains(&w)).unwrap_or(false) { k += 1; } }
        }
        loop {
            if k >= n { break; }
            match cp(k) {
                Some(w) if extend(w) => k += 1,
                Some(0x200d) => { k += 1; if k < n && cp(k).map(|w| w >= 0x2000).unwrap_or(false) { k += 1; } }
                Some(w) if hangul_vt(w) => k += 1,
                _ => break,
            }
        }
        out.push((off[st], off[k]));
    }
    out
}
/// Grapheme clusters of a UTF-8 string via the regex engine's \X.
fn graphemes_re(c: &mut Ctx, v: Value) -> Result<Vec<(usize, usize)>, Esc> {
    // the bytes first: the Regexp allocates
    let src = c.str_bytes(v).to_vec();
    let re = regexp::regexp_new(c, b"\\X", 0)?;
    let mut out = vec![];
    let mut i = 0;
    while i < src.len() {
        match regexp::search_raw(c, re, &src, i) {
            Some(g) => { let (s0, e0) = g[0].unwrap(); if e0 <= i { break; } out.push((s0, e0)); i = e0; }
            None => break,
        }
    }
    Ok(out)
}
cfa!(s_grapheme_clusters, |c, a, blk| {
    let gs = if c.str_enc(a.recv().v(c)) == ENC_UTF8 && crate::builtins::encoding::is_valid(ENC_UTF8, c.str_bytes(a.recv().v(c))) { graphemes_re(c, a.recv().v(c))? } else { graphemes(c, a.recv().v(c)) };
    // the result Array parked: it is read again after each yield
    c.park(1, |c, pk| {
        pk.set(0, c.ary_new());
        for (s0, e0) in gs { let p = c.str_sub(a.recv().v(c), s0..e0); c.ary_push(pk.get(0), p); }
        if !blk.is_null() { for i in 0..c.ary_len(pk.get(0)) { let e = c.ary_get(pk.get(0), i); yield1(c, blk, e)?; } return Ok(a.recv().v(c)); }
        Ok(pk.get(0))
    })
});
cfa!(s_each_grapheme, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_grapheme_cluster"), &[], NIL); }
    s_grapheme_clusters::call(c, a.recv().v(c), &a.vals(c), blk)
});
cfa!(s_each_codepoint, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_codepoint"), &[], NIL); }
    s_codepoints::call(c, a.recv().v(c), &a.vals(c), blk)
});
cfa!(s_codepoints, |c, a, blk| {
    check_valid(c, a.recv().v(c))?;
    if !blk.is_null() {
        let mut i = 0;
        loop {
            let r = c.rstring(a.recv().v(c));
            if i >= r.b.len() { break; }
            let l = enc_char_len(&r.b, i, r.enc()).min(r.b.len() - i);
            let cp = crate::builtins::encoding::char_code(r.enc(), &r.b[i..i + l]);
            yield1(c, blk, Value::fix(cp as i64))?;
            i += l;
        }
        return Ok(a.recv().v(c));
    }
    let out = c.ary_new();
    for (cp, _, _) in codes_of(c, a.recv().v(c)) { c.ary_push(out, Value::fix(cp as i64)); }
    Ok(out)
});
cfa!(s_squish, |c, a, b_| Ok(a.recv().v(c)));
// String#undump.
// str_undump, transcribed from string.c.
cfa!(s_undump, |c, a, b_| {
    need_ascii_compat(c, a.recv().v(c))?;
    let v = c.str_bytes(a.recv().v(c)).to_vec();
    let rt = |c: &mut Ctx, m: &str| -> RV { err(c, c.vm().c_runtime_error.get(), m.to_string()) };
    if !is_ascii(&v) { return rt(c, "non-ASCII character detected"); }
    if v.contains(&0) { return rt(c, "string contains null byte"); }
    const BAD: &str = "invalid dumped string; not wrapped with '\"' nor '\"...\".force_encoding(\"...\")' form";
    if v.len() < 2 || v[0] != b'"' { return rt(c, BAD); }
    // scan_hex: up to `max` hex digits at `p`
    let hex = |p: usize, max: usize| -> (u32, usize) {
        let mut n: u32 = 0; let mut k = 0;
        while k < max && p + k < v.len() && v[p + k].is_ascii_hexdigit() { n = n.wrapping_mul(16).wrapping_add((v[p + k] as char).to_digit(16).unwrap()); k += 1; }
        (n, k)
    };
    let (mut out, mut enc) = (vec![], c.str_enc(a.recv().v(c)));
    let (mut utf8, mut binary) = (false, false);
    let mut i = 1;
    loop {
        if i >= v.len() { return rt(c, "unterminated dumped string"); }
        let x = v[i];
        if x == b'"' {
            i += 1;
            if i == v.len() { break; }
            let mut t = &v[i..];
            if t.len() > 4 && t.starts_with(b".dup") { t = &t[4..]; }
            const FE: &[u8] = b".force_encoding(\"";
            if t.len() <= FE.len() || !t.starts_with(FE) { return rt(c, BAD); }
            t = &t[FE.len()..];
            if utf8 { return rt(c, "dumped string contained Unicode escape but used force_encoding"); }
            let Some(q) = t.iter().position(|&z| z == b'"') else { return rt(c, BAD) };
            if &t[q..] != b"\")" { return rt(c, BAD); }
            match crate::builtins::encoding::find_enc(&t[..q]) { Some(e) => enc = e, None => return rt(c, "dumped string has unknown encoding name") }
            break;
        }
        if x != b'\\' { out.push(x); i += 1; continue; }
        i += 1;
        if i >= v.len() { return rt(c, "invalid escape"); }
        match v[i] {
            b'\\' | b'"' | b'#' => { out.push(v[i]); i += 1; }
            b'n' => { out.push(b'\n'); i += 1; } b'r' => { out.push(b'\r'); i += 1; } b't' => { out.push(b'\t'); i += 1; }
            b'f' => { out.push(12); i += 1; } b'v' => { out.push(11); i += 1; } b'b' => { out.push(8); i += 1; }
            b'a' => { out.push(7); i += 1; } b'e' => { out.push(0x1b); i += 1; }
            b'u' => {
                if binary { return rt(c, "hex escape and Unicode escape are mixed"); }
                utf8 = true;
                i += 1;
                if i >= v.len() { return rt(c, "invalid Unicode escape"); }
                enc = ENC_UTF8;
                if v[i] == b'{' {
                    i += 1;
                    loop {
                        if i >= v.len() { return rt(c, "unterminated Unicode escape"); }
                        if v[i] == b'}' { i += 1; break; }
                        if v[i].is_ascii_whitespace() || v[i] == 0x0b { i += 1; continue; }
                        let (cp, n) = hex(i, usize::MAX);
                        if n == 0 || n > 6 { return rt(c, "invalid Unicode escape"); }
                        if cp > 0x10ffff { return rt(c, "invalid Unicode codepoint (too large)"); }
                        if (0xd800..=0xdfff).contains(&cp) { return rt(c, "invalid Unicode codepoint"); }
                        encode_utf8(cp, &mut out); i += n;
                    }
                } else {
                    let (cp, n) = hex(i, 4);
                    if n != 4 { return rt(c, "invalid Unicode escape"); }
                    if (0xd800..=0xdfff).contains(&cp) { return rt(c, "invalid Unicode codepoint"); }
                    encode_utf8(cp, &mut out); i += n;
                }
            }
            b'x' => {
                i += 1;
                if i >= v.len() { return rt(c, "invalid hex escape"); }
                let (b, n) = hex(i, 2);
                if n != 2 { return rt(c, "invalid hex escape"); }
                if b >= 0x80 { if utf8 { return rt(c, "hex escape and Unicode escape are mixed"); } binary = true; }
                out.push(b as u8); i += n;
            }
            y => { out.push(b'\\'); out.push(y); i += 1; }
        }
    }
    Ok(c.str_from_vec_enc(out, enc))
});
cfa!(s_append_as_bytes, |c, a, b_| {
    check_frozen(c, a.recv().v(c))?;
    let mut add = vec![];
    for i in 0..a.len() { let x = a.arg(i);
        if x.v(c).is_fixnum() { add.push(x.v(c).as_fix() as u8); }
        else if is_bignum(x.v(c)) { let bg = c.big(x.v(c)); let m = bg.mag.first().copied().unwrap_or(0) as u8; add.push(if bg.neg { m.wrapping_neg() } else { m }); }
        else if is_string(x.v(c)) { add.extend_from_slice(c.str_bytes(x.v(c))); }
        else { return type_err(c, format!("wrong argument type {} (expected String or Integer)", class_name_for_err(c, x.v(c)))); }
    }
    c.rstring_mut(a.recv().v(c)).b.extend_from_slice(&add);
    Ok(a.recv().v(c))
});
/// Byte offset argument check for byteindex/byterindex/bytesplice.
fn check_char_boundary(c: &mut Ctx, slf: Value, off: usize, what: &str) -> Result<(), Esc> {
    let r = c.rstring(slf);
    if off >= r.b.len() || enc_single(&r.b, r.enc()) { return Ok(()); }
    // CESU-8's left_adjust_char_head is the UTF-8 lead-byte rule: the middle of a surrogate pair is a head
    if crate::builtins::encoding::kind(r.enc()) == crate::builtins::encoding::EK::Cesu8 && (r.b[off] & 0xc0) != 0x80 { return Ok(()); }
    if char_offsets_of(&r.b, r.enc()).binary_search(&off).is_err() { return err(c, c.vm().c_index_error.get(), format!("{} {} does not land on character boundary", what, off)); }
    Ok(())
}
cfa!(s_byteindex, |c, a, b_| {
    a.check_argc(c, 1, 2)?;
    let n = c.str_bytes(a.recv().v(c)).len() as i64;
    let mut st = if a.len() > 1 { num_to_long(c, a.arg(1).v(c))? } else { 0 };
    if st < 0 { st += n; if st < 0 { if regexp::is_regexp(c, a.arg(0).v(c)) { crate::builtins::svar::set_last_match(c, NIL); } return Ok(NIL); } }
    if st > n { if regexp::is_regexp(c, a.arg(0).v(c)) { crate::builtins::svar::set_last_match(c, NIL); } return Ok(NIL); }
    check_char_boundary(c, a.recv().v(c), st as usize, "offset")?;
    if regexp::is_regexp(c, a.arg(0).v(c)) {
        let m = regexp::search(c, a.arg(0).v(c), a.recv().v(c), st as usize, true)?;
        if m == NIL { return Ok(NIL); }
        return Ok(Value::fix(regexp::rmatch(c, m).unwrap().groups[0].unwrap().0 as i64));
    }
    let o = expect_str(c, a.arg(0).v(c))?;
    compat(c, a.recv().v(c), o)?;
    Ok(match find_on_boundary(c, a.recv().v(c), o, st as usize) { Some(p) => Value::fix(p as i64), None => NIL })
});
cfa!(s_byterindex, |c, a, b_| {
    a.check_argc(c, 1, 2)?;
    let n = c.str_bytes(a.recv().v(c)).len() as i64;
    let mut st = if a.len() > 1 { num_to_long(c, a.arg(1).v(c))? } else { n };
    if st < 0 { st += n; if st < 0 { if regexp::is_regexp(c, a.arg(0).v(c)) { crate::builtins::svar::set_last_match(c, NIL); } return Ok(NIL); } }
    if st > n { st = n; }
    check_char_boundary(c, a.recv().v(c), st as usize, "offset")?;
    if regexp::is_regexp(c, a.arg(0).v(c)) { return Ok(match reg_rsearch(c, a.arg(0), a.recv(), st as usize)? { Some((p, _)) => Value::fix(p as i64), None => NIL }); }
    let o = expect_str(c, a.arg(0).v(c))?;
    compat(c, a.recv().v(c), o)?;
    Ok(match rfind_bytes(c.str_bytes(a.recv().v(c)), c.str_bytes(o), st as usize) { Some(p) => Value::fix(p as i64), None => NIL })
});
/// (start, len) in bytes from either a Range or an (index, length) pair.
/// `get(c, i)` re-reads the i-th of `cnt` arguments, `slf` the String: a to_int may run code that moves them.
fn byte_range(c: &mut Ctx, slf: &dyn Fn(&Ctx) -> Value, get: &dyn Fn(&Ctx, usize) -> Value, cnt: usize, n: i64) -> Result<(usize, usize), Esc> {
    let (st, ln) = if cnt == 1 {
        let r = get(c, 0);
        if !is_range(r) { let k = class_name_for_err(c, r); return type_err(c, format!("wrong argument type {} (expected Range)", k)); }
        crate::range::range_beg_len(c, r, n, 2)?.unwrap()
    } else {
        let a0 = get(c, 0);
        let mut st = num_to_long(c, a0)?;
        let a1 = get(c, 1);
        let ln = num_to_long(c, a1)?;
        if ln < 0 { return err(c, c.vm().c_index_error.get(), format!("negative length {}", ln)); }
        if st < 0 { st += n; }
        if st < 0 || st > n { let a0 = get(c, 0); let o = num_to_long(c, a0)?; return err(c, c.vm().c_index_error.get(), format!("index {} out of string", o)); }
        (st, ln)
    };
    let e = st.saturating_add(ln).min(n);
    let s = slf(c);
    check_char_boundary(c, s, st as usize, "offset")?;
    let s = slf(c);
    check_char_boundary(c, s, e as usize, "offset")?;
    Ok((st as usize, e as usize - st as usize))
}
cfa!(s_bytesplice, |c, a, b_| {
    let n = c.str_bytes(a.recv().v(c)).len() as i64;
    // (destination count, source index, first source-range argument, its count); the destination starts at argument 0
    let (dn, si, r0, rn) = match a.len() {
        2 => (1, 1, 0, 0),
        3 if is_range(a.arg(0).v(c)) => (1, 1, 2, 1),
        3 => (2, 2, 0, 0),
        5 => (2, 2, 3, 2),
        4 => return arg_err(c, "wrong number of arguments (given 4, expected 2, 3, or 5)"),
        _ => return argc_err(c, a.len(), 2, 5),
    };
    if rn != 0 && (rn == 1) != (dn == 1) {
        let k = class_name_for_err(c, a.arg(if dn == 1 { r0 } else { 0 }).v(c));
        return type_err(c, format!("wrong argument type {} (expected Range)", k));
    }
    let s2 = expect_str(c, a.arg(si).v(c))?;
    // s2 may be a fresh to_str result: parked while the conversions below run code
    c.park(1, |c, p| {
        p.set(0, s2);
        let (ds, dl) = byte_range(c, &|c| a.recv().v(c), &|c, i| a.arg(i).v(c), dn, n)?;
        let (ss, sl) = if rn == 0 { (0, c.str_bytes(p.get(0)).len()) } else { let m = c.str_bytes(p.get(0)).len() as i64; byte_range(c, &|_| p.get(0), &|c, i| a.arg(r0 + i).v(c), rn, m)? };
        let enc = compat(c, a.recv().v(c), p.get(0))?;
        check_frozen(c, a.recv().v(c))?;
        // the index conversions above may have shrunk either string
        let Some(piece) = c.str_bytes(p.get(0)).get(ss..ss + sl).map(|x| x.to_vec()) else { return err(c, c.vm().c_index_error.get(), format!("index {} out of string", ss)) };
        if ds + dl > c.str_len(a.recv().v(c)) { return err(c, c.vm().c_index_error.get(), format!("index {} out of string", ds)); }
        let r = c.rstring_mut(a.recv().v(c));
        r.b.splice(ds..ds + dl, piece);
        r.set_enc(enc);
        Ok(a.recv().v(c))
    })
});
cfa!(s_between, |c, a, b_| Ok(Value::bool(c.str_bytes(a.recv().v(c)) >= c.str_bytes(a.arg(0).v(c)) && c.str_bytes(a.recv().v(c)) <= c.str_bytes(a.arg(1).v(c)))));
cfa!(s_intern_frozen_p, |c, a, b_| Ok(Value::bool(is_frozen(a.recv().v(c)))));
cfa!(s_dup, |c, a, b_| crate::builtins::object::obj_dup(c, a.recv().v(c), false, None));
cfa!(s_s_try_convert, |c, a, b_| {
    // rb_check_string_type: nil from to_str is no conversion; another non-String raises
    if is_string(a.arg(0).v(c)) || !a.arg(0).v(c).is_heap() { return Ok(if is_string(a.arg(0).v(c)) { a.arg(0).v(c) } else { NIL }); }
    match check_funcall(c, a.arg(0).v(c), s::to_str)? {
        None => Ok(NIL),
        Some(r) if r == NIL || is_string(r) => Ok(r),
        Some(r) => { let cls = class_name_for_err(c, a.arg(0).v(c)); let rc = class_name_for_err(c, r); type_err(c, format!("can't convert {} into String ({}#to_str gives {})", cls, cls, rc)) }
    }
});

// ---- UTF-16 / UTF-32 -----------------------------------------------------------------------
// The byte-oriented methods below run on the UTF-8 form of a valid wide string (the same characters)
// and convert the Strings they return back.  String arguments must be in the receiver's encoding
// (or empty), as rb_enc_check; chomp also takes "\n" / "" in any encoding.
fn wide(c: &Ctx, v: Value) -> bool {
    use crate::builtins::encoding as en;
    let r = c.rstring(v);
    (en::min_len(r.enc()) > 1 || en::kind(r.enc()) == en::EK::Cesu8 && !r.b.is_ascii()) && en::is_valid(r.enc(), &r.b)
}
fn to_u8(c: &mut Ctx, v: Value) -> Value { let r = c.rstring(v); let u = regexp::to_utf8_form(&r.b, r.enc()); c.str_new_enc(&u, ENC_UTF8) }
// New Strings go into parked Arrays, never only into a Vec (docs/gc_moving.md 2.4).
fn from_u8(c: &mut Ctx, v: Value, enc: u8) -> RV {
    if is_string(v) { let w = regexp::utf8_to_wide(c.str_bytes(v), enc); return Ok(c.str_new_enc(&w, enc)); }
    if !is_array(v) { return Ok(v); }
    c.park(2, |c, p| {
        p.set(0, v);
        let out = c.ary_new();
        p.set(1, out);
        let mut i = 0;
        while i < c.ary_len(p.get(0)) { let x = c.ary_get(p.get(0), i); let y = from_u8(c, x, enc)?; c.ary_push(p.get(1), y); i += 1; }
        Ok(p.get(1))
    })
}
/// The arguments (the Array in `src`) in UTF-8 form, as a new Array; each read by index after the allocations.
fn wide_args(c: &mut Ctx, enc: u8, src: &crate::slots::Slot, chomp: bool) -> RV {
    c.park(1, |c, p| {
        let n = c.ary_len(src.get());
        p.set(0, c.ary_new_capa(n));
        for i in 0..n {
            let x = c.ary_get(src.get(), i);
            let y = if !is_string(x) { x } else {
                let (xe, xb) = { let r = c.rstring(x); (r.enc(), r.b.to_vec()) };
                if xe == enc { to_u8(c, x) }
                else if xb.is_empty() { c.str_new(b"") }
                else if crate::builtins::encoding::ascii_compat(enc) && crate::builtins::encoding::ascii_compat(xe) && xb.is_ascii() { c.str_new(&xb) }
                else if chomp && is_newline(c, x) { c.str_new(b"\n") }
                else { return err(c, c.vm().c_compat_error.get(), format!("incompatible character encodings: {} and {}", crate::builtins::encoding::enc_name_msg(enc), crate::builtins::encoding::enc_name_msg(xe))); }
            };
            c.ary_push(p.get(0), y);
        }
        Ok(p.get(0))
    })
}
/// `f` on the UTF-8 form; `bang`: `f` changes it in place and self takes the result.
/// Parked: q0 self, q1 the arguments (then their UTF-8 forms), q2 self's UTF-8 form, q3 f's result.
fn via_u8(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk, f: CFunc, bang: bool, chomp: bool) -> RV {
    let enc = c.str_enc(slf);
    c.park(4, |c, q| {
        q.set(0, slf);
        q.set(1, c.ary_new_from(a));
        let a8 = wide_args(c, enc, q.slot(1), chomp)?;
        q.set(1, a8);
        if bang { check_frozen(c, q.get(0))?; }
        q.set(2, to_u8(c, q.get(0)));
        let args = c.ary(q.get(1)).to_vec();   // the Strings stay in q1
        q.set(3, crate::args::call_cfunc(c, f, q.get(2), &args, Blk::NONE)?);
        if bang {
            if q.get(3) == NIL { return Ok(NIL); }
            let w = regexp::utf8_to_wide(c.str_bytes(q.get(2)), enc);
            c.str_modify(q.get(0))?.set_bytes(w.into());
            return Ok(q.get(0));
        }
        if q.get(3) == q.get(2) { q.set(3, q.get(0)); } else { q.set(3, from_u8(c, q.get(3), enc)?); }
        if !blk.is_null() && is_array(q.get(3)) {
            let n = c.ary_len(q.get(3));
            for i in 0..n { let x = c.ary_get(q.get(3), i); yield1(c, blk, x)?; }
            return Ok(q.get(0));
        }
        Ok(q.get(3))
    })
}
macro_rules! wide_m { ($w:ident, $f:ident, $bang:expr, $chomp:expr) => {
    cfa!($w, |c, a, b| { if wide(c, a.recv().v(c)) { via_u8(c, a.recv().v(c), &a.vals(c), b, $f, $bang, $chomp) } else { $f::slots(c, a.recv_slot(), a.slots(), b) } });
}; }
wide_m!(w_chomp, s_chomp, false, true); wide_m!(w_chomp_b, s_chomp_b, true, true);
wide_m!(w_chop, s_chop, false, false); wide_m!(w_chop_b, s_chop_b, true, false);
/// A broken String: lstrip_offset raises at an invalid character it reaches (not in a single-byte
/// encoding), rstrip_offset always (rb_enc_str_coderange).
/// Some(offset): lstrip of a broken wide String, by characters (the byte loop of strip_range does not apply).
#[inline]
fn broken_strip(c: &mut Ctx, slf: Value, l: bool, r: bool) -> Result<Option<usize>, Esc> {
    use crate::builtins::encoding as en;
    let x = c.rstring(slf);
    if !r && en::min_len(x.enc()) == 1 {
        // lstrip alone looks at its first non-space character only
        let i = x.b.iter().position(|&b| !is_ws(b)).unwrap_or(x.b.len());
        if i == x.b.len() || x.b[i] < 0x80 || en::is_single_byte(x.enc()) || en::precise_len(x.enc(), &x.b, i).is_some() { return Ok(None); }
    } else if en::min_len(x.enc()) == 1 && x.b.is_ascii() || en::is_valid(x.enc(), &x.b) { return Ok(None); }
    broken_strip_err(c, slf, l && !en::is_single_byte(x.enc()), r)
}
#[cold]
#[inline(never)]
fn broken_strip_err(c: &mut Ctx, slf: Value, l: bool, r: bool) -> Result<Option<usize>, Esc> {
    use crate::builtins::encoding as en;
    let (enc, b) = { let x = c.rstring(slf); (x.enc(), x.b.to_vec()) };
    let msg = format!("invalid byte sequence in {}", en::enc_name(enc));
    let mut i = 0;
    if l {
        while i < b.len() {
            let (n, code) = if en::min_len(enc) == 4 {
                // 4.0.10's utf32 mbc_to_code is unsigned: 0x80000000.. are invalid too
                if b.len() - i < 4 { return arg_err(c, msg); }
                let w = [b[i], b[i + 1], b[i + 2], b[i + 3]];
                let k = if enc == en::ENC_UTF32LE { u32::from_le_bytes(w) } else { u32::from_be_bytes(w) };
                if k > 0x10ffff || (0xd800..=0xdfff).contains(&k) { return arg_err(c, msg); }
                (4, k)
            } else {
                let Some(n) = en::precise_len(enc, &b, i) else { return arg_err(c, msg) };
                (n, en::char_code(enc, &b[i..i + n]))
            };
            if !matches!(code, 0 | 9..=13 | 32) { break; }
            i += n;
        }
    }
    if r { return err(c, c.vm().c_compat_error.get(), msg); }
    Ok(if l && en::min_len(enc) > 1 { Some(i) } else { None })
}
macro_rules! wide_strip { ($w:ident, $f:ident, $bang:expr, $l:expr, $r:expr) => {
    cfa!($w, |c, a, b| {
        if wide(c, a.recv().v(c)) { return via_u8(c, a.recv().v(c), &a.vals(c), b, $f, $bang, false); }
        if let (Some(i), true) = (broken_strip(c, a.recv().v(c), $l, $r)?, a.is_empty()) {
            if !$bang { let n = c.str_len(a.recv().v(c)); return Ok(c.str_sub(a.recv().v(c), i..n)); }
            if i == 0 { return Ok(NIL); }
            c.str_modify(a.recv().v(c))?.b.remove_front(i); return Ok(a.recv().v(c));
        }
        $f::slots(c, a.recv_slot(), a.slots(), b)
    });
}; }
wide_strip!(w_strip, s_strip, false, true, true); wide_strip!(w_strip_b, s_strip_b, true, true, true);
wide_strip!(w_lstrip, s_lstrip, false, true, false); wide_strip!(w_lstrip_b, s_lstrip_b, true, true, false);
wide_strip!(w_rstrip, s_rstrip, false, false, true); wide_strip!(w_rstrip_b, s_rstrip_b, true, false, true);
// as rb_str_justify: the default pad is one byte " " even in a wide string
fn w_justify(c: &mut Ctx, a: Args<'_>, b: Blk, f: CFunc, fs: crate::args::CFuncS, mode: u8) -> RV {
    if !wide(c, a.recv().v(c)) { return fs(c, a.recv_slot(), a.slots(), b); }
    if a.len() != 1 { return via_u8(c, a.recv().v(c), &a.vals(c), b, f, false, false); }
    let w = num_to_long(c, a.arg(0).v(c))?;
    let n = c.str_char_len(a.recv().v(c)) as i64;
    let total = if w > n { (w - n) as usize } else { 0 };
    let (l, r) = match mode { b'l' => (0, total), b'r' => (total, 0), _ => (total / 2, total - total / 2) };
    let Some(bytes) = total.checked_add(c.str_bytes(a.recv().v(c)).len()).filter(|&t| t < isize::MAX as usize) else { return arg_err(c, "argument too big") };
    let mut out = reserve_bytes(c, bytes)?;
    out.resize(l, b' '); out.extend_from_slice(c.str_bytes(a.recv().v(c))); out.resize(out.len() + r, b' ');
    Ok(c.str_new_like(a.recv().v(c), out))
}
cfa!(w_ljust, |c, a, b| w_justify(c, a, b, s_ljust, s_ljust::slots, b'l'));
cfa!(w_rjust, |c, a, b| w_justify(c, a, b, s_rjust, s_rjust::slots, b'r'));
cfa!(w_center, |c, a, b| w_justify(c, a, b, s_center, s_center::slots, b'c'));
// lines(chomp: true) of a wide string drops the separator only (not a "\r" before "\n"), as CRuby
// slots entry: `slf` and the Strings of `r` are read from roots after each GC point (stale-Value writer: the old by-value `slf` / `r` locals)
cfa!(w_lines, |c, a, blk| {
    if !wide(c, a.recv().v(c)) { return s_lines::slots(c, a.recv_slot(), a.slots(), blk); }
    let (pos, kw) = a.kw_split(c);
    if let Some(h) = kw { only_chomp_kw(c, h.v(c))?; }
    let chomp = match kw { Some(h) => crate::hash::hash_get_opt(c, h.v(c), sym_value("chomp"))?.is_some_and(|v| v.truthy()), None => false };
    let sep = match pos.get(0) { Some(x) if is_string(x.v(c)) => Some(c.str_bytes(x.v(c)).to_vec()), Some(_) => None, None => crate::builtins::encoding::code_to_bytes(c.str_enc(a.recv().v(c)), 10) };
    c.park(1, |c, p| {
        let r = match sep { Some(sb) if chomp && !sb.is_empty() => {
            let r = via_u8(c, a.recv().v(c), &pos.vals(c), Blk::NONE, s_lines, false, false)?;
            p.set(0, r);
            let n = c.ary_len(p.get(0));
            for i in 0..n { let x = c.ary_get(p.get(0), i); if c.str_bytes(x).ends_with(&sb) { let l = c.str_bytes(x).len() - sb.len(); c.str_modify(x)?.b.truncate(l); } }
            p.get(0)
        } _ => via_u8(c, a.recv().v(c), &a.vals(c), Blk::NONE, s_lines, false, false)? };
        if blk.is_null() { return Ok(r); }
        p.set(0, r);
        let n = c.ary_len(p.get(0));
        for i in 0..n { let x = c.ary_get(p.get(0), i); yield1(c, blk, x)?; }
        Ok(a.recv().v(c))
    })
});
wide_m!(w_upcase, s_upcase, false, false); wide_m!(w_upcase_b, s_upcase_b, true, false);
wide_m!(w_downcase, s_downcase, false, false); wide_m!(w_downcase_b, s_downcase_b, true, false);
wide_m!(w_swapcase, s_swapcase, false, false); wide_m!(w_swapcase_b, s_swapcase_b, true, false);
wide_m!(w_capitalize, s_capitalize, false, false); wide_m!(w_capitalize_b, s_capitalize_b, true, false);
cfa!(w_each_line, |c, a, b| {
    if b.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_line"), &a.vals(c), NIL); }
    w_lines::slots(c, a.recv_slot(), a.slots(), b)
});
// a String separator only (a Regexp already matches the UTF-8 form)
cfa!(w_partition, |c, a, b| { if is_string(a.arg(0).v(c)) && wide(c, a.recv().v(c)) { via_u8(c, a.recv().v(c), &a.vals(c), b, s_partition, false, false) } else { s_partition::slots(c, a.recv_slot(), a.slots(), b) } });
cfa!(w_rpartition, |c, a, b| { if is_string(a.arg(0).v(c)) && wide(c, a.recv().v(c)) { via_u8(c, a.recv().v(c), &a.vals(c), b, s_rpartition, false, false) } else { s_rpartition::slots(c, a.recv_slot(), a.slots(), b) } });

pub fn init(c: &mut Ctx, k: Value) {
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, k, n, f, a);
    define_private_cfunc(c, k, "initialize", s_initialize, -1);
    define_module(c, "UnicodeNormalize");
    d(c, "length", s_length, 0); d(c, "size", s_length, 0); d(c, "bytesize", s_bytesize, 0); d(c, "+", s_plus, 1); d(c, "*", s_mul, 1); d(c, "%", s_mod, 1);
    d(c, "==", s_eq, 1); d(c, "===", s_eq, 1); d(c, "eql?", s_eql, 1); d(c, "hash", s_hash, 0); d(c, "<=>", s_cmp, 1); d(c, "=~", s_match_op, 1);
    d(c, "match", s_match, -1); d(c, "match?", s_match_p, -1); d(c, "[]", s_aref, -1); d(c, "slice", s_aref, -1); d(c, "[]=", s_aset, -1);
    d(c, "concat", s_concat, -1); d(c, "<<", s_ltlt, 1); d(c, "to_s", s_to_s, 0); d(c, "to_str", s_to_s, 0); d(c, "to_sym", s_to_sym, 0); d(c, "intern", s_to_sym, 0);
    d(c, "to_i", s_to_i, -1); d(c, "to_f", s_to_f, 0); d(c, "inspect", s_inspect, 0); d(c, "dump", s_dump, 0);
    d(c, "upcase", w_upcase, -1); d(c, "upcase!", w_upcase_b, -1); d(c, "downcase", w_downcase, -1); d(c, "downcase!", w_downcase_b, -1);
    d(c, "swapcase", w_swapcase, -1); d(c, "swapcase!", w_swapcase_b, -1); d(c, "capitalize", w_capitalize, -1); d(c, "capitalize!", w_capitalize_b, -1);
    d(c, "reverse", s_reverse, 0); d(c, "reverse!", s_reverse_b, 0); d(c, "include?", s_include, 1); d(c, "start_with?", s_start_with, -1);
    d(c, "end_with?", s_end_with, -1); d(c, "index", s_index, -1); d(c, "rindex", s_rindex, -1); d(c, "byteindex", s_byteindex, -1); d(c, "byterindex", s_byterindex, -1); d(c, "bytesplice", s_bytesplice, -1); d(c, "append_as_bytes", s_append_as_bytes, -1); d(c, "tr_s!", s_tr_s_b, 2); d(c, "encode!", crate::builtins::transcode::s_encode_bang, -1); d(c, "scrub!", s_scrub_b, -1); d(c, "unicode_normalize!", s_unicode_normalize_b, -1); d(c, "unicode_normalized?", s_unicode_normalized_p, -1);
    d(c, "strip", w_strip, -1); d(c, "strip!", w_strip_b, -1); d(c, "lstrip", w_lstrip, -1); d(c, "lstrip!", w_lstrip_b, -1); d(c, "rstrip", w_rstrip, -1); d(c, "rstrip!", w_rstrip_b, -1);
    d(c, "chomp", w_chomp, -1); d(c, "chomp!", w_chomp_b, -1); d(c, "chop", w_chop, 0); d(c, "chop!", w_chop_b, 0); d(c, "chr", s_chr, 0);
    d(c, "chars", s_chars, 0); d(c, "each_char", s_each_char, 0); d(c, "bytes", s_bytes, 0); d(c, "each_byte", s_each_byte, 0);
    d(c, "lines", w_lines, -1); d(c, "each_line", w_each_line, -1); d(c, "split", s_split, -1); d(c, "sub", s_sub, -1); d(c, "gsub", s_gsub, -1);
    d(c, "sub!", s_sub_b, -1); d(c, "gsub!", s_gsub_b, -1); d(c, "scan", s_scan, 1); d(c, "tr", s_tr, -1); d(c, "tr!", s_tr_b, -1); d(c, "tr_s", s_tr_s, 2);
    d(c, "delete", s_delete, -1); d(c, "delete!", s_delete_b, -1); d(c, "count", s_count, -1); d(c, "squeeze", s_squeeze, -1); d(c, "squeeze!", s_squeeze_b, -1);
    d(c, "ljust", w_ljust, -1); d(c, "rjust", w_rjust, -1); d(c, "center", w_center, -1); d(c, "empty?", s_empty, 0); d(c, "replace", s_replace, 1);
    define_private_cfunc(c, k, "initialize_copy", s_replace, 1); d(c, "clear", s_clear, 0); d(c, "insert", s_insert, 2); d(c, "prepend", s_prepend, -1); d(c, "ord", s_ord, 0); d(c, "sum", s_sum, -1);
    d(c, "succ", s_succ, 0); d(c, "next", s_succ, 0); d(c, "succ!", s_succ_b, 0); d(c, "next!", s_succ_b, 0); d(c, "upto", s_upto, -1); d(c, "hex", s_hex, 0); d(c, "oct", s_oct, 0);
    d(c, "freeze", s_freeze, 0); d(c, "+@", s_uplus, 0); d(c, "-@", s_uminus, 0); crate::builtins::object::alias_builtin(c, k, "dedup", "-@"); d(c, "encoding", s_encoding, 0);
    d(c, "force_encoding", s_force_encoding, 1); d(c, "b", s_b, 0); d(c, "valid_encoding?", s_valid_encoding, 0); d(c, "ascii_only?", s_ascii_only, 0);
    d(c, "unicode_normalize", s_unicode_normalize, -1); d(c, "encode", crate::builtins::transcode::s_encode, -1); d(c, "scrub", s_scrub, -1); d(c, "casecmp", s_casecmp, 1); d(c, "casecmp?", s_casecmp_p, 1);
    d(c, "partition", w_partition, 1); d(c, "rpartition", w_rpartition, 1); d(c, "delete_prefix", s_delete_prefix, 1); d(c, "delete_suffix", s_delete_suffix, 1);
    d(c, "delete_prefix!", s_delete_prefix_b, 1); d(c, "delete_suffix!", s_delete_suffix_b, 1); d(c, "slice!", s_slice_b, -1); d(c, "getbyte", s_getbyte, 1); d(c, "setbyte", s_setbyte, 2);
    d(c, "byteslice", s_byteslice, -1); d(c, "unpack", s_unpack, -1); d(c, "unpack1", s_unpack1, -1); d(c, "crypt", s_crypt, 1); d(c, "each_grapheme_cluster", s_each_grapheme, 0);
    d(c, "grapheme_clusters", s_grapheme_clusters, 0); d(c, "codepoints", s_codepoints, 0); d(c, "each_codepoint", s_each_codepoint, 0); d(c, "dup", s_dup, 0); d(c, "undump", s_undump, 0);
    define_singleton_cfunc(c, k, "try_convert", s_s_try_convert, 1);
    let _ = (s_squish, s_intern_frozen_p, s_between, s_each_line);
    define_singleton_cfunc(c, k, "new", s_s_new, -1);
}
