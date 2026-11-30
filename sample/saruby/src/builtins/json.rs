// JSON (generator + parser), native; built on first `require "json"`.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::{obj_klass, obj_set_flags, obj_set_klass, Global};
use crate::builtins::marshal::each_pair;
use crate::array::*;
use crate::builtins::kernel::*;
use crate::builtins::numeric_methods::num_to_long;
use crate::hash::*;
use crate::string::*;
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;
use crate::args::Rooted;
use crate::slots::Slot;
use crate::{cfa, cfa_pairs};

static M_JSON: Global = Global::new();
static C_STATE: Global = Global::new();
fn jconst(c: &Ctx, name: &str) -> Value { const_get_at(c, M_JSON.get(c), intern(name.as_bytes())).unwrap() }
fn jerr<T>(c: &mut Ctx, klass: &str, msg: impl AsRef<str>) -> Result<T, Esc> { let k = jconst(c, klass); err(c, k, msg) }
/// dst[k] = v for each pair of src, slot by slot (hashing a key may run Ruby code).
fn merge_into(c: &mut Ctx, dst: Value, src: Value) -> Result<(), Esc> {
    // dst parked: each pair's hash_set allocates
    c.park(1, |c, p| { p.set(0, dst); each_pair(c, src, |c, k, v| hash_set(c, p.get(0), k, v)) })
}
/// GeneratorError for a String that is not valid UTF-8.
fn bad_utf8(c: &mut Ctx, src: Value) -> Esc {
    // src parked across make_exception (error path)
    c.park_low(1, |c, p| {
        p.set(0, src);
        let e = make_exception(c, jconst(c, "GeneratorError"), "source sequence is illegal/malformed utf-8");
        ivar_set_raw(c, e, intern(b"@invalid_object"), p.get(0));
        raise_exc(c, e)
    })
}

// ---- generator --------------------------------------------------------------------------------

// state / opts / coder live in the caller's park slots (a Value here would go stale at the next collection)
struct Gen<'a> { out: Vec<u8>, indent: Vec<u8>, space: Vec<u8>, space_before: Vec<u8>, object_nl: Vec<u8>, array_nl: Vec<u8>,
             allow_nan: bool, ascii_only: bool, script_safe: bool, max_nesting: usize, depth: usize, state: &'a Slot, opts: &'a Slot, coder: &'a Slot, strict: bool }

