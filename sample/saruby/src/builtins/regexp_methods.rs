// Regexp / MatchData methods.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::{obj_klass, obj_set_flags};
use crate::object::*;
use crate::builtins::kernel::*;
use crate::regexp::*;
use crate::string::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;
use crate::gc::result_slot;
use crate::args::{Args, Rooted};
use crate::cfa;

fn byte_to_char(c: &Ctx, sv: Value, off: usize) -> i64 {
    use crate::builtins::encoding as en;
    let (b, enc) = (c.str_bytes(sv), c.str_enc(sv));
    if enc == ENC_UTF8 { return if is_ascii(b) { off as i64 } else { utf8_len(&b[..off]) as i64 }; }
    if en::is_single_byte(enc) { return off as i64; }
    let (mut i, mut n) = (0, 0);
    while i < off { i += en::mbclen(enc, b, i); n += 1; }
    n
}
fn rx(c: &Ctx, v: Value) -> &RRegexp { rregexp(c, v).expect("a Regexp") }
fn md(c: &Ctx, v: Value) -> &RMatch { rmatch(c, v).expect("a MatchData") }
/// rb_reg_check: TypeError for Regexp.allocate's uninitialized object.
fn rxc(c: &mut Ctx, v: Value) -> Result<&RRegexp, Esc> {
    if rx(c, v).re.is_none() { return type_err(c, "uninitialized Regexp"); }
    Ok(rx(c, v))
}


/// The pattern argument of Regexp.new / #initialize: (src, encoding, options, timeout).
fn reg_init_args(c: &mut Ctx, a: Args) -> Result<(Vec<u8>, u8, u32, Option<f64>), Esc> {
    let kw = kw_arg(c, &a.vals(c)).is_some();
    let n = if kw { a.len() - 1 } else { a.len() };
    if n == 0 || n > 2 { return argc_err(c, n, 1, 2); }
    let mut timeout = None;
    if kw {
        crate::hash::hash_each(c, a.arg(n).v(c), |c, k, _| { if k != sym_value("timeout") { let ks = inspect_str(c, k)?; return arg_err(c, format!("unknown keyword: {}", ks)); } Ok(()) })?;
        if let Some(t) = crate::hash::hash_get_opt(c, a.arg(n).v(c), sym_value("timeout"))? {
            if t != NIL {
                if !is_kind_of(c, t, c.vm().c_numeric.get()) { let k = class_path(c, real_class_of(c, t)); return type_err(c, format!("no implicit conversion of {} into Float", k)); }
                let f = crate::builtins::numeric_methods::to_f(c, t)?;
                // the Float conversion may allocate: the keyword value is read again from the (rooted) hash
                if !(f > 0.0) { let t = crate::hash::hash_get_opt(c, a.arg(n).v(c), sym_value("timeout"))?.unwrap_or(NIL); let s = inspect_str(c, t)?; return arg_err(c, format!("invalid timeout: {}", s)); }
                timeout = Some(f);
            }
        }
    }
    let opt = |c: &Ctx| if n > 1 { a.arg(1).v(c) } else { NIL };
    if is_regexp(c, a.arg(0).v(c)) {
        if opt(c) != NIL { reg_warn(c, "flags ignored")?; }
        let r = rxc(c, a.arg(0).v(c))?;
        return Ok((r.src.clone(), r.enc, r.opts & RE_OPT_MASK, timeout.or(r.timeout)));
    }
    let mut opts = 0;
    if opt(c).is_fixnum() { opts = opt(c).as_fix() as u32 & RE_OPT_MASK; }
    else if is_string(opt(c)) {
        for &ch in c.str_bytes(opt(c)) { match ch { b'i' => opts |= 1, b'x' => opts |= 2, b'm' => opts |= 4, _ => { opts = u32::MAX; break; } } }
        if opts == u32::MAX { let t = String::from_utf8_lossy(c.str_bytes(opt(c))).into_owned(); return arg_err(c, format!("unknown regexp option: {}", t)); }
    } else if opt(c) != NIL && opt(c) != FALSE {
        if opt(c) != TRUE && c.vm().verbose.get().truthy() {
            let t = inspect_str(c, opt(c))?;
            reg_warn(c, &format!("expected true or false as ignorecase: {}", t))?;
        }
        opts = 1;
    }
    let src = expect_str(c, a.arg(0).v(c))?;
    Ok((c.str_bytes(src).to_vec(), c.str_enc(src), opts, timeout))
}