fn opt(c: &mut Ctx, h: Value, k: &str) -> Result<Option<Value>, Esc> { if h == NIL { return Ok(None); } hash_get_opt(c, h, sym_value(k)) }
fn opt_bytes(c: &mut Ctx, h: Value, k: &str) -> Result<Vec<u8>, Esc> { Ok(match opt(c, h, k)? { Some(v) if is_string(v) => c.str_bytes(v).to_vec(), _ => vec![] }) }
fn opt_bool(c: &mut Ctx, h: Value, k: &str) -> Result<bool, Esc> { Ok(opt(c, h, k)?.map(|v| v.truthy()).unwrap_or(false)) }
/// Generator settings from nil / Hash / JSON::State in `v`; the State, its options and the coder live in the given slots.
fn gen_from<'a>(c: &mut Ctx, v: &Slot, state: &'a Slot, opts: &'a Slot, coder: &'a Slot) -> Result<Gen<'a>, Esc> {
    let mut depth = 0;
    if v.get() == NIL {}
    else if is_hash(v.get()) { opts.set(v.get()); }
    else if v.get().is_heap() && real_class_of(c, v.get()) == C_STATE.get(c) {
        let d = ivar_get(c, v.get(), intern(b"@depth"));
        opts.set(ivar_get(c, v.get(), intern(b"@opts"))); state.set(v.get());
        if d.is_fixnum() { depth = d.as_fix() as usize; }
    } else if respond_to(c, v.get(), intern(b"to_h"), true) { let h = funcall(c, v.get(), intern(b"to_h"), &[], std::ptr::null())?; opts.set(h); }
    else { return type_err(c, "can't convert to Hash"); }
    let max_nesting = match opt(c, opts.get(), "max_nesting")? { Some(m) if m.is_fixnum() => m.as_fix().max(0) as usize, Some(_) => 0, None => 100 };
    Ok(Gen { out: vec![], indent: opt_bytes(c, opts.get(), "indent")?, space: opt_bytes(c, opts.get(), "space")?, space_before: opt_bytes(c, opts.get(), "space_before")?,
             object_nl: opt_bytes(c, opts.get(), "object_nl")?, array_nl: opt_bytes(c, opts.get(), "array_nl")?, allow_nan: opt_bool(c, opts.get(), "allow_nan")?,
             ascii_only: opt_bool(c, opts.get(), "ascii_only")?, script_safe: opt_bool(c, opts.get(), "script_safe")? || opt_bool(c, opts.get(), "escape_slash")?,
             max_nesting, depth, state, opts, coder, strict: opt_bool(c, opts.get(), "strict")? })
}
/// json 3's float text: shortest digits, plain within 7 trailing zeros, else scientific.
fn float_json(f: f64) -> String {
    if f == 0.0 { return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() }; }
    let e = format!("{:e}", f.abs());
    let (mant, exp) = e.split_once('e').unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let nd = digits.len() as i32;
    let k = exp.parse::<i32>().unwrap() - (nd - 1);
    let ex = (k + nd - 1).abs();
    let neg = f < 0.0;
    let body = if k >= 0 && ex < nd + if neg { 6 } else { 7 } { format!("{}{}.0", digits, "0".repeat(k as usize)) }
    else if k < 0 && (k > -7 || ex < 10) {
        let off = nd - k.abs();
        if off <= 0 { format!("0.{}{}", "0".repeat((-off) as usize), digits) } else { format!("{}.{}", &digits[..off as usize], &digits[off as usize..]) }
    } else { format!("{}{}{}e{}{}", &digits[..1], if nd > 1 { "." } else { "" }, &digits[1..], if k + nd - 1 < 0 { "-" } else { "+" }, ex) };
    if neg { format!("-{}", body) } else { body }
}
impl Gen<'_> {
    /// Write b as a JSON string; false (nothing written) if it is not UTF-8 (the caller raises).
    #[must_use]
    fn string(&mut self, b: &[u8]) -> bool {
        if std::str::from_utf8(b).is_err() { return false; }
        self.out.push(b'"');
        let mut i = 0;
        while i < b.len() {
            let ch = b[i];
            match ch {
                b'"' => self.out.extend_from_slice(b"\\\""), b'\\' => self.out.extend_from_slice(b"\\\\"),
                b'\n' => self.out.extend_from_slice(b"\\n"), b'\r' => self.out.extend_from_slice(b"\\r"), b'\t' => self.out.extend_from_slice(b"\\t"),
                8 => self.out.extend_from_slice(b"\\b"), 12 => self.out.extend_from_slice(b"\\f"),
                b'/' if self.script_safe => self.out.extend_from_slice(b"\\/"),
                0..=0x1f => self.out.extend_from_slice(format!("\\u{:04x}", ch).as_bytes()),
                0x80..=0xff => {
                    let (cp, l) = decode_utf8(b, i);
                    if self.ascii_only || (self.script_safe && (cp == 0x2028 || cp == 0x2029)) {
                        if cp >= 0x10000 { let v = cp - 0x10000; self.out.extend_from_slice(format!("\\u{:04x}\\u{:04x}", 0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff)).as_bytes()); }
                        else { self.out.extend_from_slice(format!("\\u{:04x}", cp).as_bytes()); }
                    } else { self.out.extend_from_slice(&b[i..i + l]); }
                    i += l; continue;
                }
                _ => self.out.push(ch),
            }
            i += 1;
        }
        self.out.push(b'"');
        true
    }
    fn nl_indent(&mut self, nl: bool) { if nl { for _ in 0..self.depth { self.out.extend_from_slice(&self.indent); } } }
    fn enter(&mut self, c: &mut Ctx) -> Result<(), Esc> {
        self.depth += 1;
        if self.max_nesting != 0 && self.depth > self.max_nesting { return jerr(c, "NestingError", format!("nesting of {} is too deep. Did you try to serialize objects with circular references?", self.depth)); }
        Ok(())
    }
    fn value(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        if v == NIL { self.out.extend_from_slice(b"null"); }
        else if v == TRUE { self.out.extend_from_slice(b"true"); }
        else if v == FALSE { self.out.extend_from_slice(b"false"); }
        else if v.is_fixnum() { self.out.extend_from_slice(v.as_fix().to_string().as_bytes()); }
        else if is_float(v) {
            let f = float_val(v);
            if !f.is_finite() {
                if !self.allow_nan {
                    return Err(c.park_low(1, |c, p| {
                        p.set(0, v);
                        let e = make_exception(c, jconst(c, "GeneratorError"), &format!("{} not allowed in JSON", crate::numeric::float_to_s(f)));
                        ivar_set_raw(c, e, intern(b"@invalid_object"), p.get(0));
                        raise_exc(c, e)
                    }));
                }
                self.out.extend_from_slice(crate::numeric::float_to_s(f).as_bytes());
            } else { self.out.extend_from_slice(float_json(f).as_bytes()); }
        }
        else if is_bignum(v) { self.out.extend_from_slice(c.big(v).to_string_radix(10).as_bytes()); }
        else if is_string(v) && real_class_of(c, v) == c.vm().c_string.get() {
            let enc = c.str_enc(v);
            if enc == ENC_UTF8 || enc == ENC_ASCII || enc == ENC_BINARY {
                if !self.string(c.str_bytes(v)) { return Err(bad_utf8(c, v)); }
            } else {
                // v parked: the transcoding allocates, and the error path reads it
                c.park(2, |c, p| {
                    p.set(0, v);
                    p.set(1, c.hash_new());
                    let o = crate::builtins::encoding::parse_tc_opts(c, p.get(1))?;
                    let src = c.str_bytes(p.get(0)).to_vec();
                    let b = crate::builtins::encoding::transcode(c, &src, enc, ENC_UTF8, &o)?;
                    if !self.string(&b) { return Err(bad_utf8(c, p.get(0))); }
                    Ok(())
                })?;
            }
        }
        else if v.is_sym() { if !self.string(crate::symbol::sym_bytes(v.as_sym())) { return Err(bad_utf8(c, v)); } }
        else if is_array(v) && real_class_of(c, v) == c.vm().c_array.get() {
            if c.ary_len(v) == 0 { self.out.extend_from_slice(b"[]"); return Ok(()); }
            self.enter(c)?;
            self.out.push(b'[');
            self.out.extend_from_slice(&self.array_nl);
            // the Array parked once: each element's generation may allocate
            c.park(1, |c, p| {
                p.set(0, v);
                let mut i = 0;
                while let Some(&x) = c.ary(p.get(0)).get(i) {
                    if i > 0 { self.out.push(b','); self.out.extend_from_slice(&self.array_nl); }
                    self.nl_indent(true);
                    self.value(c, x)?;
                    i += 1;
                }
                Ok(())
            })?;
            self.depth -= 1;
            self.out.extend_from_slice(&self.array_nl);
            self.nl_indent(true);
            self.out.push(b']');
        }
        else if is_hash(v) && real_class_of(c, v) == c.vm().c_hash.get() {
            if c.hash_len(v) == 0 { self.out.extend_from_slice(b"{}"); return Ok(()); }
            self.enter(c)?;
            self.out.push(b'{');
            self.out.extend_from_slice(&self.object_nl);
            // slots: 0 the Hash, 1 the key, 2 the value (one park for all pairs, as each_pair does for the Hash)
            c.park(3, |c, p| {
                p.set(0, v);
                c.hash_iter_enter(p.get(0));
                let mut first = true;
                let mut i = 0;
                let mut r = Ok(());
                while let Some((k, x)) = c.hash_entry_at(p.get(0), i) {
                    i += 1;
                    if k == UNDEF { continue; }
                    p.set(1, k); p.set(2, x);
                    r = self.pair(c, &p, &mut first);
                    if r.is_err() { break; }
                }
                c.hash_iter_leave(p.get(0));
                r
            })?;
            self.depth -= 1;
            self.out.extend_from_slice(&self.object_nl);
            self.nl_indent(true);
            self.out.push(b'}');
        }
        else {
            // slots: 0 the object, 1 the callback's result / the options Hash (Ruby code and allocations below)
            return c.park(2, |c, p| {
                p.set(0, v);
                if self.coder.get() != NIL || self.strict {
                    // Coder / strict mode: the callback turns it into a JSON-native value, or it is an error
                    let r = if self.coder.get() != NIL { call_proc(c, self.coder.get(), &[p.get(0), FALSE], std::ptr::null())? } else { p.get(0) };
                    p.set(1, r);
                    let r = p.get(1);
                    let native = r.is_imm() || is_float(r) || is_bignum(r) || ((is_string(r) || is_array(r) || is_hash(r)) && [c.vm().c_string.get(), c.vm().c_array.get(), c.vm().c_hash.get()].contains(&real_class_of(c, r)));
                    if !native || r == p.get(0) {
                        let e = make_exception(c, jconst(c, "GeneratorError"), &format!("{} not allowed in JSON", class_path(c, real_class_of(c, r))));
                        ivar_set_raw(c, e, intern(b"@invalid_object"), p.get(1));
                        return Err(raise_exc(c, e));
                    }
                    return self.value(c, p.get(1));
                }
                // anything else answers for itself: obj.to_json(state)
                if self.state.get() == NIL {
                    // the opts Hash is parked first; the State goes to its slot as soon as it exists
                    let o = if self.opts.get() == NIL { c.hash_new() } else { self.opts.get() };
                    p.set(1, o);
                    let st = new_object(c, C_STATE.get(c));
                    self.state.set(st);
                    ivar_set_raw(c, self.state.get(), intern(b"@opts"), p.get(1));
                }
                ivar_set_raw(c, self.state.get(), intern(b"@depth"), Value::fix(self.depth as i64));
                let r = funcall(c, p.get(0), intern(b"to_json"), &[self.state.get()], std::ptr::null())?;
                let r = expect_str(c, r)?;
                self.out.extend_from_slice(c.str_bytes(r));
                Ok(())
            });
        }
        Ok(())
    }
    // One pair of the Hash held in the park `p` (slots 1 / 2): the key may be replaced, every step may allocate.
    fn pair(&mut self, c: &mut Ctx, p: &crate::gc::Park<'_>, first: &mut bool) -> Result<(), Esc> {
        if !*first { self.out.push(b','); self.out.extend_from_slice(&self.object_nl); }
        *first = false;
        self.nl_indent(true);
        let k = p.get(1);
        if self.coder.get() != NIL && !is_string(k) && !k.is_sym() { let nk = call_proc(c, self.coder.get(), &[k, TRUE], std::ptr::null())?; p.set(1, nk); }
        let k = p.get(1);
        if k.is_sym() {
            let b = crate::symbol::sym_bytes(k.as_sym());
            if !self.string(b) { let s = c.str_new(b); return Err(bad_utf8(c, s)); }
        } else {
            let ks = if is_string(k) { k } else { crate::rt::srb_tostr(c, k)? };
            if !self.string(c.str_bytes(ks)) { return Err(bad_utf8(c, ks)); }
        }
        self.out.extend_from_slice(&self.space_before);
        self.out.push(b':');
        self.out.extend_from_slice(&self.space);
        self.value(c, p.get(2))
    }
}
/// Argument `i`, or nil when absent.
fn opt_arg(c: &Ctx, a: crate::args::Args<'_>, i: usize) -> Value { match a.get(i) { Some(x) => x.v(c), None => NIL } }
fn generate_with(c: &mut Ctx, x: Value, opts: Value) -> RV {
    // slot 0 the object, 1 the options; 2 / 3 / 4 the Gen's State, options Hash and coder (gen_from allocates)
    c.park(5, |c, p| {
        p.set(0, x); p.set(1, opts);
        let mut g = gen_from(c, p.slot(1), p.slot(2), p.slot(3), p.slot(4))?;
        g.value(c, p.get(0))?;
        Ok(c.str_from_vec(std::mem::take(&mut g.out)))
    })
}
cfa!(j_generate, |c, a, _b| { a.check_argc(c, 1, 2)?; generate_with(c, a.arg(0).v(c), opt_arg(c, a, 1)) });
fn pretty_opts(c: &mut Ctx, extra: Value) -> RV {
    // slot 0 the options Hash, slot 1 `extra`
    c.park(2, |c, p| {
        p.set(1, extra);
        p.set(0, c.hash_new());
        for (k, v) in [("indent", "  "), ("space", " "), ("object_nl", "\n"), ("array_nl", "\n")] { let s = c.str_new(v.as_bytes()); hash_set(c, p.get(0), sym_value(k), s)?; }
        if p.get(1) != NIL { let e = if is_hash(p.get(1)) { p.get(1) } else { funcall(c, p.get(1), intern(b"to_h"), &[], std::ptr::null())? }; merge_into(c, p.get(0), e)?; }
        Ok(p.get(0))
    })
}
cfa!(j_pretty_generate, |c, a, _b| { a.check_argc(c, 1, 2)?; let o = pretty_opts(c, opt_arg(c, a, 1))?; generate_with(c, a.arg(0).v(c), o) });
cfa!(j_dump, |c, a, _b| {
    let n = a.len();
    let has_kw = n > 1 && is_hash(a.arg(n - 1).v(c));
    let npos = if has_kw { n - 1 } else { n };
    // slot 0 the options Hash
    c.park(1, |c, p| {
        p.set(0, c.hash_new());
        hash_set(c, p.get(0), sym_value("allow_nan"), TRUE)?; hash_set(c, p.get(0), sym_value("max_nesting"), FALSE)?;
        if has_kw { merge_into(c, p.get(0), a.arg(n - 1).v(c))?; }
        let mut io = None;
        for i in 1..npos { if a.arg(i).v(c).is_fixnum() { hash_set(c, p.get(0), sym_value("max_nesting"), a.arg(i).v(c))?; } else if a.arg(i).v(c) != NIL { io = Some(i); } }
        let s = generate_with(c, a.arg(0).v(c), p.get(0))?;
        let Some(i) = io else { return Ok(s) };
        funcall(c, a.arg(i).v(c), intern(b"write"), &[s], std::ptr::null())?;
        Ok(a.arg(i).v(c))
    })
});
// obj.to_json(state = nil) for the core classes.
cfa!(o_to_json, |c, a, _b| {
    let core = { let s = a.recv().read(c); s.v().is_imm() || is_float(s.v()) || is_bignum(s.v()) || ((is_string(s.v()) || is_array(s.v()) || is_hash(s.v())) && [c.vm().c_string.get(), c.vm().c_array.get(), c.vm().c_hash.get()].contains(&real_class_of(c, s.v()))) };
    if core { return generate_with(c, a.recv().v(c), opt_arg(c, a, 0)); }
    // generic objects (and subclasses of core classes) become their to_s
    // slot 1 the options argument; 2 / 3 / 4 the Gen's State, options Hash and coder
    c.park(5, |c, p| {
        p.set(1, opt_arg(c, a, 0));
        let mut g = gen_from(c, p.slot(1), p.slot(2), p.slot(3), p.slot(4))?;
        if is_array(a.recv().v(c)) || is_hash(a.recv().v(c)) {
            let k = obj_klass(a.recv().v(c));
            obj_set_klass(a.recv().v(c), if is_array(a.recv().v(c)) { c.vm().c_array.get() } else { c.vm().c_hash.get() });
            let r = g.value(c, a.recv().v(c));
            obj_set_klass(a.recv().v(c), k);
            r?;
        }
        else { let t = crate::rt::srb_tostr(c, a.recv().v(c))?; if !g.string(c.str_bytes(t)) { return Err(bad_utf8(c, t)); } }
        Ok(c.str_from_vec(std::mem::take(&mut g.out)))
    })
});
cfa!(st_initialize, |c, a, _b| {
    // slot 0 the State, slot 1 its opts Hash (merge_into may run Ruby code)
    c.park(2, |c, p| {
        p.set(0, a.recv().v(c)); p.set(1, c.hash_new());
        if let Some(o) = a.get(0) { if o.v(c) != NIL { let o = if is_hash(o.v(c)) { o.v(c) } else { funcall(c, o.v(c), intern(b"to_h"), &[], std::ptr::null())? }; merge_into(c, p.get(1), o)?; } }
        ivar_set_raw(c, p.get(0), intern(b"@opts"), p.get(1)); ivar_set_raw(c, p.get(0), intern(b"@depth"), Value::fix(0));
        Ok(NIL)
    })
});
cfa!(st_generate, |c, a, _b| { generate_with(c, a.arg(0).v(c), a.recv().v(c)) });
// State readers / writers are keyed by the called method's name.
cfa!(st_get, |c, _a, _b| {
    let name = c.cur_method_name().map(crate::symbol::sym_str).unwrap_or_default();
    let key = name.trim_end_matches('?');
    if key == "depth" { return Ok(ivar_get(c, _a.recv().v(c), intern(b"@depth"))); }
    let v = opt(c, ivar_get(c, _a.recv().v(c), intern(b"@opts")), key)?;
    Ok(match (key, v) {
        (_, Some(v)) if name.ends_with('?') => Value::bool(v.truthy()),
        (_, Some(v)) => v,
        ("max_nesting", None) => Value::fix(100),
        ("indent" | "space" | "space_before" | "object_nl" | "array_nl", None) => c.str_new(b""),
        _ if name.ends_with('?') => FALSE,
        _ => NIL,
    })
});
cfa!(st_set, |c, a, _b| {
    let name = c.cur_method_name().map(crate::symbol::sym_str).unwrap_or_default();
    let key = name.trim_end_matches('=');
    if key == "depth" { ivar_set_raw(c, a.recv().v(c), intern(b"@depth"), a.arg(0).v(c)); return Ok(a.arg(0).v(c)); }
    hash_set(c, ivar_get(c, a.recv().v(c), intern(b"@opts")), sym_value(key), a.arg(0).v(c))?;
    Ok(a.arg(0).v(c))
});
cfa!(st_aref, |c, a, _b| { let k = if is_string(a.arg(0).v(c)) { c.str_to_sym(a.arg(0).v(c)) } else { a.arg(0).v(c) }; Ok(hash_get_opt(c, ivar_get(c, a.recv().v(c), intern(b"@opts")), k)?.unwrap_or(NIL)) });
cfa!(st_to_h, |c, _a, _b| { Ok(c.hash_dup(ivar_get(c, _a.recv().v(c), intern(b"@opts")))) });

// ---- parser -----------------------------------------------------------------------------------

// `src`: the input's bytes, copied once (object_class / array_class callbacks may change the String)
// obj_class / ary_class / on_load / the decimal receiver live in the caller's park slots (a Value here would go stale)
struct Parser<'a> { src: Vec<u8>, pos: usize, symbolize: bool, allow_nan: bool, freeze: bool, max_nesting: usize, depth: usize, trailing_comma: bool, dup_key: bool, comments: bool, obj_class: &'a Slot, ary_class: &'a Slot, on_load: &'a Slot, decimal: Option<Sym>, decimal_recv: &'a Slot }
impl Parser<'_> {
    fn fail<T>(&self, c: &mut Ctx, msg: &str, at: usize) -> Result<T, Esc> {
        let b = &self.src;
        let (mut line, mut col) = (1, 1);
        for &ch in &b[..at.min(b.len())] { if ch == b'\n' { line += 1; col = 1; } else { col += 1; } }
        jerr(c, "ParserError", format!("{} at line {} column {}", msg, line, col))
    }
    /// The input from `at`, cut to 32 bytes on a character boundary.
    fn frag(&self, at: usize) -> String {
        let b = &self.src;
        let mut e = (at + 32).min(b.len());
        while e > at && e < b.len() && (b[e] & 0xc0) == 0x80 { e -= 1; }
        String::from_utf8_lossy(&b[at.min(b.len())..e]).into_owned()
    }
    fn ws(&mut self) {
        let b = &self.src;
        loop {
            while self.pos < b.len() && matches!(b[self.pos], b' ' | b'\t' | b'\n' | b'\r') { self.pos += 1; }
            if !self.comments || self.pos + 1 >= b.len() || b[self.pos] != b'/' { return; }
            if b[self.pos + 1] == b'/' { while self.pos < b.len() && b[self.pos] != b'\n' { self.pos += 1; } }
            else if b[self.pos + 1] == b'*' { match b[self.pos + 2..].windows(2).position(|w| w == b"*/") { Some(i) => self.pos += i + 4, None => return } }
            else { return; }
        }
    }
    /// A value, passed through the on_load proc (json 3: its result replaces the value).
    fn value(&mut self, c: &mut Ctx) -> RV {
        let v = self.value_raw(c)?;
        self.loaded(c, v)
    }
    fn loaded(&mut self, c: &mut Ctx, v: Value) -> RV {
        if self.on_load.get() == NIL { return Ok(v); }
        funcall(c, self.on_load.get(), intern(b"call"), &[v], std::ptr::null())
    }
    fn value_raw(&mut self, c: &mut Ctx) -> RV {
        self.ws();
        let b = &self.src;
        let Some(&ch) = b.get(self.pos) else { return self.fail(c, "unexpected end of input", self.pos) };
        match ch {
            b'{' => self.object(c),
            b'[' => self.array(c),
            b'"' => self.string(c),
            b'-' | b'0'..=b'9' => {
                if self.allow_nan && b[self.pos..].starts_with(b"-Infinity") { self.pos += 9; return Ok(c.float_new(f64::NEG_INFINITY)); }
                self.number(c)
            }
            _ => {
                for (lit, v) in [(&b"null"[..], NIL), (b"true", TRUE), (b"false", FALSE)] { if b[self.pos..].starts_with(lit) { self.pos += lit.len(); return Ok(v); } }
                if self.allow_nan {
                    if b[self.pos..].starts_with(b"NaN") { self.pos += 3; return Ok(c.float_new(f64::NAN)); }
                    if b[self.pos..].starts_with(b"Infinity") { self.pos += 8; return Ok(c.float_new(f64::INFINITY)); }
                }
                if matches!(ch, b'n' | b't' | b'f' | b'N' | b'I' | b'/') { return self.fail(c, &format!("unexpected token '{}'", self.frag(self.pos)), self.pos); }
                self.fail(c, &format!("unexpected character: '{}'", self.frag(self.pos)), self.pos)
            }
        }
    }
    fn number(&mut self, c: &mut Ctx) -> RV {
        let b = &self.src;
        let st = self.pos;
        let mut i = st;
        if b[i] == b'-' { i += 1; }
        let ds = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        let mut bad = i == ds || (b[ds] == b'0' && i - ds > 1);
        let mut is_f = false;
        if i < b.len() && b[i] == b'.' { is_f = true; i += 1; let fs = i; while i < b.len() && b[i].is_ascii_digit() { i += 1; } bad |= i == fs; }
        if i < b.len() && (b[i] | 0x20) == b'e' { is_f = true; i += 1; if i < b.len() && (b[i] == b'+' || b[i] == b'-') { i += 1; } let es = i; while i < b.len() && b[i].is_ascii_digit() { i += 1; } bad |= i == es; }
        if bad {
            let mut e = i; while e < b.len() && (b[e].is_ascii_alphanumeric() || matches!(b[e], b'.' | b'+' | b'-')) { e += 1; }
            return self.fail(c, &format!("invalid number: '{}'", String::from_utf8_lossy(&b[st..e])), st);
        }
        self.pos = i;
        if is_f {
            if let Some(mid) = self.decimal {
                let text = c.str_new_enc(&b[st..i], ENC_BINARY);
                return funcall(c, self.decimal_recv.get(), mid, &[text], std::ptr::null());
            }
            return Ok(c.float_new(std::str::from_utf8(&b[st..i]).unwrap().parse::<f64>().unwrap_or(0.0)));
        }
        Ok(str_to_inum(c, &b[st..i], 10, false).unwrap_or(Value::fix(0)))
    }
    fn string(&mut self, c: &mut Ctx) -> RV {
        let b = &self.src;
        let st = self.pos;
        let mut i = st + 1;
        let mut out: Vec<u8> = vec![];
        loop {
            let Some(&ch) = b.get(i) else { return self.fail(c, "unexpected end of input, expected closing \"", i) };
            match ch {
                b'"' => { i += 1; break; }
                b'\\' => {
                    let Some(&e) = b.get(i + 1) else { return self.fail(c, "unexpected end of input, expected closing \"", i + 1) };
                    i += 2;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e), b'b' => out.push(8), b'f' => out.push(12), b'n' => out.push(b'\n'), b'r' => out.push(b'\r'), b't' => out.push(b'\t'),
                        b'u' => {
                            let hex4 = |p: usize| -> Option<u32> { if p + 4 > b.len() { return None; } u32::from_str_radix(std::str::from_utf8(&b[p..p + 4]).ok()?, 16).ok() };
                            let Some(mut cp) = hex4(i) else { return self.fail(c, &format!("incomplete unicode character escape sequence: '{}'", self.frag(i - 2)), i - 2) };
                            i += 4;
                            if (0xd800..0xdc00).contains(&cp) && b[i..].starts_with(b"\\u") { if let Some(lo) = hex4(i + 2) { if (0xdc00..0xe000).contains(&lo) { cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00); i += 6; } } }
                            if (0xd800..0xe000).contains(&cp) { out.extend_from_slice(&[0xef, 0xbf, 0xbd]); } else { encode_utf8(cp, &mut out); }
                        }
                        _ => return self.fail(c, &format!("invalid escape character in string: '{}'", self.frag(i - 2)), i - 2),
                    }
                }
                _ => { out.push(ch); i += 1; }
            }
        }
        self.pos = i;
        let v = c.str_from_vec(out);
        if self.freeze { obj_set_flags(v, FL_FROZEN); }
        Ok(v)
    }
    fn enter(&mut self, c: &mut Ctx) -> Result<(), Esc> {
        self.depth += 1;
        if self.max_nesting != 0 && self.depth > self.max_nesting { return jerr(c, "NestingError", format!("nesting of {} is too deep", self.depth)); }
        stack_check(c, 16)
    }
    fn array(&mut self, c: &mut Ctx) -> RV {
        self.enter(c)?;
        self.pos += 1;
        let out = if self.ary_class.get() == NIL { c.ary_new() } else { crate::builtins::object::c_new(c, self.ary_class.get(), &[], Blk::NONE)? };
        // the result parked once per Array: each element's parse allocates
        c.park(1, |c, p| { p.set(0, out); self.array_in(c, &p) })
    }
    fn array_in(&mut self, c: &mut Ctx, p: &crate::gc::Park<'_>) -> RV {
        self.ws();
        if self.src.get(self.pos) == Some(&b']') { self.pos += 1; self.depth -= 1; return Ok(p.get(0)); }
        loop {
            let v = self.value(c)?;
            if is_array(p.get(0)) { c.ary_push(p.get(0), v); } else { funcall(c, p.get(0), intern(b"<<"), &[v], std::ptr::null())?; }
            self.ws();
            match self.src.get(self.pos) {
                Some(b',') => { self.pos += 1; if self.trailing_comma { self.ws(); if self.src.get(self.pos) == Some(&b']') { self.pos += 1; break; } } }
                Some(b']') => { self.pos += 1; break; }
                None => return self.fail(c, "unexpected end of input", self.pos),
                _ => return self.fail(c, "expected ',' or ']' after array value", self.pos),
            }
        }
        self.depth -= 1;
        if self.freeze { obj_set_flags(p.get(0), FL_FROZEN); }
        Ok(p.get(0))
    }
    fn object(&mut self, c: &mut Ctx) -> RV {
        self.enter(c)?;
        let start = self.pos;
        self.pos += 1;
        let out = if self.obj_class.get() == NIL { c.hash_new() } else { crate::builtins::object::c_new(c, self.obj_class.get(), &[], Blk::NONE)? };
        // slots: 0 the result, 1 the key, 2 the value (read back from the slot after the last GC point)
        c.park(3, |c, p| { p.set(0, out); self.object_in(c, start, p) })
    }
    fn object_in(&mut self, c: &mut Ctx, start: usize, p: crate::gc::Park<'_>) -> RV {
        self.ws();
        if self.src.get(self.pos) == Some(&b'}') { self.pos += 1; self.depth -= 1; return Ok(p.get(0)); }
        let mut after_comma = false;
        loop {
            self.ws();
            match self.src.get(self.pos) {
                Some(b'"') => {}
                None => return self.fail(c, "expected object key, got EOF", self.pos),
                Some(b'}') if after_comma && self.trailing_comma => { self.pos += 1; break; }
                _ => return self.fail(c, &format!("expected object key, got{} '{}'", if after_comma { ":" } else { "" }, self.frag(self.pos)), self.pos),
            }
            let k = self.string(c)?;
            let k = self.loaded(c, k)?;
            p.set(1, k);
            self.ws();
            if self.src.get(self.pos) != Some(&b':') { return self.fail(c, "expected ':' after object key", self.pos); }
            self.pos += 1;
            let v = self.value(c)?;
            p.set(2, v);
            if self.symbolize { let k = c.str_to_sym(p.get(1)); p.set(1, k); }
            if is_hash(p.get(0)) && !self.dup_key && hash_lookup(c, p.get(0), p.get(1))?.is_some() {
                let k = p.get(1);
                let d = if k.is_sym() { format!("\"{}\"", crate::symbol::sym_str(k.as_sym())) } else { inspect_str(c, k)? };
                return self.fail(c, &format!("duplicate key {}", d), start);
            }
            if is_hash(p.get(0)) { hash_aset(c, p.get(0), p.get(1), p.get(2))?; } else { funcall(c, p.get(0), intern(b"[]="), &[p.get(1), p.get(2)], std::ptr::null())?; }
            self.ws();
            match self.src.get(self.pos) {
                Some(b',') => { self.pos += 1; after_comma = true; }
                Some(b'}') => { self.pos += 1; break; }
                None => return self.fail(c, "unexpected end of input", self.pos),
                _ => return self.fail(c, "expected ',' or '}' after object value", self.pos),
            }
        }
        self.depth -= 1;
        if self.freeze { obj_set_flags(p.get(0), FL_FROZEN); }
        Ok(p.get(0))
    }
}
/// decimal_class: the method for a float literal (json 3.1 parser.c: try_convert, new, or Kernel#<Name>); `k`
/// holds the option's value and is left holding the receiver.
fn decimal_class(c: &mut Ctx, k: &Slot) -> Result<Option<Sym>, Esc> {
    if !k.get().truthy() { return Ok(None); }
    if respond_to(c, k.get(), intern(b"try_convert"), false) { return Ok(Some(intern(b"try_convert"))); }
    if respond_to(c, k.get(), intern(b"new"), false) { return Ok(Some(intern(b"new"))); }
    if !is_class_or_module(k.get()) || c.class(k.get()).is_module { return Ok(None); }
    let name = class_path(c, k.get());
    match name.rfind("::") {
        Some(i) => {
            let (o, path) = (c.vm().c_object.get(), c.str_new(name[..i].as_bytes()));
            let m = funcall(c, o, intern(b"const_get"), &[path], std::ptr::null())?;
            k.set(m);
            Ok(Some(intern(name[i + 2..].as_bytes())))
        }
        None => { k.set(c.vm().m_kernel.get()); Ok(Some(intern(name.as_bytes()))) }
    }
}
fn parse_with(c: &mut Ctx, src: Value, opts: Value, bang: bool) -> RV {
    // slot 0 the source String, slot 1 the options (each opt lookup may run Ruby code);
    // 2 on_load, 3 object_class, 4 array_class, 5 the decimal receiver: the Parser's roots
    c.park(6, |c, sl| {
    sl.set(0, src); sl.set(1, opts);
    let s = expect_str(c, sl.get(0))?;
    sl.set(0, s);
    let mut p = Parser { src: c.str_bytes(sl.get(0)).to_vec(), pos: 0, symbolize: opt_bool(c, sl.get(1), "symbolize_names")?, allow_nan: bang || opt_bool(c, sl.get(1), "allow_nan")?, freeze: opt_bool(c, sl.get(1), "freeze")?,
        max_nesting: match opt(c, sl.get(1), "max_nesting")? { Some(m) if m.is_fixnum() => m.as_fix().max(0) as usize, _ => 0 }, depth: 0,
        trailing_comma: opt_bool(c, sl.get(1), "allow_trailing_comma")?, comments: opt_bool(c, sl.get(1), "allow_comments")?, dup_key: opt(c, sl.get(1), "allow_duplicate_key")?.map(|v| v.truthy()).unwrap_or(false), obj_class: sl.slot(3), ary_class: sl.slot(4), on_load: sl.slot(2), decimal: None, decimal_recv: sl.slot(5) };
    if let Some(pr) = opt(c, sl.get(1), "on_load")? { p.on_load.set(pr); }
    if let Some(k) = opt(c, sl.get(1), "decimal_class")? { p.decimal_recv.set(k); p.decimal = decimal_class(c, p.decimal_recv)?; }
    if let Some(k) = opt(c, sl.get(1), "object_class")? { if k != NIL && k != c.vm().c_hash.get() { p.obj_class.set(k); } }
    if let Some(k) = opt(c, sl.get(1), "array_class")? { if k != NIL && k != c.vm().c_array.get() { p.ary_class.set(k); } }
    let v = p.value(c)?;
    p.ws();
    if p.pos < p.src.len() { return p.fail(c, &format!("unexpected token at end of stream '{}'", p.frag(p.pos)), p.pos); }
    Ok(v)
    })
}
cfa!(j_parse, |c, a, _b| { a.check_argc(c, 1, 2)?; parse_with(c, a.arg(0).v(c), opt_arg(c, a, 1), false) });
cfa!(j_parse_bang, |c, a, _b| { a.check_argc(c, 1, 2)?; parse_with(c, a.arg(0).v(c), opt_arg(c, a, 1), true) });
cfa!(j_load, |c, a, _b| {
    let n = a.len();
    let has_kw = n > 1 && is_hash(a.arg(n - 1).v(c));
    let npos = if has_kw { n - 1 } else { n };
    let blank_ok = if has_kw { hash_get_opt(c, a.arg(n - 1).v(c), sym_value("allow_blank"))?.map_or(true, |v| v.truthy()) } else { true };
    // slot 0 the source (replaced by its String / read result), slot 1 the options Hash
    c.park(2, |c, p| {
        p.set(0, a.arg(0).v(c));
        if p.get(0) == NIL && blank_ok { return Ok(NIL); }
        if !is_string(p.get(0)) {
            if respond_to(c, p.get(0), intern(b"to_str"), true) { let s = expect_str(c, p.get(0))?; p.set(0, s); }
            else if respond_to(c, p.get(0), intern(b"to_io"), true) { let io = funcall(c, p.get(0), intern(b"to_io"), &[], std::ptr::null())?; let s = funcall(c, io, intern(b"read"), &[], std::ptr::null())?; p.set(0, s); }
            else { let s = funcall(c, p.get(0), intern(b"read"), &[], std::ptr::null())?; p.set(0, s); }
        }
        // json 3: only an empty source is blank (whitespace is a parse error)
        if blank_ok && is_string(p.get(0)) && c.str_len(p.get(0)) == 0 { return Ok(NIL); }
        p.set(1, c.hash_new());
        hash_set(c, p.get(1), sym_value("allow_nan"), TRUE)?;
        if npos > 1 && a.arg(1).v(c) != NIL { hash_set(c, p.get(1), sym_value("on_load"), a.arg(1).v(c))?; }
        if has_kw { merge_into(c, p.get(1), a.arg(n - 1).v(c))?; }
        parse_with(c, p.get(0), p.get(1), false)
    })
});
cfa!(j_load_file, |c, a, _b| {
    let s = funcall(c, c.vm().c_file.get(), intern(b"read"), &[a.arg(0).v(c)], std::ptr::null())?;
    parse_with(c, s, opt_arg(c, a, 1), false)
});
// JSON::Coder: options plus a callback for values JSON has no notation for
cfa!(coder_initialize, |c, a, b| {
    // slot 0 the options Hash, held across the Proc's allocation
    c.park(1, |c, p| {
        p.set(0, opt_arg(c, a, 0));
        if p.get(0) == NIL { p.set(0, c.hash_new()); }
        ivar_set_raw(c, a.recv().v(c), intern(b"@opts"), p.get(0));
        let pr = if b.is_null() { NIL } else { block_to_proc(c, b)? };
        ivar_set_raw(c, a.recv().v(c), intern(b"@proc"), pr);
        Ok(NIL)
    })
});
cfa!(coder_dump, |c, a, _b| {
    // slot 1 the options, 2 / 3 / 4 the Gen's State, options Hash and coder
    c.park(5, |c, p| {
        p.set(1, ivar_get(c, a.recv().v(c), intern(b"@opts")));
        let mut g = gen_from(c, p.slot(1), p.slot(2), p.slot(3), p.slot(4))?;
        g.coder.set(ivar_get(c, a.recv().v(c), intern(b"@proc"))); g.strict = true;
        if g.opts.get() == NIL || opt(c, g.opts.get(), "max_nesting")?.is_none() { g.max_nesting = 100; }
        g.value(c, a.arg(0).v(c))?;
        let out = c.str_from_vec(std::mem::take(&mut g.out));
        match a.get(1) { Some(io) if io.v(c) != NIL => { funcall(c, io.v(c), intern(b"write"), &[out], std::ptr::null())?; Ok(io.v(c)) } _ => Ok(out) }
    })
});
cfa!(coder_load, |c, a, _b| { parse_with(c, a.arg(0).v(c), ivar_get(c, a.recv().v(c), intern(b"@opts")), false) });
cfa!(j_aref, |c, a, b| { if is_string(a.arg(0).v(c)) { j_parse(c, a.recv().v(c), &a.vals(c), b) } else { j_generate(c, a.recv().v(c), &a.vals(c), b) } });
cfa!(k_j, |c, a, _b| {
    for i in 0..a.len() { let s = generate_with(c, a.arg(i).v(c), NIL)?; let mut b = c.str_bytes(s).to_vec(); b.push(b'\n'); stdout_write(c, &b)?; }
    Ok(NIL)
});
cfa!(k_jj, |c, a, _b| {
    for i in 0..a.len() { let o = pretty_opts(c, NIL)?; let s = generate_with(c, a.arg(i).v(c), o)?; let mut b = c.str_bytes(s).to_vec(); b.push(b'\n'); stdout_write(c, &b)?; }
    Ok(NIL)
});