cfa!(re_s_compile, |c, a, b| crate::builtins::object::c_new::call(c, a.recv().v(c), &a.vals(c), b));
cfa!(re_initialize, |c, a, _b| {
    let slf = a.recv();
    check_frozen(c, slf.v(c))?;
    if rregexp(c, slf.v(c)).map_or(false, |r| r.re.is_some()) { return type_err(c, "already initialized regexp"); }
    let (src, enc, opts, timeout) = reg_init_args(c, a)?;
    let (src, opts, enc, re) = match regexp_build(&src, enc, opts) { Ok(x) => x, Err(e) => return Err(crate::regexp::regexp_error(c, &e, enc)) };
    crate::regexp::emit_parse_warnings(c)?;
    let Some(me) = rregexp_mut(c, slf.v(c)) else { return type_err(c, "wrong argument type (expected Regexp)") };
    me.src = src; me.opts = opts; me.re = Some(re); me.enc = enc; me.timeout = timeout;
    Ok(slf.v(c))
});
cfa!(re_s_escape, |c, a, _b| {
    use crate::builtins::encoding as en;
    let v = if a.arg(0).v(c).is_sym() { let b = crate::symbol::sym_bytes(a.arg(0).v(c).as_sym()); c.str_new_enc(b, if crate::string::is_ascii(b) { ENC_ASCII } else { ENC_UTF8 }) } else { expect_str(c, a.arg(0).v(c))? };
    let enc = c.str_enc(v);
    if !en::ascii_compat(enc) {
        // escape the UTF-8 form, then convert back to the wide encoding
        let src = c.str_bytes(v).to_vec();
        let u = en::transcode(c, &src, enc, ENC_UTF8, &en::TcOpts::default())?;
        let back = en::transcode(c, &escape(&u), ENC_UTF8, enc, &en::TcOpts::default())?;
        return Ok(c.str_from_vec_enc(back, enc));
    }
    let out = escape(c.str_bytes(v));
    let e = if is_ascii(&out) { ENC_ASCII } else { enc };
    Ok(c.str_from_vec_enc(out, e))
});
/// rb_check_regexp_type: a Regexp, the result of #to_regexp, or nil.
fn check_regexp_type(c: &mut Ctx, v: impl Rooted) -> RV {
    if is_regexp(c, v.v(c)) { return Ok(v.v(c)); }
    let m = intern(b"to_regexp");
    if !respond_to(c, v.v(c), m, true) { return Ok(NIL); }
    let r = funcall(c, v.v(c), m, &[], std::ptr::null())?;
    if r != NIL && !is_regexp(c, r) {
        let cls = class_path(c, real_class_of(c, v.v(c)));
        return type_err(c, format!("can't convert {} into Regexp ({}#to_regexp gives {})", cls, cls, class_path(c, real_class_of(c, r))));
    }
    Ok(r)
}
cfa!(re_s_try_convert, |c, a, _b| check_regexp_type(c, a.arg(0)));
/// k.new(s): the source s (new) parked while the Regexp is allocated and initialized
fn new_regexp(c: &mut Ctx, k: Value, s: Value) -> RV {
    c.park(1, |c, p| { p.set(0, s); crate::builtins::object::c_new::call(c, k, &[p.get(0)], Blk::NONE) })
}
cfa!(re_s_union, |c, a, _b| {
    use crate::builtins::encoding as en;
    let one = a.len() == 1 && is_array(a.arg(0).v(c));
    let n = if one { c.ary_len(a.arg(0).v(c)) } else { a.len() };
    let k = c.vm().c_regexp.get();
    if n == 0 { let s = c.str_new(b"(?!)"); return new_regexp(c, k, s); }
    // the patterns, copied into an Array and re-read by index from its park (to_str / to_regexp may run Ruby code)
    let keep = if one { let v = c.ary(a.arg(0).v(c)).to_vec(); c.ary_from_vec(v) } else { c.ary_from_vec(a.vals(c).to_vec()) };
    if n == 1 {
        return c.park(1, |c, q| {
            q.set(0, keep);
            let x = c.ary_get(q.get(0), 0);
            let r = crate::args::rooted(c, x, |c, xr| check_regexp_type(c, xr))?;
            if r != NIL { return Ok(r); }
            let x = c.ary_get(q.get(0), 0);
            let e = re_s_escape::call(c, NIL, &[x], Blk::NONE)?;
            new_regexp(c, k, e)
        });
    }
    let (mut asciionly, mut fixed, mut incompat): (bool, Option<u8>, Option<u8>) = (false, None, None);
    let mut src: Vec<u8> = vec![];
    let mismatch = |c: &mut Ctx, x: u8, y: u8| -> Esc { raise_msg(c, c.vm().c_argument_error.get(), &format!("incompatible encodings: {} and {}", en::enc_name(x), en::enc_name(y))) };
    c.park(1, |c, q| {
        q.set(0, keep);
        for i in 0..n {
            let x = c.ary_get(q.get(0), i);
            let r = crate::args::rooted(c, x, |c, xr| check_regexp_type(c, xr))?;
            let (part, e, kind) = if r != NIL {
                let rr = rxc(c, r)?;
                let e = rr.enc;
                let kind = if !en::ascii_compat(e) { 2 } else if rr.fixed() { 1 } else { 0 };
                (crate::regexp::regexp_to_s_term(rr, 0xff), e, kind)
            } else {
                let x = c.ary_get(q.get(0), i);
                let sv = expect_str(c, x)?;
                let e = c.str_enc(sv);
                let kind = if !en::ascii_compat(e) { 2 } else if is_ascii(c.str_bytes(sv)) { 0 } else { 1 };
                let q = re_s_escape::call(c, NIL, &[sv], Blk::NONE)?;
                (c.str_bytes(q).to_vec(), e, kind)
            };
            match kind {
                2 => match incompat { None => incompat = Some(e), Some(p) if p != e => return Err(mismatch(c, p, e)), _ => {} },
                1 => match fixed { None => fixed = Some(e), Some(p) if p != e => return Err(mismatch(c, p, e)), _ => {} },
                _ => asciionly = true,
            }
            if let Some(w) = incompat {
                if asciionly { return arg_err(c, format!("ASCII incompatible encoding: {}", en::enc_name(w))); }
                if let Some(f) = fixed { return Err(mismatch(c, w, f)); }
            }
            if i > 0 { src.push(b'|'); }
            // joined in UTF-8 when the result is ASCII-incompatible (CRuby appends "|" in its encoding)
            if incompat.is_some() { src.extend_from_slice(&to_utf8_form(&part, e)); } else { src.extend_from_slice(&part); }
        }
        Ok(())
    })?;
    let enc = incompat.or(fixed).unwrap_or(ENC_BINARY);
    if incompat.is_some() { src = utf8_to_wide(&src, enc); }
    let s = c.str_from_vec_enc(src, enc);
    new_regexp(c, k, s)
});
/// The String a match method searches: a Symbol's name, or the to_str of anything else.
// a Symbol's is its frozen name (rb_sym2str), held by vm.sym_names
fn subject(c: &mut Ctx, v: Value) -> RV {
    if v.is_sym() { return Ok(crate::builtins::symbol_methods::sym_name_str(c, v)); }
    expect_str(c, v)
}
/// f on v's subject, which stays in a park slot while f runs (to_str / the searches collect)
#[inline]
fn with_subject<R>(c: &mut Ctx, v: impl Rooted, f: impl FnOnce(&mut Ctx, &crate::slots::Slot) -> Result<R, Esc>) -> Result<R, Esc> {
    c.park(1, |c, p| { let s = if is_string(v.v(c)) { v.v(c) } else { subject(c, v.v(c))? }; p.set(0, s); f(c, p.slot(0)) })
}
cfa!(re_match, |c, a, blk| {
    if a.is_empty() || a.len() > 2 { return argc_err(c, a.len(), 1, 2); }
    if a.arg(0).v(c) == NIL { crate::builtins::svar::set_last_match(c, NIL); return Ok(NIL); }
    let slf = a.recv();
    let m = with_subject(c, a.arg(0), |c, sv| {
        let pos = if a.len() > 1 { let p = crate::builtins::numeric_methods::num_to_long(c, a.arg(1).v(c))?; let n = c.str_char_len(sv.v(c)) as i64; let p = if p < 0 { p + n } else { p }; if p < 0 || p > n { crate::builtins::svar::set_last_match(c, NIL); return Ok(NIL); } c.char_offsets(sv.v(c))[p as usize] } else { 0 };
        search(c, slf.v(c), sv.v(c), pos, true)
    })?;
    if m != NIL && !blk.is_null() { return yield1(c, blk, m); }
    Ok(m)
});
cfa!(re_match_p, |c, a, _b| {
    if a.is_empty() || a.len() > 2 { return argc_err(c, a.len(), 1, 2); }
    if a.arg(0).v(c) == NIL { return Ok(FALSE); }
    let slf = a.recv();
    with_subject(c, a.arg(0), |c, sv| {
        let pos = if a.len() > 1 { let p = crate::builtins::numeric_methods::num_to_long(c, a.arg(1).v(c))?; let n = c.str_char_len(sv.v(c)) as i64; let p = if p < 0 { p + n } else { p }; if p < 0 || p > n { prepare(c, slf.v(c), sv.v(c))?; return Ok(FALSE); } c.char_offsets(sv.v(c))[p as usize] } else { 0 };
        Ok(Value::bool(search_timed(c, slf.v(c), sv.v(c), pos)?.is_some()))
    })
});
cfa!(re_match_op, |c, a, _b| {
    if a.arg(0).v(c) == NIL { crate::builtins::svar::set_last_match(c, NIL); return Ok(NIL); }
    let slf = a.recv();
    with_subject(c, a.arg(0), |c, sv| {
        let m = search(c, slf.v(c), sv.v(c), 0, true)?;
        if m == NIL { return Ok(NIL); }
        let off = md(c, m).groups[0].map_or(0, |g| g.0);
        Ok(Value::fix(byte_to_char(c, sv.v(c), off)))
    })
});
// Regexp#~: match against $_.
cfa!(re_tilde, |c, a, _b| {
    let line = gvar_get(c, intern(b"$_"))?;
    if !is_string(line) { crate::builtins::svar::set_last_match(c, NIL); return Ok(NIL); }
    re_match_op::call(c, a.recv().v(c), &[line], Blk::NONE)
});
cfa!(re_eqq, |c, a, _b| {
    let slf = a.recv();
    let v = a.arg(0);
    if !(is_string(v.v(c)) || v.v(c).is_sym() || (v.v(c).is_heap() && respond_to(c, v.v(c), s::to_str, true))) { crate::builtins::svar::set_last_match(c, NIL); return Ok(FALSE); }
    with_subject(c, v, |c, sv| { let m = search(c, slf.v(c), sv.v(c), 0, true)?; Ok(Value::bool(m != NIL)) })
});
cfa!(re_source, |c, a, _b| {
    let r = rxc(c, a.recv().v(c))?;
    let (src, e) = (r.src.clone(), r.enc);
    let s = c.str_new_enc(&src, e); obj_set_flags(s, FL_FROZEN); Ok(s)
});
cfa!(re_fixed_encoding, |c, a, _b| Ok(Value::bool(rx(c, a.recv().v(c)).fixed())));
cfa!(re_encoding, |c, a, _b| { let e = rx(c, a.recv().v(c)).enc; Ok(crate::builtins::encoding::encoding_value(c, e)) });
cfa!(re_inspect, |c, a, _b| {
    let slf = a.recv();
    if rx(c, slf.v(c)).re.is_none() { let t = any_to_s_str(c, slf.v(c)); return Ok(c.str_new(t.as_bytes())); }
    let r = rx(c, slf.v(c));
    let (t, e) = (regexp_inspect(r), if crate::builtins::encoding::ascii_compat(r.enc) { r.enc } else { ENC_ASCII });
    Ok(c.str_from_vec_enc(t, e))
});
cfa!(re_to_s, |c, a, _b| { let r = rxc(c, a.recv().v(c))?; let (t, e) = (regexp_to_s(r), r.enc); Ok(c.str_from_vec_enc(t, e)) });
cfa!(re_options, |c, a, _b| Ok(Value::fix((rxc(c, a.recv().v(c))?.opts & RE_OPT_MASK) as i64)));
cfa!(re_casefold, |c, a, _b| Ok(Value::bool(rxc(c, a.recv().v(c))?.opts & 1 != 0)));
/// rb_reg_equal
pub fn reg_equal(c: &mut Ctx, a: Value, b: Value) -> Result<bool, Esc> {
    if a == b { return Ok(true); }
    if !is_regexp(c, b) { return Ok(false); }
    rxc(c, a)?; rxc(c, b)?;
    let (r, o) = (rx(c, a), rx(c, b));
    Ok(r.fixed() == o.fixed() && (r.opts & 7) == (o.opts & 7) && r.enc == o.enc && r.src == o.src)
}
cfa!(re_eq, |c, a, _b| Ok(Value::bool(reg_equal(c, a.recv().v(c), a.arg(0).v(c))?)));
cfa!(re_hash, |c, a, _b| {
    let r = rxc(c, a.recv().v(c))?;
    let h = crate::astrust::hash_bytes(&r.src) ^ (((r.opts & 7) as u64) << 8);
    Ok(Value::fix((h >> 2) as i64))
});
cfa!(re_names, |c, a, _b| {
    let names = rxc(c, a.recv().v(c))?.re.as_ref().map(|r| r.names()).unwrap_or_default();
    c.park(1, |c, p| {
        p.set(0, c.ary_new_capa(names.len()));
        for (n, _) in names { let s = c.str_new(n.as_bytes()); c.ary_push(p.get(0), s); }
        Ok(p.get(0))
    })
});
cfa!(re_named_captures, |c, a, _b| {
    let names = rxc(c, a.recv().v(c))?.re.as_ref().map(|r| r.names()).unwrap_or_default();
    // slot 0: the Hash, slot 1: the group's index Array while its key is made
    c.park(2, |c, p| {
        p.set(0, c.hash_new());
        for (n, idx) in names {
            p.set(1, c.ary_from_vec(idx.iter().map(|&i| Value::fix(i as i64)).collect()));
            let k = c.str_new(n.as_bytes());
            crate::hash::hash_set(c, p.get(0), k, p.get(1))?;
        }
        Ok(p.get(0))
    })
});
cfa!(re_s_last_match, |c, a, _b| {
    if let Some(i) = a.get(0) {
        let lm = crate::builtins::svar::last_match(c);
        if lm == NIL { return Ok(NIL); }
        if i.v(c).is_sym() || is_string(i.v(c)) { return md_aref::call(c, lm, &[i.v(c)], Blk::NONE); }
        let n = crate::builtins::numeric_methods::num_to_long(c, i.v(c))?;
        let lm = crate::builtins::svar::last_match(c);
        return Ok(nth_match(c, lm, n));
    }
    Ok(crate::builtins::svar::last_match(c))
});
cfa!(re_timeout, |c, a, _b| { let t = rx(c, a.recv().v(c)).timeout; Ok(t.map_or(NIL, |f| c.float_new(f))) });
cfa!(re_s_timeout, |c, a, _b| {
    let t = crate::regexp::TIMEOUT.load(std::sync::atomic::Ordering::Relaxed);
    Ok(if t == crate::regexp::NO_TIMEOUT { NIL } else { c.float_new(f64::from_bits(t)) })
});
cfa!(re_s_set_timeout, |c, a, _b| {
    let t = if a.arg(0).v(c) == NIL { None } else {
        let f = crate::builtins::numeric_methods::to_f(c, a.arg(0).v(c))?;
        if !(f > 0.0) || f.is_nan() { let t = inspect_str(c, a.arg(0).v(c))?; return arg_err(c, format!("invalid timeout: {}", t)); }
        Some(f)
    };
    crate::regexp::TIMEOUT.store(t.map_or(crate::regexp::NO_TIMEOUT, f64::to_bits), std::sync::atomic::Ordering::Relaxed);
    Ok(a.arg(0).v(c))
});
// Regexp.linear_time?: Onigmo's memoization applies unless the pattern has backrefs,
// subexpression calls, the absent operator or captures inside lookarounds.
cfa!(re_s_linear_time, |c, a, _b| {
    let n = if kw_arg(c, &a.vals(c)).is_some() { a.len() - 1 } else { a.len() };
    if n == 0 || n > 2 { return argc_err(c, n, 1, 2); }
    let r = if is_regexp(c, a.arg(0).v(c)) {
        if n > 1 { reg_warn(c, "flags ignored")?; }
        a.arg(0).v(c)
    } else {
        let k = c.vm().c_regexp.get();
        crate::builtins::object::c_new::call(c, k, &a.vals(c), Blk::NONE)?
    };
    Ok(Value::bool(rxc(c, r)?.re.as_ref().map_or(false, |re| re.linear_time())))
});