pub fn init(c: &mut Ctx) {
    if M_JSON.get(c) != NIL { return; }
    cfa_pairs!(st_generate, st_get, st_set, st_aref, st_to_h, coder_load, j_aref, j_generate, j_pretty_generate, j_dump, o_to_json, st_initialize, j_parse, j_parse_bang, j_load, j_load_file, coder_initialize, coder_dump, k_j, k_jj);
    let (c_standard_error, c_object, m_kernel) = (c.vm().c_standard_error.get(), c.vm().c_object.get(), c.vm().m_kernel.get());
    let m = define_module(c, "JSON");
    M_JSON.set(c, m);
    let base = define_class_under(c, m, "JSONError", c_standard_error);
    let pe = define_class_under(c, m, "ParserError", base);
    define_class_under(c, m, "NestingError", pe);
    let ge = define_class_under(c, m, "GeneratorError", base);
    define_method_me(c, ge, intern(b"invalid_object"), new_me(intern(b"invalid_object"), ge, VISI_PUBLIC, MKind::AttrReader(intern(b"@invalid_object"))));
    const_set(c, m, intern(b"UnparserError"), ge);
    let ver = c.str_new_frozen(b"3.1.0");
    const_set(c, m, intern(b"VERSION"), ver);
    const_set(c, m, intern(b"JSON_LOADED"), TRUE);
    let mf = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_module_function(c, m, n, f, a);
    mf(c, "generate", j_generate, -1); mf(c, "unparse", j_generate, -1); mf(c, "fast_generate", j_generate, -1); mf(c, "pretty_generate", j_pretty_generate, -1);
    mf(c, "pretty_unparse", j_pretty_generate, -1); mf(c, "dump", j_dump, -1); mf(c, "parse", j_parse, -1); mf(c, "parse!", j_parse_bang, -1); mf(c, "load", j_load, -1);
    mf(c, "unsafe_load", j_load, -1); mf(c, "restore", j_load, -1); mf(c, "load_file", j_load_file, -1); mf(c, "load_file!", j_load_file, -1);
    define_singleton_cfunc(c, m, "[]", j_aref, -1);
    let st = define_class_under(c, m, "State", c_object);
    C_STATE.set(c, st);
    define_private_cfunc(c, st, "initialize", st_initialize, -1);
    define_cfunc(c, st, "generate", st_generate, -1); define_cfunc(c, st, "[]", st_aref, 1); define_cfunc(c, st, "to_h", st_to_h, 0); define_cfunc(c, st, "to_hash", st_to_h, 0);
    for n in ["indent", "space", "space_before", "object_nl", "array_nl", "max_nesting", "depth", "allow_nan?", "ascii_only?", "script_safe?", "strict?"] { define_cfunc(c, st, n, st_get, 0); }
    for n in ["indent=", "space=", "space_before=", "object_nl=", "array_nl=", "max_nesting=", "depth=", "allow_nan=", "ascii_only=", "script_safe=", "strict="] { define_cfunc(c, st, n, st_set, 1); }
    let cd = define_class_under(c, m, "Coder", c_object);
    define_private_cfunc(c, cd, "initialize", coder_initialize, -1);
    define_cfunc(c, cd, "dump", coder_dump, -1); define_cfunc(c, cd, "generate", coder_dump, -1); define_cfunc(c, cd, "load", coder_load, 1); define_cfunc(c, cd, "parse", coder_load, 1);
    let ext = define_module_under(c, m, "Ext");
    let gen = define_module_under(c, ext, "Generator");
    const_set(c, gen, intern(b"State"), st);
    define_cfunc(c, c_object, "to_json", o_to_json, -1);
    define_module_function(c, m_kernel, "j", k_j, -1);
    define_module_function(c, m_kernel, "jj", k_jj, -1);
    define_module_function(c, m_kernel, "JSON", j_aref, -1);
    let _ = num_to_long;
}