// MatchData
/// NUM2INT with the fixnum-in-int case inline (MatchData#[] is hot)
#[inline(always)]
fn md_int(c: &mut Ctx, k: Value) -> Result<i64, Esc> {
    if k.is_fixnum() { let v = k.as_fix(); if v as i32 as i64 == v { return Ok(v); } }
    crate::builtins::numeric_methods::num_to_int32(c, k)
}
/// by-value entry for string_methods.rs
pub(crate) fn group_index(c: &mut Ctx, m: Value, k: Value) -> Result<Option<usize>, Esc> {
    crate::args::rooted(c, m, |c, mr| crate::args::rooted(c, k, |c, kr| group_index_r(c, mr, kr)))
}
fn group_index_r(c: &mut Ctx, m: impl Rooted, k: impl Rooted) -> Result<Option<usize>, Esc> {
    if k.v(c).is_sym() || is_string(k.v(c)) {
        let nm = if k.v(c).is_sym() { crate::symbol::sym_str(k.v(c).as_sym()) } else { String::from_utf8_lossy(c.str_bytes(k.v(c))).into_owned() };
        let r = rregexp(c, md(c, m.v(c)).regexp);
        let idx = r.and_then(|r| r.re.as_ref()).map(|r| r.group_index(&nm)).unwrap_or_default();
        if idx.is_empty() { return err(c, c.vm().c_index_error.get(), format!("undefined group name reference: {}", nm)); }
        for &i in idx.iter().rev() { if md(c, m.v(c)).groups.get(i).map(|g| g.is_some()).unwrap_or(false) { return Ok(Some(i)); } }
        return Ok(Some(*idx.last().unwrap()));
    }
    let i = md_int(c, k.v(c))?;
    let n = md(c, m.v(c)).groups.len() as i64;
    // like rb_reg_nth_match, a negative index never reaches group 0
    let i = if i < 0 { if i + n <= 0 { return Ok(None); } i + n } else { i };
    if i >= n { return Ok(None); }
    Ok(Some(i as usize))
}
/// match_backref_number + bounds check (begin/end/offset/byte*): no negative indices.
fn group_index_strict(c: &mut Ctx, m: impl Rooted, k: impl Rooted) -> Result<usize, Esc> {
    if k.v(c).is_sym() || is_string(k.v(c)) { return Ok(group_index_r(c, m, k)?.unwrap_or(0)); }
    let i = md_int(c, k.v(c))?;
    if i < 0 || i >= md(c, m.v(c)).groups.len() as i64 { return err(c, c.vm().c_index_error.get(), format!("index {} out of matches", i)); }
    Ok(i as usize)
}
cfa!(md_aref, |c, a, _b| { a.check_argc(c, 1, 2)?;
    let slf = a.recv();
    if a.len() == 2 || is_range(a.arg(0).v(c)) { return result_slot(c, |c, s| { let all = md_to_a::call(c, slf.v(c), &[], Blk::NONE)?; s.set(all); crate::builtins::array_methods::ary_aref(c, all, &a.vals(c)) }); }
    if is_string(a.arg(0).v(c)) { md_name_enc_check(c, slf.v(c), a.arg(0).v(c))?; }
    match group_index_r(c, slf, a.arg(0))? { Some(i) => Ok(nth_match(c, slf.v(c), i as i64)), None => Ok(NIL) }
});
/// MatchData#[] with a String name: a non-ASCII name in another encoding than the regexp's is an IndexError.
#[inline]
fn md_name_enc_check(c: &mut Ctx, m: Value, name: Value) -> Result<(), Esc> {
    if c.str_bytes(name).is_ascii() { return Ok(()); }
    let renc = rregexp(c, md(c, m).regexp).map(|r| r.enc);
    if renc == Some(c.str_enc(name)) { return Ok(()); }
    md_name_enc_fail(c, name)
}
#[cold]
fn md_name_enc_fail(c: &mut Ctx, name: Value) -> Result<(), Esc> {
    let nm = String::from_utf8_lossy(c.str_bytes(name)).into_owned();
    err(c, c.vm().c_index_error.get(), format!("undefined group name reference: {}", nm))
}
cfa!(md_match, |c, a, _b| { let i = group_index_strict(c, a.recv(), a.arg(0))?; Ok(nth_match(c, a.recv().v(c), i as i64)) });
cfa!(md_match_length, |c, a, _b| {
    let i = group_index_strict(c, a.recv(), a.arg(0))?;
    let v = nth_match(c, a.recv().v(c), i as i64);
    Ok(if v == NIL { NIL } else { Value::fix(c.str_char_len(v) as i64) })
});
cfa!(md_to_a, |c, a, _b| {
    let slf = a.recv();
    let n = md(c, slf.v(c)).groups.len();
    c.park(1, |c, p| {
        p.set(0, c.ary_new_capa(n));
        for i in 0..n { let x = nth_match(c, slf.v(c), i as i64); c.ary_push(p.get(0), x); }
        Ok(p.get(0))
    })
});
cfa!(md_captures, |c, a, _b| match_groups_array(c, a.recv().v(c)));
cfa!(md_named_captures, |c, a, _b| { { let n = a.len() - kw_arg(c, &a.vals(c)).is_some() as usize; if n > 0 { return argc_err(c, n, 0, 0); } }
    let slf = a.recv();
    let symk = match kw_arg(c, &a.vals(c)) { Some(_) => crate::hash::hash_get_opt(c, a.arg(a.len() - 1).v(c), sym_value("symbolize_names"))?.map(|v| v.truthy()).unwrap_or(false), None => false };
    let names = rregexp(c, md(c, slf.v(c)).regexp).and_then(|r| r.re.as_ref()).map(|r| r.names()).unwrap_or_default();
    // slots: the Hash, the group's value while its key is made
    c.park(2, |c, p| {
        p.set(0, c.hash_new());
        for (n, idx) in names {
            p.set(1, NIL);
            for &i in idx.iter() { let x = nth_match(c, slf.v(c), i as i64); if x != NIL { p.set(1, x); } }
            let k = if symk { Value::sym(intern(n.as_bytes())) } else { c.str_new(n.as_bytes()) };
            crate::hash::hash_set(c, p.get(0), k, p.get(1))?;
        }
        Ok(p.get(0))
    })
});
cfa!(md_names, |c, a, b| { let r = md(c, a.recv().v(c)).regexp; if r == NIL { return Ok(c.ary_new()); } re_names::call(c, r, &a.vals(c), b) });
/// Character offset of an end (0: begin, 1: end) of group k.
fn md_edge_i(c: &mut Ctx, slf: impl Rooted, k: impl Rooted, end: bool) -> Result<Option<i64>, Esc> {
    let i = group_index_strict(c, slf, k)?;
    let m = md(c, slf.v(c));
    Ok(match m.groups[i] { Some((s2, e)) => Some(byte_to_char(c, m.str, if end { e } else { s2 })), None => None })
}
fn md_edge(c: &mut Ctx, slf: impl Rooted, k: impl Rooted, end: bool) -> RV { Ok(md_edge_i(c, slf, k, end)?.map_or(NIL, Value::fix)) }
cfa!(md_begin, |c, a, _b| md_edge(c, a.recv(), a.arg(0), false));
cfa!(md_end, |c, a, _b| md_edge(c, a.recv(), a.arg(0), true));
cfa!(md_offset, |c, a, _b| { let x = md_edge_i(c, a.recv(), a.arg(0), false)?; let y = md_edge_i(c, a.recv(), a.arg(0), true)?; Ok(c.ary_new_from(&[x.map_or(NIL, Value::fix), y.map_or(NIL, Value::fix)])) });
cfa!(md_byteoffset, |c, a, _b| {
    let i = group_index_strict(c, a.recv(), a.arg(0))?;
    let pair = match md(c, a.recv().v(c)).groups.get(i).copied().flatten() { Some((s2, e)) => [Value::fix(s2 as i64), Value::fix(e as i64)], None => [NIL, NIL] };
    Ok(c.ary_new_from(&pair))
});
// MatchData#bytebegin / #byteend (3.4)
cfa!(md_bytebegin, |c, a, _b| { let i = group_index_strict(c, a.recv(), a.arg(0))?; Ok(md(c, a.recv().v(c)).groups.get(i).copied().flatten().map_or(NIL, |(s2, _)| Value::fix(s2 as i64))) });
cfa!(md_byteend, |c, a, _b| { let i = group_index_strict(c, a.recv(), a.arg(0))?; Ok(md(c, a.recv().v(c)).groups.get(i).copied().flatten().map_or(NIL, |(_, e)| Value::fix(e as i64))) });
cfa!(md_pre, |c, a, _b| Ok(match_pre(c, a.recv().v(c))));
cfa!(md_post, |c, a, _b| Ok(match_post(c, a.recv().v(c))));
cfa!(md_to_s, |c, a, _b| Ok(nth_match(c, a.recv().v(c), 0)));
cfa!(md_size, |c, a, _b| Ok(Value::fix(md(c, a.recv().v(c)).groups.len() as i64)));
// the snapshot taken at match time is already frozen
cfa!(md_string, |c, a, _b| Ok(md(c, a.recv().v(c)).str));
cfa!(md_regexp, |c, a, _b| Ok(md(c, a.recv().v(c)).regexp));
cfa!(md_values_at, |c, a, b| {
    let slf = a.recv();
    // slots: every group, the result, a range's part
    c.park(3, |c, p| {
        p.set(0, md_to_a::call(c, slf.v(c), &[], b)?);
        p.set(1, c.ary_new());
        for j in 0..a.len() {
            let k = a.arg(j);
            if k.v(c).is_sym() || is_string(k.v(c)) {
                let i = group_index_r(c, slf, k)?.unwrap_or(0);
                let v = nth_match(c, slf.v(c), i as i64);
                c.ary_push(p.get(1), v);
            } else if is_range(k.v(c)) {
                p.set(2, crate::builtins::array_methods::a_values_at::call(c, p.get(0), &[k.v(c)], b)?);
                for i in 0..c.ary_len(p.get(2)) { let v = c.ary_get(p.get(2), i); c.ary_push(p.get(1), v); }
            } else {
                let v = match group_index_r(c, slf, k)? { Some(i) => nth_match(c, slf.v(c), i as i64), None => NIL };
                c.ary_push(p.get(1), v);
            }
        }
        Ok(p.get(1))
    })
});
cfa!(md_inspect, |c, a, _b| {
    let slf = a.recv();
    let mut out = String::from("#<MatchData ");
    let m0 = nth_match(c, slf.v(c), 0);
    out.push_str(&inspect_str(c, m0)?);
    let names: Vec<(String, Vec<usize>)> = rregexp(c, md(c, slf.v(c)).regexp).and_then(|r| r.re.as_ref()).map(|r| r.names()).unwrap_or_default();
    let n = md(c, slf.v(c)).groups.len();
    for i in 1..n {
        let label = names.iter().find(|(_, idx)| idx.contains(&i)).map(|(n, _)| n.clone()).unwrap_or(i.to_string());
        out.push(' '); out.push_str(&label); out.push(':');
        let g = nth_match(c, slf.v(c), i as i64);
        out.push_str(&inspect_str(c, g)?);
    }
    out.push('>');
    Ok(c.str_new(out.as_bytes()))
});
cfa!(md_eq, |c, a, _b| {
    let (slf, o) = (a.recv().v(c), a.arg(0).v(c));
    if slf == o { return Ok(TRUE); }
    let Some(o) = rmatch(c, o) else { return Ok(FALSE) };
    let m = md(c, slf);
    let (r1, r2) = (m.regexp, o.regexp);
    if m.groups != o.groups || !c.str_eq(m.str, o.str) || c.str_enc(m.str) != c.str_enc(o.str) { return Ok(FALSE); }
    Ok(Value::bool(reg_equal(c, r1, r2)?))
});
// match_hash: the regexp's, the string's and the offsets
cfa!(md_hash, |c, a, _b| {
    let (r, st, g) = { let m = md(c, a.recv().v(c)); (m.regexp, m.str, m.groups.clone()) };
    let mut h = crate::astrust::hash_merge(re_hash::call(c, r, &[], Blk::NONE)?.as_fix() as u64, c.str_hash(st));
    for x in g { h = crate::astrust::hash_merge(h, x.map_or(u64::MAX, |(b, e)| (b as u64) << 32 ^ e as u64)); }
    Ok(Value::fix((h >> 2) as i64))
});
cfa!(md_deconstruct_keys, |c, a, b| {
    let (slf, keys) = (a.recv(), a.arg(0));
    if keys.v(c) == NIL {
        // slots: the named captures, the result
        return c.park(2, |c, p| {
            p.set(0, md_named_captures::call(c, slf.v(c), &[], b)?);
            p.set(1, c.hash_new());
            crate::hash::hash_each(c, p.get(0), |c, k, v| { let ks = c.str_to_sym(k); crate::hash::hash_set(c, p.get(1), ks, v) })?;
            Ok(p.get(1))
        });
    }
    if !is_array(keys.v(c)) { let t = class_path(c, real_class_of(c, keys.v(c))); return type_err(c, format!("wrong argument type {} (expected Array)", t)); }
    let nk = c.ary_len(keys.v(c));
    let names = rregexp(c, md(c, slf.v(c)).regexp).and_then(|r| r.re.as_ref()).map(|r| r.names()).unwrap_or_default();
    if nk > names.len() { return Ok(c.hash_new()); }
    c.park(1, |c, p| {
        p.set(0, c.hash_new());
        for j in 0..nk {
            let k = c.ary_get(keys.v(c), j);
            if !k.is_sym() { let t = class_path(c, real_class_of(c, k)); return type_err(c, format!("wrong argument type {} (expected Symbol)", t)); }
            let nm = crate::symbol::sym_str(k.as_sym());
            if !names.iter().any(|(n, _)| *n == nm) { break; }
            let i = group_index_r(c, slf, k_fixed(k))?.unwrap_or(0);
            let v = nth_match(c, slf.v(c), i as i64);
            crate::hash::hash_set(c, p.get(0), k, v)?;
        }
        Ok(p.get(0))
    })
});
/// A Symbol: not a heap Value, so it is its own root.
fn k_fixed(k: Value) -> crate::args::Fixed { crate::args::Fixed::imm(k) }

pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if let Some(r) = rregexp(c, v) {
        let (src, opts, enc, timeout, init) = (r.src.clone(), r.opts, r.enc, r.timeout, r.re.is_some());
        let re = if init { regexp_build(&src, enc, opts).ok().map(|x| x.3) } else { None };
        return Ok(Some(c.alloc(obj_klass(v), Body::Data(Box::new(RRegexp { src, opts, re, enc, timeout })))));
    }
    if let Some(m) = rmatch(c, v) { let (re, s, g) = (m.regexp, m.str, m.groups.clone()); return Ok(Some(match_new(c, re, s, g))); }
    Ok(None)
}
pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    if crate::builtins::inherits(c, klass, c.vm().c_regexp.get()) {
        return Ok(Some(c.alloc(klass, Body::Data(Box::new(RRegexp { src: vec![], opts: 0, re: None, enc: ENC_BINARY, timeout: None })))));
    }
    Ok(None)
}

/// Boot: Regexp and MatchData; returns (Regexp, MatchData).
pub fn init(c: &mut Ctx) -> (Value, Value) {
    let vmr = c.vm();
    let r = define_class(c, "Regexp", vmr.c_object.get());
    define_private_cfunc(c, r, "initialize_copy", crate::builtins::object::k_init_copy, 1);
    class_set_alloc(c, r, AllocKind::None);
    const_set(c, r, intern(b"IGNORECASE"), Value::fix(1));
    const_set(c, r, intern(b"EXTENDED"), Value::fix(2));
    const_set(c, r, intern(b"MULTILINE"), Value::fix(4));
    const_set(c, r, intern(b"FIXEDENCODING"), Value::fix(RE_OPT_FIXED as i64));
    const_set(c, r, intern(b"NOENCODING"), Value::fix(RE_OPT_ENC_NONE as i64));
    define_singleton_cfunc(c, r, "escape", re_s_escape, 1);
    define_singleton_cfunc(c, r, "quote", re_s_escape, 1);
    define_singleton_cfunc(c, r, "union", re_s_union, -1);
    define_singleton_cfunc(c, r, "last_match", re_s_last_match, -1);
    define_singleton_cfunc(c, r, "compile", re_s_compile, -1);
    define_singleton_cfunc(c, r, "try_convert", re_s_try_convert, 1);
    define_singleton_cfunc(c, r, "linear_time?", re_s_linear_time, -1);
    define_singleton_cfunc(c, r, "timeout", re_s_timeout, 0);
    define_singleton_cfunc(c, r, "timeout=", re_s_set_timeout, 1);
    define_private_cfunc(c, r, "initialize", re_initialize, -1);
    define_class_under(c, r, "TimeoutError", vmr.c_regexp_error.get());
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, r, n, f, a);
    d(c, "match", re_match, -1); d(c, "match?", re_match_p, -1); d(c, "=~", re_match_op, 1); d(c, "===", re_eqq, 1); d(c, "~", re_tilde, 0); d(c, "source", re_source, 0); d(c, "encoding", re_encoding, 0); d(c, "fixed_encoding?", re_fixed_encoding, 0);
    d(c, "inspect", re_inspect, 0); d(c, "to_s", re_to_s, 0); d(c, "options", re_options, 0); d(c, "casefold?", re_casefold, 0); d(c, "==", re_eq, 1);
    d(c, "eql?", re_eq, 1); d(c, "hash", re_hash, 0); d(c, "names", re_names, 0); d(c, "named_captures", re_named_captures, 0); d(c, "timeout", re_timeout, 0);
    let m = define_class(c, "MatchData", vmr.c_object.get());
    define_private_cfunc(c, m, "initialize_copy", crate::builtins::object::k_init_copy, 1);
    class_set_alloc(c, m, AllocKind::None);
    let ms = singleton_class(c, m);
    define_method_me(c, ms, intern(b"allocate"), new_me(intern(b"allocate"), ms, VISI_PUBLIC, MKind::Undef));
    define_method_me(c, ms, intern(b"new"), new_me(intern(b"new"), ms, VISI_PUBLIC, MKind::Undef));
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, m, n, f, a);
    d(c, "[]", md_aref, -1); d(c, "to_a", md_to_a, 0); d(c, "captures", md_captures, 0); crate::builtins::object::alias_builtin(c, m, "deconstruct", "captures"); d(c, "named_captures", md_named_captures, -1);
    d(c, "names", md_names, 0); d(c, "begin", md_begin, 1); d(c, "end", md_end, 1); d(c, "offset", md_offset, 1); d(c, "byteoffset", md_byteoffset, 1); d(c, "bytebegin", md_bytebegin, 1); d(c, "byteend", md_byteend, 1);
    d(c, "pre_match", md_pre, 0); d(c, "post_match", md_post, 0); d(c, "to_s", md_to_s, 0); d(c, "size", md_size, 0); d(c, "length", md_size, 0);
    d(c, "string", md_string, 0); d(c, "regexp", md_regexp, 0); d(c, "values_at", md_values_at, -1); d(c, "inspect", md_inspect, 0); d(c, "==", md_eq, 1);
    d(c, "eql?", md_eq, 1); d(c, "hash", md_hash, 0); d(c, "deconstruct_keys", md_deconstruct_keys, 1); d(c, "match", md_match, 1); d(c, "match_length", md_match_length, 1);
    (r, m)
}
