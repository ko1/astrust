// json/ext/generator: the json gem's ext/json/ext/generator/generator.c, natively
// (JSON::Ext::Generator::State and, for json 2.x, the GeneratorMethods modules).
// 2.x keeps the nesting depth in the State itself; 3.x in the generation and copies it to a
// temporary State only around `to_json` calls.
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::builtins::json_fpconv::dtoa;
use crate::builtins::json_parser::{class_under, json_version, unknown_keywords, unknown_push};
use crate::builtins::kernel::*;
use crate::builtins::marshal::each_pair;
use crate::hash::*;
use crate::heap::{is_heap_float, obj_klass, Global};
use crate::string::*;
use crate::symbol::{intern, s};
use crate::array::*;
use crate::value::*;
use crate::vm::*;
use crate::cfa;
use crate::args::Rooted;

static M_JSON: Global = Global::new();
static C_STATE: Global = Global::new();
static C_FRAGMENT: Global = Global::new();
static E_GENERATOR: Global = Global::new();
static E_NESTING: Global = Global::new();
static M_STRING_EXTEND: Global = Global::new();
static P_SORT_KEYS: Global = Global::new();
static P_RFC_NUMBER: Global = Global::new();
static P_RFC_SORT: Global = Global::new();

fn v2(c: &Ctx) -> bool { json_version(c) < 30000 }
/// rb_warn: "file:line: warning: msg" at the Ruby caller, unless $VERBOSE is nil.
fn rb_warn(c: &mut Ctx, msg: &str) -> Result<(), Esc> {
    if c.vm().verbose.get() == NIL { return Ok(()); }
    let loc = backtrace_lines(c, 0).first().map(|l| l.split(":in ").next().unwrap_or("").to_string()).unwrap_or_default();
    warning_write(c, format!("{}: warning: {}\n", loc, msg).as_bytes())
}

#[derive(Clone, Copy)]
struct Cfg {
    indent: Value, space: Value, space_before: Value, object_nl: Value, array_nl: Value, as_json: Value, sort_keys: Value,
    max_nesting: i64, depth: i64, buffer_initial_length: i64,
    allow_duplicate_key: Option<bool>, allow_nan: bool, ascii_only: bool, script_safe: bool, strict: bool, rfc8785: bool,
}
impl Cfg {
    fn new() -> Cfg {
        Cfg { indent: NIL, space: NIL, space_before: NIL, object_nl: NIL, array_nl: NIL, as_json: FALSE, sort_keys: FALSE,
              max_nesting: 100, depth: 0, buffer_initial_length: 1024, allow_duplicate_key: None, allow_nan: false,
              ascii_only: false, script_safe: false, strict: false, rfc8785: false }
    }
}

pub struct PState { s: Cfg }
impl RData for PState {
    fn visit(&mut self, m: &mut crate::gc::Visitor) {
        let s = &mut self.s;
        for v in [&mut s.indent, &mut s.space, &mut s.space_before, &mut s.object_nl, &mut s.array_nl, &mut s.as_json, &mut s.sort_keys] { m.visit(v); }
    }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
fn cfg_of(c: &Ctx, v: Value) -> Cfg { c.data::<PState>(v).expect("a JSON::State").s }
fn cfg_ref(c: &Ctx, v: Value) -> &Cfg { &c.data::<PState>(v).expect("a JSON::State").s }
fn cfg_mut(c: &mut Ctx, v: Value) -> &mut Cfg { &mut c.data_mut::<PState>(v).expect("a JSON::State").s }
fn is_state(c: &Ctx, v: Value) -> bool { c.data::<PState>(v).is_some() }
fn new_state(c: &mut Ctx, s: Cfg) -> Value { let k = C_STATE.get(c); c.alloc(k, Body::Data(Box::new(PState { s }))) }

fn gen_error(c: &mut Ctx, invalid: Value, msg: &[u8]) -> Esc {
    let k = E_GENERATOR.get(c);
    // invalid parked across the allocations and Ruby code of building the exception (error path)
    c.park_low(1, |c, p| {
        p.set(0, invalid);
        let m = c.str_new(msg);
        match funcall(c, k, intern(b"new"), &[m], std::ptr::null()) {
            Ok(e) => { ivar_set_raw(c, e, intern(b"@invalid_object"), p.get(0)); raise_exc(c, e) }
            Err(e) => e,
        }
    })
}
fn nesting_error(c: &mut Ctx, msg: String) -> Esc { let k = E_NESTING.get(c); err::<()>(c, k, msg).unwrap_err() }

const CR_7BIT: u8 = 0;
const CR_VALID: u8 = 1;
const CR_BROKEN: u8 = 2;
fn coderange(c: &Ctx, v: Value) -> u8 {
    let (b, enc) = (c.str_bytes(v), c.str_enc(v));
    if crate::builtins::encoding::ascii_compat(enc) && is_ascii(b) { CR_7BIT }
    else if crate::builtins::encoding::is_valid(enc, b) { CR_VALID } else { CR_BROKEN }
}
fn valid_json_string(c: &Ctx, v: Value) -> bool {
    match coderange(c, v) { CR_7BIT => true, CR_VALID => { let e = c.str_enc(v); e == ENC_UTF8 || e == ENC_ASCII } _ => false }
}
fn to_s(c: &mut Ctx, v: Value) -> RV { let t = funcall(c, v, intern(b"to_s"), &[], std::ptr::null())?; expect_str(c, t) }
fn check_string(c: &mut Ctx, v: Value) -> RV {
    if is_string(v) { Ok(v) } else { type_err(c, format!("wrong argument type {} (expected String)", class_name_for_err(c, v))) }
}
/// str.encode(UTF-8); a StandardError becomes a GeneratorError with its message.
fn encode_utf8(c: &mut Ctx, v: Value) -> RV {
    // 0 the string, 1 the exception: both are used after Ruby code ran
    c.park(2, |c, p| {
        p.set(0, v);
        let u = crate::builtins::misc::encoding_value(c, ENC_UTF8)?;
        match funcall(c, p.get(0), intern(b"encode"), &[u], std::ptr::null()) {
            Ok(r) => Ok(r),
            Err(e) => {
                if c.esc != EscKind::Raise || !is_kind_of(c, c.esc_val, c.vm().c_standard_error.get()) { return Err(e); }
                p.set(1, c.esc_val);
                c.esc = EscKind::None; c.esc_val = NIL;
                let m = funcall(c, p.get(1), intern(b"message"), &[], std::ptr::null())?;
                let mb = c.str_bytes(m).to_vec();
                Err(gen_error(c, p.get(0), &mb))
            }
        }
    })
}

// ---- the output buffer --------------------------------------------------------------------------

// `io` is only NIL or not (the target itself lives in the slot `ios`: a Value kept here would go stale)
struct Out<'a> { b: Vec<u8>, io: Value, ios: &'a crate::slots::Slot, capa: usize, init: usize, v2: bool }
impl<'a> Out<'a> {
    fn new(ios: &'a crate::slots::Slot, init: i64, v2: bool) -> Out<'a> {
        let io = ios.get();
        let init = if init > 0 { init as usize } else if io != NIL { 16383 } else { 1024 };
        Out { b: Vec::with_capacity(if io != NIL { 0 } else { init.min(1 << 20) }), io, ios, capa: if io != NIL && v2 { 512 } else { 0 }, init, v2 }
    }
    /// fbuffer_inc_capa for an IO target: write out what is buffered when `n` more do not fit.
    fn reserve(&mut self, c: &mut Ctx, n: usize) -> Result<(), Esc> {
        if self.io == NIL || n <= self.capa.saturating_sub(self.b.len()) { return Ok(()); }
        if self.v2 {
            if self.capa < 16383 { self.capa = 16383; } else { self.flush(c)?; }
            if n < self.capa { return Ok(()); }
        } else if self.capa != 0 {
            self.flush(c)?;
            if n < self.capa { return Ok(()); }
        }
        let mut nc = if self.capa != 0 { self.capa } else { self.init };
        while nc < n + self.b.len() { nc *= 2; }
        self.capa = self.capa.max(nc);
        Ok(())
    }
    fn flush(&mut self, c: &mut Ctx) -> Result<(), Esc> {
        let s = c.str_from_vec(std::mem::take(&mut self.b));
        funcall(c, self.ios.get(), intern(b"write"), &[s], std::ptr::null())?;
        Ok(())
    }
    #[inline]
    fn put(&mut self, c: &mut Ctx, x: &[u8]) -> Result<(), Esc> {
        if x.is_empty() { return Ok(()); }
        if self.io != NIL { self.reserve(c, x.len())?; }
        self.b.extend_from_slice(x);
        Ok(())
    }
    #[inline]
    fn ch(&mut self, c: &mut Ctx, x: u8) -> Result<(), Esc> {
        if self.io != NIL { self.reserve(c, 1)?; }
        self.b.push(x);
        Ok(())
    }
    fn str(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        if self.io == NIL { self.b.extend_from_slice(c.str_bytes(v)); return Ok(()); }
        let x = c.str_bytes(v).to_vec();
        self.put(c, &x)
    }
    fn repeat(&mut self, c: &mut Ctx, v: Value, n: i64) -> Result<(), Esc> {
        if n <= 0 { return Ok(()); }
        let x = c.str_bytes(v).to_vec();
        if self.io != NIL { self.reserve(c, x.len() * n as usize)?; }
        for _ in 0..n { self.b.extend_from_slice(&x); }
        Ok(())
    }
}

// ---- string escaping ----------------------------------------------------------------------------

const HEX: &[u8; 16] = b"0123456789abcdef";
fn esc1(o: &mut Vec<u8>, ch: u8) {
    match ch {
        b'"' => o.extend_from_slice(b"\\\""), b'\\' => o.extend_from_slice(b"\\\\"), b'/' => o.extend_from_slice(b"\\/"),
        8 => o.extend_from_slice(b"\\b"), 12 => o.extend_from_slice(b"\\f"), b'\n' => o.extend_from_slice(b"\\n"),
        b'\r' => o.extend_from_slice(b"\\r"), b'\t' => o.extend_from_slice(b"\\t"),
        _ => o.extend_from_slice(&[b'\\', b'u', b'0', b'0', HEX[(ch >> 4) as usize], HEX[(ch & 0xf) as usize]]),
    }
}
fn u_esc(o: &mut Vec<u8>, w: u32) { o.extend_from_slice(&[b'\\', b'u', HEX[(w >> 12) as usize & 0xf], HEX[(w >> 8) as usize & 0xf], HEX[(w >> 4) as usize & 0xf], HEX[w as usize & 0xf]]); }
/// The escaped body of a string whose bytes are valid (convert_UTF8_to_*_JSON).
/// unsafe_html_tag_p: `<!--`, `<script` or `</script` (the 0x20-or compare of the C code, byte for byte).
fn unsafe_html_tag(t: &[u8]) -> bool {
    if t.len() < 4 { return false; }
    if &t[..4] == b"<!--" { return true; }
    if t.len() < 7 { return false; }
    let mut ch = [0u8; 8];
    ch[..t.len().min(8)].copy_from_slice(&t[..t.len().min(8)]);
    for x in ch.iter_mut() { *x |= 0x20; }
    if t.len() >= 8 && &ch == b"</script" { return true; }
    ch[7] = 0;
    &ch == b"<script\0"
}
/// script_safe's extra escapes: json 3 only the `<` of an html tag, json 2 `/` (and U+2028 / U+2029 below).
fn script_hit(ch: u8, tail: &[u8], v2: bool) -> bool { if v2 { ch == b'/' } else { ch == b'<' && unsafe_html_tag(tail) } }
fn escape_into(o: &mut Vec<u8>, b: &[u8], ascii_only: bool, script_safe: bool, v2: bool) {
    let mut i = 0;
    let mut run = 0;
    while i < b.len() {
        let ch = b[i];
        if ch >= 0x20 && ch != b'"' && ch != b'\\' && ch < 0x80 && !(script_safe && script_hit(ch, &b[i..], v2)) { i += 1; continue; }
        if ch == b'<' { o.extend_from_slice(&b[run..i]); o.extend_from_slice(b"\\u003c"); i += 1; run = i; continue; }
        if ch < 0x80 { o.extend_from_slice(&b[run..i]); esc1(o, ch); i += 1; run = i; continue; }
        let len = match ch { 0xc0..=0xdf => 2, 0xe0..=0xef => 3, 0xf0..=0xf7 => 4, _ => 1 }.min(b.len() - i);
        if ascii_only {
            o.extend_from_slice(&b[run..i]);
            let mut w = match len { 2 => (ch & 0x1f) as u32, 3 => (ch & 0x0f) as u32, 4 => (ch & 0x07) as u32, _ => 0 };
            for k in 1..len { w = (w << 6) | (b[i + k] & 0x3f) as u32; }
            if w <= 0xffff { u_esc(o, w); } else { let w = w - 0x10000; u_esc(o, 0xd800 + (w >> 10)); u_esc(o, 0xdc00 + (w & 0x3ff)); }
            i += len; run = i; continue;
        }
        if script_safe && v2 && ch == 0xe2 && len == 3 && b[i + 1] == 0x80 && (b[i + 2] >> 1) == 0x54 {
            o.extend_from_slice(&b[run..i]);
            o.extend_from_slice(if b[i + 2] & 1 != 0 { b"\\u2029" } else { b"\\u2028" });
            i += 3; run = i; continue;
        }
        i += len;
    }
    o.extend_from_slice(&b[run..]);
}

/// The appends of convert_UTF8_to_*_JSON, for an IO target (where each growth may flush).
enum Op { Put(Vec<u8>), Reserve(usize), Add(Vec<u8>) }
fn needs_basic(ch: u8) -> bool { ch < 0x20 || ch == b'"' || ch == b'\\' }
/// The escape of the one character at b[i..i + len] (a hit of the searches), with the string's tail for `<`.
fn escape_char(o: &mut Vec<u8>, b: &[u8], i: usize, len: usize, ascii_only: bool, script_safe: bool, v2: bool) {
    if b[i] == b'<' { o.extend_from_slice(b"\\u003c"); } else { escape_into(o, &b[i..i + len], ascii_only, script_safe, v2); }
}
fn escape_ops(b: &[u8], ascii_only: bool, script_safe: bool, v2: bool) -> Vec<Op> {
    let mut ops = vec![];
    let n = b.len();
    let esc = |i: usize, len: usize| { let mut o = vec![]; escape_char(&mut o, b, i, len, ascii_only, script_safe, v2); o };
    if ascii_only || script_safe {
        // the scalar searches: a run, then each escaped character
        let (mut i, mut run) = (0, 0);
        while i < n {
            let ch = b[i];
            let len = match ch { 0xc0..=0xdf => 2, 0xe0..=0xef => 3, 0xf0..=0xf7 => 4, _ => 1 }.min(n - i);
            let hit = if ch < 0x80 { needs_basic(ch) || (script_safe && script_hit(ch, &b[i..], v2)) }
                else if ascii_only { true } else { script_safe && v2 && len == 3 && ch == 0xe2 && b[i + 1] == 0x80 && (b[i + 2] >> 1) == 0x54 };
            if hit {
                if i > run { ops.push(Op::Put(b[run..i].to_vec())); }
                ops.push(Op::Put(esc(i, len)));
                i += len; run = i;
            } else { i += len; }
        }
        if n > run { ops.push(Op::Put(b[run..n].to_vec())); }
        return ops;
    }
    // search_escape_basic_sse2: 16-byte chunks, the tail copied ahead when 4 or more bytes remain
    let mask_of = |from: usize| -> u32 { let mut m = 0; for k in 0..16 { let ch = if from + k < n { b[from + k] } else { b' ' }; if needs_basic(ch) { m |= 1 << k; } } m };
    let (mut ptr, mut cursor, mut has, mut mask, mut base) = (0usize, 0usize, false, 0u32, 0usize);
    macro_rules! flush { () => { if ptr > cursor { ops.push(Op::Put(b[cursor..ptr].to_vec())); cursor = ptr; } } }
    loop {
        let found = 'search: {
            if has {
                if mask > 0 { ptr = base + mask.trailing_zeros() as usize; mask &= mask - 1; flush!(); break 'search true; }
                has = false;
                ptr = if base + 16 >= n { n } else { base + 16 };
            }
            while ptr + 16 <= n {
                let m = mask_of(ptr);
                if m != 0 { mask = m; has = true; base = ptr; ptr = base + mask.trailing_zeros() as usize; mask &= mask - 1; flush!(); break 'search true; }
                ptr += 16;
            }
            let rem = n - ptr;
            if rem >= if v2 { 6 } else { 4 } {
                flush!();
                ops.push(Op::Reserve(16));
                let m = mask_of(ptr);
                if m == 0 { ops.push(Op::Add(b[ptr..n].to_vec())); ptr = n; cursor = n; break 'search false; }
                has = true; mask = m; base = ptr;
                ptr = base + mask.trailing_zeros() as usize; mask &= mask - 1; flush!();
                break 'search true;
            }
            while ptr < n { if needs_basic(b[ptr]) { flush!(); break 'search true; } ptr += 1; }
            flush!();
            false
        };
        if !found { break; }
        ops.push(Op::Put(esc(ptr, 1)));
        ptr += 1; cursor = ptr;
    }
    let _ = cursor;
    ops
}

// ---- generation -------------------------------------------------------------------------------

// `cs` holds the configuration object: its Values are the ones the collector keeps current (the Values in `s` are never read,
// only its scalar fields); `vs` the State handed to to_json (NIL until the first call; in 2.x it is the caller's State).
struct G<'a> { out: Out<'a>, s: Cfg, cs: &'a crate::slots::Slot, vs: &'a crate::slots::Slot, depth: i64, v2: bool }

impl G<'_> {
    /// The configuration as it is now: its Values are good until the next collection point.  No configuration object
    /// (cs nil: no options, so no Value in `s` is a heap object) reads `s`.
    #[inline(always)]
    fn cv<'a>(&'a self, c: &'a Ctx) -> &'a Cfg { let v = self.cs.get(); if !crate::gc::PRECISE || v == NIL { &self.s } else { cfg_ref(c, v) } }
    fn call_as_json(&self, c: &mut Ctx, ob: Value, is_key: bool) -> RV {
        let aj = self.cv(c).as_json;
        if self.v2 { call_proc(c, aj, &[ob], std::ptr::null()) } else { call_proc(c, aj, &[ob, Value::bool(is_key)], std::ptr::null()) }
    }
    fn increase_depth(&mut self, c: &mut Ctx) -> Result<(), Esc> {
        // the C generator recurses on the machine stack too; deep input is a SystemStackError
        stack_check(c, 16)?;
        if self.v2 {
            self.depth += 1;
            if self.s.max_nesting != 0 && self.depth > self.s.max_nesting { self.depth -= 1; return Err(nesting_error(c, format!("nesting of {} is too deep", self.depth))); }
            return Ok(());
        }
        if self.s.max_nesting != 0 && self.depth >= self.s.max_nesting {
            return Err(nesting_error(c, format!("nesting of {} is too deep. Did you try to serialize objects with circular references?", self.depth + 1)));
        }
        self.depth += 1;
        Ok(())
    }
    /// ob.to_json(state) with a State that carries the current depth.
    fn call_to_json(&mut self, c: &mut Ctx, ob: Value) -> RV {
        // the object in a slot: the State is allocated and to_json runs Ruby code
        crate::gc::result_slot(c, |c, p| {
            p.set(ob);
            // to_json may reconfigure the State: the Values come back through a configuration object
            if crate::gc::PRECISE && self.cs.get() == NIL { let st = new_state(c, self.s); self.cs.set(st); }
            if self.vs.get() == NIL { let s = *self.cv(c); let st = new_state(c, s); self.vs.set(st); }
            cfg_mut(c, self.vs.get()).depth = self.depth;
            let r = funcall(c, crate::gc::kept(p, ob), intern(b"to_json"), &[self.vs.get()], std::ptr::null());
            // the callee may reconfigure the State; generation goes on with it
            let d = self.depth;
            let n = cfg_of(c, self.vs.get());
            self.s = n;
            if self.cs.get() != NIL { *cfg_mut(c, self.cs.get()) = n; }
            if self.v2 { self.depth = self.s.depth; } else { self.depth = d; }
            r
        })
    }
    fn fallback(&mut self, c: &mut Ctx, ob: Value) -> Result<(), Esc> {
        // ob in a slot: respond_to? may run Ruby code before it is read again
        c.park(1, |c, p| { p.set(0, ob); self.fallback_in(c, p.slot(0)) })
    }
    fn fallback_in(&mut self, c: &mut Ctx, os: &crate::slots::Slot) -> Result<(), Esc> {
        if respond_to(c, os.get(), intern(b"to_json"), false) {
            let t = self.call_to_json(c, os.get())?;
            let t = check_string(c, t)?;
            return self.out.str(c, t);
        }
        let t = funcall(c, os.get(), intern(b"to_s"), &[], std::ptr::null())?;
        let t = if self.v2 { check_string(c, t)? } else { expect_str(c, t)? };
        self.string(c, t)
    }
    /// generate_json_string (2.x: binary as UTF-8, other encodings converted).
    fn string(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        let v = if self.v2 { self.ensure_valid_v2(c, v)? } else { self.ensure_valid(c, v, false, false)? };
        self.raw_string(c, v)
    }
    fn ensure_valid_v2(&mut self, c: &mut Ctx, v: Value) -> RV {
        let enc = c.str_enc(v);
        if enc == ENC_UTF8 || enc == ENC_ASCII { return Ok(v); }
        if enc == ENC_BINARY { return self.binary_v2(c, v); }
        encode_utf8(c, v)
    }
    // 0 the String, 1 its UTF-8 copy: the copy allocates, the warning may run Ruby code
    fn binary_v2(&mut self, c: &mut Ctx, v: Value) -> RV {
        c.park(2, |c, p| {
            p.set(0, v);
            let u = c.str_copy_enc(p.get(0), ENC_UTF8);
            p.set(1, u);
            match coderange(c, p.get(1)) {
                CR_7BIT => Ok(p.get(1)),
                CR_VALID => {
                    rb_warn(c, "JSON.generate: UTF-8 string passed as BINARY, this will raise an encoding error in json 3.0")?;
                    Ok(p.get(1))
                }
                _ => encode_utf8(c, p.get(0)),
            }
        })
    }
    fn ensure_valid(&mut self, c: &mut Ctx, v: Value, as_json_called: bool, is_key: bool) -> RV {
        if valid_json_string(c, v) { return Ok(v); }
        // v in a slot: as_json and the encoding run Ruby code, and v is read after them
        c.park(1, |c, p| { p.set(0, v); self.ensure_invalid(c, p.slot(0), as_json_called, is_key) })
    }
    fn ensure_invalid(&mut self, c: &mut Ctx, vs: &crate::slots::Slot, as_json_called: bool, is_key: bool) -> RV {
        if !as_json_called && self.s.strict && self.cv(c).as_json.truthy() {
            let r = self.call_as_json(c, vs.get(), false)?;
            if r != vs.get() {
                if is_string(r) {
                    if !valid_json_string(c, r) { return Err(gen_error(c, vs.get(), b"source sequence is illegal/malformed utf-8")); }
                } else if is_key {
                    let m = format!("{} not allowed as object key in JSON", class_path(c, class_of(r)));
                    return Err(gen_error(c, r, m.as_bytes()));
                }
                return Ok(r);
            }
        }
        let r = encode_utf8(c, vs.get())?;
        let r = check_string(c, r)?;
        if !valid_json_string(c, r) { return Err(gen_error(c, r, b"source sequence is illegal/malformed utf-8")); }
        Ok(r)
    }
    fn raw_string(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        if coderange(c, v) == CR_BROKEN { return Err(gen_error(c, v, b"source sequence is illegal/malformed utf-8")); }
        let (ao, ss) = (self.s.ascii_only, self.s.script_safe);
        if self.out.io == NIL {
            self.out.b.push(b'"');
            let b = c.str_bytes(v);
            escape_into(&mut self.out.b, b, ao, ss, self.v2);
            self.out.b.push(b'"');
            return Ok(());
        }
        // an IO target sees the buffer flushed where the C escaper grows it
        let ops = escape_ops(c.str_bytes(v), ao, ss, self.v2);
        self.out.ch(c, b'"')?;
        for op in ops {
            match op {
                Op::Put(x) => self.out.put(c, &x)?,
                Op::Reserve(n) => self.out.reserve(c, n)?,
                Op::Add(x) => self.out.b.extend_from_slice(&x),
            }
        }
        self.out.ch(c, b'"')
    }
    fn float(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        let f = float_val(v);
        if !f.is_finite() {
            if !self.s.allow_nan {
                // v in a slot: as_json and to_s run Ruby code / allocate and gen_error takes it as it is now
                return c.park(1, |c, p| {
                    p.set(0, v);
                    if self.s.strict && self.cv(c).as_json.truthy() {
                        let r = self.call_as_json(c, p.get(0), false)?;
                        if r != p.get(0) {
                            self.increase_depth(c)?;
                            self.value(c, r, true)?;
                            self.depth -= 1;
                            return Ok(());
                        }
                    }
                    let t = to_s(c, p.get(0))?;
                    let mut m = c.str_bytes(t).to_vec();
                    m.extend_from_slice(b" not allowed in JSON");
                    Err(gen_error(c, p.get(0), &m))
                });
            }
            let t = to_s(c, v)?;
            return self.out.str(c, t);
        }
        if self.s.rfc8785 { return self.rfc_number(c, v); }
        let mut t = Vec::with_capacity(32);
        dtoa(f, &mut t, self.v2);
        if self.out.io != NIL { self.out.reserve(c, if self.v2 { 28 } else { 32 })?; }
        self.out.b.extend_from_slice(&t);
        Ok(())
    }
    fn rfc_number(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        let p = P_RFC_NUMBER.get(c);
        let t = call_proc(c, p, &[v], std::ptr::null())?;
        let t = check_string(c, t)?;
        self.out.str(c, t)
    }
    fn array(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        // the Array in a slot: every element's generation (and an IO flush) runs Ruby code / collects
        crate::gc::result_slot(c, |c, q| { q.set(v); self.array_in(c, q) })
    }
    fn array_in(&mut self, c: &mut Ctx, q: &crate::slots::Slot) -> Result<(), Esc> {
        self.increase_depth(c)?;
        if c.ary_len(q.get()) == 0 { self.out.put(c, b"[]")?; self.depth -= 1; return Ok(()); }
        self.out.ch(c, b'[')?;
        let n = self.cv(c).array_nl;
        if n != NIL { self.out.str(c, n)?; }
        let mut i = 0;
        while i < c.ary_len(q.get()) {
            if i > 0 { self.out.ch(c, b',')?; if self.cv(c).array_nl != NIL { let n = self.cv(c).array_nl; self.out.str(c, n)?; } }
            if self.cv(c).indent != NIL { let (ind, d) = (self.cv(c).indent, self.depth); self.out.repeat(c, ind, d)?; }
            let x = c.ary_get(q.get(), i);
            self.value(c, x, true)?;
            i += 1;
        }
        self.depth -= 1;
        if self.cv(c).array_nl != NIL {
            let n = self.cv(c).array_nl;
            self.out.str(c, n)?;
            if self.cv(c).indent != NIL { let (ind, d) = (self.cv(c).indent, self.depth); self.out.repeat(c, ind, d)?; }
        }
        self.out.ch(c, b']')
    }
    fn object(&mut self, c: &mut Ctx, v: Value) -> Result<(), Esc> {
        let mut h = v;
        if !self.v2 {
            if self.s.rfc8785 {
                let p = P_RFC_SORT.get(c);
                let aj = if self.s.strict { self.cv(c).as_json } else { NIL };
                h = call_proc(c, p, &[h, aj], std::ptr::null())?;
                if !is_hash(h) { return type_err(c, format!("wrong argument type {} (expected Hash)", class_name_for_err(c, h))); }
            } else if self.cv(c).sort_keys.truthy() {
                let p = self.cv(c).sort_keys;
                h = call_proc(c, p, &[h], std::ptr::null())?;
                if !is_hash(h) { return type_err(c, format!("wrong argument type {} (expected Hash)", class_name_for_err(c, h))); }
            }
        }
        // the Hash in a slot from here: the depth check and the output may run Ruby code (an IO flush)
        crate::gc::result_slot(c, |c, q| {
            q.set(h);
            self.increase_depth(c)?;
            if c.hash_len(q.get()) == 0 { self.out.put(c, b"{}")?; self.depth -= 1; return Ok(true); }
            self.out.ch(c, b'{')?;
            let mut first = true;
            let mut first_type = 0u8;
            let mut mixed = false;
            each_pair(c, q.get(), |c, k, x| { let h = q.get(); self.pair(c, h, k, x, &mut first, &mut first_type, &mut mixed) })?;
            Ok(false)
        }).and_then(|empty| if empty { Ok(()) } else { self.object_end(c) })
    }
    fn object_end(&mut self, c: &mut Ctx) -> Result<(), Esc> {
        self.depth -= 1;
        if self.cv(c).object_nl != NIL {
            let n = self.cv(c).object_nl;
            self.out.str(c, n)?;
            if self.cv(c).indent != NIL { let (ind, d) = (self.cv(c).indent, self.depth); self.out.repeat(c, ind, d)?; }
        }
        self.out.ch(c, b'}')
    }
    #[allow(clippy::too_many_arguments)]
    fn pair(&mut self, c: &mut Ctx, h: Value, key: Value, x: Value, first: &mut bool, first_type: &mut u8, mixed: &mut bool) -> Result<(), Esc> {
        // 0 the Hash, 1 the key, 2 the value: read from the park after every output step
        c.park(3, |c, q| { q.set(0, h); q.set(1, key); q.set(2, x); self.pair_in(c, q, first, first_type, mixed) })
    }
    fn pair_in(&mut self, c: &mut Ctx, q: crate::gc::Park<'_>, first: &mut bool, first_type: &mut u8, mixed: &mut bool) -> Result<(), Esc> {
        // key kinds as rb_type sees them: 1 String, 2 Symbol, 3 anything else
        let kind = |k: Value| if is_string(k) { 1u8 } else if k.is_sym() { 2 } else { 3 };
        let mut kt = kind(q.get(1));
        if *first { *first = false; *first_type = kt; } else { self.out.ch(c, b',')?; }
        if self.cv(c).object_nl != NIL { let n = self.cv(c).object_nl; self.out.str(c, n)?; }
        if self.cv(c).indent != NIL { let (ind, d) = (self.cv(c).indent, self.depth); self.out.repeat(c, ind, d)?; }
        let mut as_json_called = false;
        let key_s = loop {
            match kt {
                1 => {
                    if !self.v2 && *first_type != 1 { self.mixed_keys(c, q.get(0), mixed)?; }
                    break if real_class_of(c, q.get(1)) == c.vm().c_string.get() { q.get(1) } else { self.string_subclass_key(c, q.get(1))? };
                }
                2 => {
                    if !self.v2 && *first_type != 2 { self.mixed_keys(c, q.get(0), mixed)?; }
                    break c.str_new_enc(crate::symbol::sym_bytes(q.get(1).as_sym()), sym_enc(q.get(1)));
                }
                _ => {
                    if !self.v2 && self.s.strict {
                        if self.cv(c).as_json.truthy() && !as_json_called {
                            let nk = self.call_as_json(c, q.get(1), true)?; q.set(1, nk);
                            kt = kind(q.get(1));
                            as_json_called = true;
                            continue;
                        }
                        let m = format!("{} not allowed as object key in JSON", class_path(c, class_of(q.get(1))));
                        return Err(gen_error(c, q.get(1), m.as_bytes()));
                    }
                    let t = funcall(c, q.get(1), intern(b"to_s"), &[], std::ptr::null())?;
                    if !is_string(t) { return type_err(c, format!("can't convert {} into String ({}#to_s gives {})", class_path(c, real_class_of(c, q.get(1))), class_path(c, real_class_of(c, q.get(1))), class_path(c, real_class_of(c, t)))); }
                    break t;
                }
            }
        };
        if self.v2 {
            if real_class_of(c, key_s) == c.vm().c_string.get() { self.string(c, key_s)?; } else { self.value(c, key_s, true)?; }
        } else {
            let ks = self.ensure_valid(c, key_s, as_json_called, true)?;
            if is_string(ks) && real_class_of(c, ks) == c.vm().c_string.get() { self.raw_string(c, ks)?; } else { self.value(c, ks, true)?; }
        }
        if self.cv(c).space_before != NIL { let n = self.cv(c).space_before; self.out.str(c, n)?; }
        self.out.ch(c, b':')?;
        if self.cv(c).space != NIL { let n = self.cv(c).space; self.out.str(c, n)?; }
        self.value(c, q.get(2), true)
    }
    fn string_subclass_key(&mut self, c: &mut Ctx, key: Value) -> RV {
        let kc = crate::args::Fixed::class(real_class_of(c, key));   // classes never move
        let t = funcall(c, key, intern(b"to_s"), &[], std::ptr::null())?;
        if !is_string(t) {
            let tc = crate::args::Fixed::class(real_class_of(c, t));
            let n = class_path(c, kc.get());
            return type_err(c, format!("can't convert {} into String ({}#to_s gives {})", n, n, class_path(c, tc.get())));
        }
        Ok(t)
    }
    fn mixed_keys(&mut self, c: &mut Ctx, h: Value, mixed: &mut bool) -> Result<(), Esc> {
        if *mixed { return Ok(()); }
        *mixed = true;
        if self.s.allow_duplicate_key != Some(true) {
            let m = M_JSON.get(c);
            funcall(c, m, intern(b"on_mixed_keys_hash"), &[h], std::ptr::null())?;
        }
        Ok(())
    }
    /// generate_json (fallback) / generate_json_no_fallback.
    fn value(&mut self, c: &mut Ctx, ob: Value, fallback: bool) -> Result<(), Esc> {
        let mut r = self.step(c, ob, fallback, false)?;
        // `Again` hands the next object straight to the next step: nothing runs in between
        while let Step::Again(next, called) = r { r = self.step(c, next, fallback, called)?; }
        Ok(())
    }
    #[inline(always)]
    fn step(&mut self, c: &mut Ctx, ob: Value, fallback: bool, as_json_called: bool) -> Result<Step, Esc> {
        macro_rules! done { ($e:expr) => { return $e.map(|()| Step::Done) }; }
        if ob == NIL { done!(self.out.put(c, b"null")); }
        if ob == FALSE { done!(self.out.put(c, b"false")); }
        if ob == TRUE { done!(self.out.put(c, b"true")); }
        if ob.is_fixnum() {
            if self.s.rfc8785 && !self.v2 { done!(self.rfc_number(c, ob)); }
            let t = ob.as_fix().to_string();
            if self.out.io != NIL { self.out.reserve(c, 20)?; }
            self.out.b.extend_from_slice(t.as_bytes());
            return Ok(Step::Done);
        }
        if ob.is_flonum() { done!(self.float(c, ob)); }
        if ob.is_sym() {
            if self.s.strict {
                let s = c.str_new_enc(crate::symbol::sym_bytes(ob.as_sym()), sym_enc(ob));
                if self.v2 { done!(self.string(c, s)); }
                return Ok(Step::Again(s, as_json_called));
            }
            done!(self.fallback(c, ob));
        }
        if !ob.is_heap() { return self.general(c, ob, as_json_called); }
        let klass = real_class_of(c, ob);
        let exact = |k: Value| !fallback || klass == k;
        let vmr = c.vm();
        let (ch, ca, cs, cf) = (vmr.c_hash.get(), vmr.c_array.get(), vmr.c_string.get(), vmr.c_float.get());
        if is_bignum(ob) {
            if self.s.rfc8785 && !self.v2 { done!(self.rfc_number(c, ob)); }
            let t = funcall(c, ob, intern(b"to_s"), &[], std::ptr::null())?;
            let t = if self.v2 { t } else { expect_str(c, t)? };
            done!(self.out.str(c, t));
        }
        if is_hash(ob) && exact(ch) { done!(self.object(c, ob)); }
        if is_array(ob) && exact(ca) { done!(self.array(c, ob)); }
        if is_string(ob) && exact(cs) {
            if self.v2 { done!(self.string(c, ob)); }
            if valid_json_string(c, ob) { done!(self.raw_string(c, ob)); }
            if as_json_called { return Err(gen_error(c, ob, b"source sequence is illegal/malformed utf-8")); }
            return Ok(Step::Again(self.ensure_valid(c, ob, false, false)?, true));
        }
        if is_heap_float(ob) && exact(cf) { done!(self.float(c, ob)); }
        if klass == C_FRAGMENT.get(c) && C_FRAGMENT.get(c) != NIL {
            let f = ivar_get(c, ob, intern(b"json"));
            let f = check_string(c, f)?;
            done!(self.out.str(c, f));
        }
        self.general(c, ob, as_json_called)
    }
    /// The `general:` label: strict mode's as_json (the result is generated next), else to_json / to_s.
    fn general(&mut self, c: &mut Ctx, ob: Value, as_json_called: bool) -> Result<Step, Esc> {
        if self.s.strict {
            if self.cv(c).as_json.truthy() && !as_json_called { return Ok(Step::Again(self.call_as_json(c, ob, false)?, true)); }
            return self.not_allowed(c, ob);
        }
        self.fallback(c, ob)?;
        Ok(Step::Done)
    }
    #[cold]
    #[inline(never)]
    fn not_allowed(&mut self, c: &mut Ctx, ob: Value) -> Result<Step, Esc> {
        // ob parked: class_path allocates and the error reads it afterwards
        c.park(1, |c, p| {
            p.set(0, ob);
            let m = format!("{} not allowed in JSON", class_path(c, class_of(p.get(0))));
            Err(gen_error(c, p.get(0), m.as_bytes()))
        })
    }
}
fn sym_enc(_v: Value) -> u8 { ENC_UTF8 }

fn validate_rfc8785(c: &mut Ctx, s: &Cfg) -> Result<(), Esc> {
    if !s.rfc8785 { return Ok(()); }
    let opt = if s.indent != NIL { "indent" } else if s.space != NIL { "space" } else if s.space_before != NIL { "space_before" }
        else if s.object_nl != NIL { "object_nl" } else if s.array_nl != NIL { "array_nl" } else if s.ascii_only { "ascii_only" }
        else if s.script_safe { "script_safe" } else if s.allow_nan { "allow_nan" } else { return Ok(()) };
    arg_err(c, format!("{} cannot be used with rfc8785", opt))
}

/// What to generate at the top: a value as `generate` does, or one known kind (2.x to_json).
#[derive(Clone, Copy, PartialEq)]
// one step of generate_json: done, or the object to generate next (strict mode's conversions)
enum Step { Done, Again(Value, bool) }   // wb-audit: a return value handed straight to the next step
enum Top { Value, NoFallback, Object, Array, Integer, Float, String }

fn run(c: &mut Ctx, g: &mut G<'_>, ob: Value, top: Top) -> Result<(), Esc> {
    if !g.v2 { let s = g.s; validate_rfc8785(c, &s)?; }
    match top {
        Top::Value => g.value(c, ob, true),
        Top::NoFallback => g.value(c, ob, false),
        Top::Object => g.object(c, ob),
        Top::Array => g.array(c, ob),
        Top::Integer => g.value(c, ob, false),
        Top::Float => g.float(c, ob),
        Top::String => g.string(c, ob),
    }
}
fn finish(c: &mut Ctx, g: &mut G<'_>) -> RV {
    if g.out.io != NIL {
        g.out.flush(c)?;
        funcall(c, g.out.ios.get(), intern(b"flush"), &[], std::ptr::null())?;
        return Ok(g.out.ios.get());
    }
    Ok(c.str_from_vec(std::mem::take(&mut g.out.b)))
}

/// cState_partial_generate: generate with State `st`.
fn partial_generate(c: &mut Ctx, st: Value, ob: Value, top: Top, io: Value) -> RV {
    // parked: 0 the object, 1 the output target, 2 the configuration object, 3 the State for to_json (nil: made on demand), 4 `st`
    with5(c, |c, p| {
        p[0].set(ob); p[1].set(io); p[3].set(NIL); p[4].set(st);
        let s = cfg_of(c, st);
        let two = v2(c);
        // 2.x reads the State itself; 1.x a private copy that to_json cannot change under us (only a moving collector needs the copy: G::cv)
        if two { p[2].set(st); p[3].set(st); } else if crate::gc::PRECISE { let cs = new_state(c, s); p[2].set(cs); }
        let mut g = G { out: Out::new(&p[1], s.buffer_initial_length, two), s, cs: &p[2], vs: &p[3], depth: s.depth, v2: two };
        let r = run(c, &mut g, crate::gc::kept(&p[0], ob), top);
        if two { cfg_mut(c, p[3].get()).depth = g.depth; }
        r?;
        finish(c, &mut g)
    })
}
/// Five slots: parked under feature `precise`, plain locals elsewhere (the machine stack is scanned there).
#[inline(always)]
fn with5<R>(c: &mut Ctx, f: impl FnOnce(&mut Ctx, &[crate::slots::Slot]) -> Result<R, Esc>) -> Result<R, Esc> {
    if crate::gc::PRECISE { c.park(5, |c, p| f(c, p.slots(5))) }
    else { let s: [crate::slots::Slot; 5] = std::array::from_fn(|_| crate::slots::Slot::stack_scanned(NIL)); f(c, &s) } // slot-audit: non-precise builds scan the machine stack
}
/// cState_m_generate: State.generate(ob, opts, io) with a configuration that is never a Ruby object.
fn m_generate(c: &mut Ctx, ob: Value, opts: Value, io: Value, top: Top) -> RV {
    // parked: 0 the object, 1 the output target, 2 the configuration object, 3 the State for to_json (nil: made on demand), 4 the options
    with5(c, |c, p| {
        p[0].set(ob); p[1].set(io); p[3].set(NIL); p[4].set(opts);
        let two = v2(c);
        // the configuration object holds the Values for a moving collector, and is where configure writes: without options
        // (and under a non-moving collector) a plain Cfg does
        let s = if opts.truthy() {
            let cs = new_state(c, Cfg::new());
            p[2].set(cs);
            configure(c, &p[2], p[4].get())?;
            cfg_of(c, p[2].get())
        } else { Cfg::new() };
        let mut g = G { out: Out::new(&p[1], s.buffer_initial_length, two), s, cs: &p[2], vs: &p[3], depth: s.depth, v2: two };
        run(c, &mut g, crate::gc::kept(&p[0], ob), top)?;
        finish(c, &mut g)
    })
}

// ---- configuration ----------------------------------------------------------------------------

fn sym_is(k: Value, name: &[u8]) -> bool { k.is_sym() && crate::symbol::sym_bytes(k.as_sym()) == name }
fn string_config(c: &mut Ctx, v: Value) -> RV {
    if !v.truthy() { return Ok(NIL); }
    if !is_string(v) { return type_err(c, format!("wrong argument type {} (expected String)", class_name_for_err(c, v))); }
    if c.str_len(v) == 0 { return Ok(NIL); }
    if is_frozen(v) { return Ok(v); }
    let n = c.str_copy(v);
    crate::heap::obj_set_flags(n, FL_FROZEN);
    Ok(n)
}
fn long_config(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    if !v.truthy() { return Ok(0); }
    if v.is_fixnum() { return Ok(v.as_fix()); }
    if v2(c) { return Ok(0); }
    crate::builtins::numeric_methods::num_to_long(c, v)
}
fn depth_config(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    if v2(c) { return long_config(c, v); }
    if !v.truthy() { return Ok(0); }
    let d = crate::builtins::numeric_methods::num_to_long(c, v)?;
    if d < 0 { return arg_err(c, format!("depth must be >= 0 (got {})", d)); }
    if d > i32::MAX as i64 { return arg_err(c, format!("depth is too large (got {})", d)); }
    Ok(d)
}
fn buffer_initial_length_set(c: &mut Ctx, s: &mut Cfg, v: Value) -> Result<(), Esc> {
    if !v.is_fixnum() { return type_err(c, format!("wrong argument type {} (expected Integer)", class_name_for_err(c, v))); }
    if v.as_fix() > 0 { s.buffer_initial_length = v.as_fix(); }
    Ok(())
}
fn as_json_config(c: &mut Ctx, v: Value) -> RV {
    if is_proc(v) { return Ok(v); }
    // v in a slot: respond_to? and to_proc run Ruby code, and v is read after them
    c.park(1, |c, q| { q.set(0, v); as_json_convert(c, q.slot(0)) })
}
fn as_json_convert(c: &mut Ctx, vs: &crate::slots::Slot) -> RV {
    if v2(c) {
        if !respond_to(c, vs.get(), intern(b"to_proc"), true) { return type_err(c, format!("no implicit conversion of {} into Proc", class_name_for_err(c, vs.get()))); }
        let p = funcall(c, vs.get(), intern(b"to_proc"), &[], std::ptr::null())?;
        if !is_proc(p) { let n = class_path(c, real_class_of(c, vs.get())); return type_err(c, format!("can't convert {} into Proc ({}#to_proc gives {})", n, n, class_path(c, real_class_of(c, p)))); }
        return Ok(p);
    }
    let p = if respond_to(c, vs.get(), intern(b"to_proc"), true) { funcall(c, vs.get(), intern(b"to_proc"), &[], std::ptr::null())? } else { UNDEF };
    if !is_proc(p) { return type_err(c, "as_json must be a Proc"); }
    Ok(p)
}
fn normalize_sort_keys(c: &mut Ctx, v: Value) -> RV {
    if is_proc(v) { return Ok(v); }
    if v == TRUE { return Ok(P_SORT_KEYS.get(c)); }
    if v.truthy() { return type_err(c, "The `sort_keys` argument must be a boolean or a Proc"); }
    Ok(FALSE)
}
/// configure_state: Hash keys over the fields.
fn configure(c: &mut Ctx, st: &crate::slots::Slot, opts: Value) -> Result<(), Esc> {
    if !opts.truthy() { return Ok(()); }
    if !is_hash(opts) { return type_err(c, format!("wrong argument type {} (expected Hash)", class_name_for_err(c, opts))); }
    if c.hash_len(opts) == 0 { return Ok(()); }
    let two = v2(c);
    // the configuration is the State object in `st` (its Values are kept current; a local Cfg would go stale at the next
    // allocation).  Parked: 0 the unknown keys (an Array), 1 the options: each_pair's callbacks and their to_s run Ruby code
    macro_rules! put { ($c:ident, $f:ident, $e:expr) => {{ let x = $e; cfg_mut($c, st.get()).$f = x; }}; }
    c.park(2, |c, q| {
    q.set(1, opts);
    each_pair(c, q.get(1), |c, k, v| {
        if sym_is(k, b"indent") { put!(c, indent, string_config(c, v)?); }
        else if sym_is(k, b"space") { put!(c, space, string_config(c, v)?); }
        else if sym_is(k, b"space_before") { put!(c, space_before, string_config(c, v)?); }
        else if sym_is(k, b"object_nl") { put!(c, object_nl, string_config(c, v)?); }
        else if sym_is(k, b"array_nl") { put!(c, array_nl, string_config(c, v)?); }
        else if sym_is(k, b"max_nesting") { put!(c, max_nesting, long_config(c, v)?); }
        else if sym_is(k, b"allow_nan") { put!(c, allow_nan, v.truthy()); }
        else if sym_is(k, b"ascii_only") { put!(c, ascii_only, v.truthy()); }
        else if sym_is(k, b"depth") { put!(c, depth, depth_config(c, v)?); }
        else if sym_is(k, b"buffer_initial_length") { let mut t = cfg_of(c, st.get()); buffer_initial_length_set(c, &mut t, v)?; put!(c, buffer_initial_length, t.buffer_initial_length); }
        else if sym_is(k, b"script_safe") { put!(c, script_safe, v.truthy()); }
        else if two && sym_is(k, b"escape_slash") { put!(c, script_safe, v.truthy()); }
        else if sym_is(k, b"strict") { put!(c, strict, v.truthy()); }
        else if !two && sym_is(k, b"allow_duplicate_key") { put!(c, allow_duplicate_key, Some(v.truthy())); }
        else if !two && sym_is(k, b"rfc8785") { put!(c, rfc8785, v.truthy()); }
        else if sym_is(k, b"as_json") { put!(c, as_json, if v.truthy() { as_json_config(c, v)? } else { FALSE }); }
        else if !two && sym_is(k, b"sort_keys") { put!(c, sort_keys, normalize_sort_keys(c, v)?); }
        else if !two { unknown_push(c, q.slot(0), k); }
        Ok(())
    })?;
    if !two { unknown_keywords(c, q.get(0))?; let t = cfg_of(c, st.get()); validate_rfc8785(c, &t)?; }
    Ok(())
    })
}

// ---- State methods ----------------------------------------------------------------------------

fn frozen_check(c: &mut Ctx, slf: Value) -> Result<(), Esc> { if !v2(c) { check_frozen(c, slf)?; } Ok(()) }
fn empty_frozen(c: &mut Ctx) -> Value { let v = c.str_new(b""); crate::heap::obj_set_flags(v, FL_FROZEN); v }

macro_rules! str_attr {
    ($get:ident, $set:ident, $f:ident) => {
        cfa!($get, |c, a, _b| { let v = cfg_of(c, a.recv().v(c)).$f; Ok(if v == NIL { empty_frozen(c) } else { v }) });
        cfa!($set, |c, a, _b| { frozen_check(c, a.recv().v(c))?; let v = string_config(c, a.arg(0).v(c))?; cfg_mut(c, a.recv().v(c)).$f = v; Ok(NIL) });
    };
}
str_attr!(st_indent, st_set_indent, indent);
str_attr!(st_space, st_set_space, space);
str_attr!(st_space_before, st_set_space_before, space_before);
str_attr!(st_object_nl, st_set_object_nl, object_nl);
str_attr!(st_array_nl, st_set_array_nl, array_nl);
macro_rules! bool_attr {
    ($get:ident, $set:ident, $f:ident) => {
        cfa!($get, |c, a, _b| { Ok(Value::bool(cfg_of(c, a.recv().v(c)).$f)) });
        cfa!($set, |c, a, _b| { frozen_check(c, a.recv().v(c))?; cfg_mut(c, a.recv().v(c)).$f = a.arg(0).v(c).truthy(); Ok(NIL) });
    };
}
bool_attr!(st_script_safe, st_set_script_safe, script_safe);
bool_attr!(st_strict, st_set_strict, strict);
bool_attr!(st_allow_nan, st_set_allow_nan, allow_nan);
bool_attr!(st_ascii_only, st_set_ascii_only, ascii_only);
cfa!(st_as_json, |c, _a, _b| { Ok(cfg_of(c, _a.recv().v(c)).as_json) });
cfa!(st_set_as_json, |c, a, _b| { frozen_check(c, a.recv().v(c))?; let p = as_json_config(c, a.arg(0).v(c))?; cfg_mut(c, a.recv().v(c)).as_json = p; Ok(NIL) });
cfa!(st_check_circular, |c, _a, _b| { Ok(Value::bool(cfg_of(c, _a.recv().v(c)).max_nesting != 0)) });
cfa!(st_max_nesting, |c, _a, _b| { Ok(Value::fix(cfg_of(c, _a.recv().v(c)).max_nesting)) });
cfa!(st_set_max_nesting, |c, a, _b| { frozen_check(c, a.recv().v(c))?; let n = long_config(c, a.arg(0).v(c))?; cfg_mut(c, a.recv().v(c)).max_nesting = n; Ok(NIL) });
cfa!(st_depth, |c, _a, _b| { Ok(Value::fix(cfg_of(c, _a.recv().v(c)).depth)) });
cfa!(st_set_depth, |c, a, _b| { frozen_check(c, a.recv().v(c))?; let n = depth_config(c, a.arg(0).v(c))?; cfg_mut(c, a.recv().v(c)).depth = n; Ok(NIL) });
cfa!(st_buffer_initial_length, |c, _a, _b| { Ok(Value::fix(cfg_of(c, _a.recv().v(c)).buffer_initial_length)) });
cfa!(st_set_buffer_initial_length, |c, a, _b| {
    frozen_check(c, a.recv().v(c))?;
    let mut s = cfg_of(c, a.recv().v(c));
    buffer_initial_length_set(c, &mut s, a.arg(0).v(c))?;
    cfg_mut(c, a.recv().v(c)).buffer_initial_length = s.buffer_initial_length;
    Ok(NIL)
});
cfa!(st_sort_keys, |c, _a, _b| { Ok(cfg_of(c, _a.recv().v(c)).sort_keys) });
cfa!(st_set_sort_keys, |c, a, _b| { frozen_check(c, a.recv().v(c))?; let p = normalize_sort_keys(c, a.arg(0).v(c))?; cfg_mut(c, a.recv().v(c)).sort_keys = p; Ok(p) });
cfa!(st_rfc8785, |c, _a, _b| { Ok(Value::bool(cfg_of(c, _a.recv().v(c)).rfc8785)) });
cfa!(st_set_rfc8785, |c, a, _b| { frozen_check(c, a.recv().v(c))?; cfg_mut(c, a.recv().v(c)).rfc8785 = a.arg(0).v(c).truthy(); Ok(Value::bool(a.arg(0).v(c).truthy())) });
cfa!(st_allow_duplicate_key, |c, _a, _b| { Ok(match cfg_of(c, _a.recv().v(c)).allow_duplicate_key { Some(b) => Value::bool(b), None => FALSE }) });
cfa!(st_initialize, |c, _a, _b| {
    rb_warn(c, "The json gem extension was loaded with the stdlib ruby code. You should upgrade rubygems with `gem update --system`")?;
    Ok(_a.recv().v(c))
});
cfa!(st_configure, |c, a, _b| {
    frozen_check(c, a.recv().v(c))?;
    // configured on a copy (an error leaves the State as it was); the copy's Values are kept current by its slot
    let s = cfg_of(c, a.recv().v(c));
    c.park(1, |c, p| {
        p.set(0, new_state(c, s));
        configure(c, p.slot(0), a.arg(0).v(c))?;
        let n = cfg_of(c, p.get(0));
        *cfg_mut(c, a.recv().v(c)) = n;
        Ok(a.recv().v(c))
    })
});
cfa!(st_init_copy, |c, a, _b| {
    if a.recv().v(c) == a.arg(0).v(c) { return Ok(a.recv().v(c)); }
    if !is_state(c, a.arg(0).v(c)) { return type_err(c, format!("wrong argument type {} (expected JSON/Generator/State)", class_name_for_err(c, a.arg(0).v(c)))); }
    let s = cfg_of(c, a.arg(0).v(c));
    *cfg_mut(c, a.recv().v(c)) = s;
    Ok(a.recv().v(c))
});
cfa!(st_s_from_state, |c, a, _b| {
    let o = a.arg(0);
    if is_kind_of(c, o.v(c), a.recv().v(c)) { return Ok(o.v(c)); }
    if is_hash(o.v(c)) { return funcall(c, a.recv().v(c), intern(b"new"), &[o.v(c)], std::ptr::null()); }
    let k = C_STATE.get(c);
    funcall(c, k, intern(b"new"), &[], std::ptr::null())
});
fn from_state(c: &mut Ctx, o: Value) -> RV { let k = C_STATE.get(c); st_s_from_state::call(c, k, &[o], Blk::NONE) }
fn set_proc_once(c: &mut Ctx, g: &Global, p: Value, name: &str) -> RV {
    if !is_proc(p) { return type_err(c, format!("{} must be a Proc", name)); }
    if g.get(c) != NIL { return arg_err(c, format!("{} can only be set once", name)); }
    g.set(c, p);
    Ok(p)
}
cfa!(st_s_default_sort_keys, |c, a, _b| { set_proc_once(c, &P_SORT_KEYS, a.arg(0).v(c), "sort_key_proc") });
cfa!(st_s_rfc_number, |c, a, _b| { set_proc_once(c, &P_RFC_NUMBER, a.arg(0).v(c), "rfc8785_number_formatter_proc") });
cfa!(st_s_rfc_sort, |c, a, _b| { set_proc_once(c, &P_RFC_SORT, a.arg(0).v(c), "rfc8785_sort_keys_proc") });
/// Argument `i` as the output target: nil unless truthy.
fn io_arg(c: &Ctx, a: crate::args::Args<'_>, i: usize) -> Value { match a.get(i) { Some(x) if x.v(c).truthy() => x.v(c), _ => NIL } }
cfa!(st_generate, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    partial_generate(c, a.recv().v(c), a.arg(0).v(c), Top::Value, io_arg(c, a, 1))
});
cfa!(st_generate_no_fallback, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    partial_generate(c, a.recv().v(c), a.arg(0).v(c), Top::NoFallback, io_arg(c, a, 1))
});
cfa!(st_s_generate, |c, a, _b| { let io = if a.arg(2).v(c).truthy() { a.arg(2).v(c) } else { NIL }; m_generate(c, a.arg(0).v(c), a.arg(1).v(c), io, Top::Value) });
cfa!(st_s_generate_no_fallback, |c, a, _b| { let io = if a.arg(2).v(c).truthy() { a.arg(2).v(c) } else { NIL }; m_generate(c, a.arg(0).v(c), a.arg(1).v(c), io, Top::NoFallback) });

// ---- json 2.x GeneratorMethods ------------------------------------------------------------------

fn gm_state(c: &mut Ctx, a: &[Value]) -> RV { check_argc(c, a, 0, 1)?; from_state(c, a.first().copied().unwrap_or(NIL)) }
cfa!(gm_hash, |c, a, _b| { let st = gm_state(c, &a.vals(c))?; partial_generate(c, st, a.recv().v(c), Top::Object, NIL) });
cfa!(gm_array, |c, a, _b| { let st = gm_state(c, &a.vals(c))?; partial_generate(c, st, a.recv().v(c), Top::Array, NIL) });
cfa!(gm_integer, |c, a, _b| { let st = gm_state(c, &a.vals(c))?; partial_generate(c, st, a.recv().v(c), Top::Integer, NIL) });
cfa!(gm_float, |c, a, _b| { let st = gm_state(c, &a.vals(c))?; partial_generate(c, st, a.recv().v(c), Top::Float, NIL) });
cfa!(gm_string, |c, a, _b| { let st = gm_state(c, &a.vals(c))?; partial_generate(c, st, a.recv().v(c), Top::String, NIL) });
cfa!(gm_object, |c, a, _b| {
    // slot 0: the to_s result, then the checked String, held across from_state
    c.park(1, |c, p| {
        p.set(0, funcall(c, a.recv().v(c), intern(b"to_s"), &[], std::ptr::null())?);
        if a.len() > 1 { a.check_argc(c, 0, 1)?; }
        let t = check_string(c, p.get(0))?;
        p.set(0, t);
        let st = from_state(c, a.get(0).map_or(NIL, |x| x.v(c)))?;
        partial_generate(c, st, p.get(0), Top::String, NIL)
    })
});
fn gm_lit(c: &mut Ctx, a: &[Value], s: &[u8]) -> RV { check_argc(c, a, 0, 1)?; Ok(c.str_new(s)) }
cfa!(gm_true, |c, a, _b| { gm_lit(c, &a.vals(c), b"true") });
cfa!(gm_false, |c, a, _b| { gm_lit(c, &a.vals(c), b"false") });
cfa!(gm_nil, |c, a, _b| { gm_lit(c, &a.vals(c), b"null") });
cfa!(gm_raw_object, |c, _a, _b| c.park(2, |c, p| {
    // slot 0 the result Hash, slot 1 the value held across the next allocation
    p.set(0, c.hash_new());
    let m = M_JSON.get(c);
    let id = funcall(c, m, intern(b"create_id"), &[], std::ptr::null())?;
    p.set(1, id);
    let n = c.str_new_enc(class_path(c, real_class_of(c, _a.recv().v(c))).as_bytes(), ENC_ASCII);
    hash_aset(c, p.get(0), p.get(1), n)?;
    let f = c.str_new(b"C*");
    let ary = funcall(c, _a.recv().v(c), intern(b"unpack"), &[f], std::ptr::null())?;
    p.set(1, ary);
    let k = c.str_new(b"raw");
    hash_aset(c, p.get(0), k, p.get(1))?;
    Ok(p.get(0))
}));
cfa!(gm_raw, |c, a, b| { let h = gm_raw_object::call(c, a.recv().v(c), &[], b)?; gm_hash::call(c, h, &a.vals(c), b) });
cfa!(gm_string_included, |c, a, _b| {
    let ext = M_STRING_EXTEND.get(c);
    let r = funcall(c, a.arg(0).v(c), intern(b"extend"), &[ext], std::ptr::null())?;
    Ok(r)
});
cfa!(gm_json_create, |c, a, _b| {
    if !is_hash(a.arg(0).v(c)) { return type_err(c, format!("wrong argument type {} (expected Hash)", class_name_for_err(c, a.arg(0).v(c)))); }
    let k = c.str_new(b"raw");
    let ary = hash_aref(c, a.arg(0).v(c), k)?;
    c.park(1, |c, p| {
        p.set(0, ary);
        let f = c.str_new(b"C*");
        funcall(c, p.get(0), intern(b"pack"), &[f], std::ptr::null())
    })
});

// ---- allocation and init ----------------------------------------------------------------------

pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    let k = C_STATE.get(c);
    if k != NIL && crate::builtins::inherits(c, klass, k) { return Ok(Some(c.alloc(klass, Body::Data(Box::new(PState { s: Cfg::new() }))))); }
    Ok(None)
}
pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if !is_state(c, v) { return Ok(None); }
    let k = obj_klass(v);
    let k = if c.class(k).is_singleton { real_class_of(c, v) } else { k };
    Ok(Some(c.alloc(k, Body::Data(Box::new(PState { s: Cfg::new() })))))
}

/// Init_generator, run by `require "json/ext/generator"`.
pub fn init(c: &mut Ctx) -> RV {
    let f = c.str_new(b"json/common");
    require_feature(c, f, false)?;
    let o = c.vm().c_object.get();
    let m = match const_get_at(c, o, intern(b"JSON")) { Some(m) => m, None => define_module(c, "JSON") };
    M_JSON.set(c, m);
    json_version(c);
    let two = v2(c);
    if let Some(fr) = const_get_at(c, m, intern(b"Fragment")) { C_FRAGMENT.set(c, fr); }
    let ext = match const_get_at(c, m, intern(b"Ext")) { Some(e) => e, None => define_module_under(c, m, "Ext") };
    let gen = match const_get_at(c, ext, intern(b"Generator")) { Some(g) => g, None => define_module_under(c, ext, "Generator") };
    for (g, n) in [(&E_GENERATOR, "GeneratorError"), (&E_NESTING, "NestingError")] {
        match const_get_at(c, m, intern(n.as_bytes())) { Some(k) => g.set(c, k), None => return err(c, c.vm().c_name_error.get(), format!("uninitialized constant JSON::{}", n)) }
    }
    let st = class_under(c, gen, "State", o);
    class_set_alloc(c, st, AllocKind::None);
    C_STATE.set(c, st);
    define_singleton_cfunc(c, st, "from_state", st_s_from_state, 1);
    if !two {
        define_singleton_cfunc(c, st, "default_sort_keys_proc=", st_s_default_sort_keys, 1);
        define_singleton_cfunc(c, st, "rfc8785_number_formatter_proc=", st_s_rfc_number, 1);
        define_singleton_cfunc(c, st, "rfc8785_sort_keys_proc=", st_s_rfc_sort, 1);
    }
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, st, n, f, a);
    d(c, "initialize", st_initialize, -1);
    define_private_cfunc(c, st, "_configure", st_configure, 1);
    d(c, "initialize_copy", st_init_copy, 1);
    d(c, "indent", st_indent, 0); d(c, "indent=", st_set_indent, 1);
    d(c, "space", st_space, 0); d(c, "space=", st_set_space, 1);
    d(c, "space_before", st_space_before, 0); d(c, "space_before=", st_set_space_before, 1);
    d(c, "object_nl", st_object_nl, 0); d(c, "object_nl=", st_set_object_nl, 1);
    d(c, "array_nl", st_array_nl, 0); d(c, "array_nl=", st_set_array_nl, 1);
    d(c, "as_json", st_as_json, 0); d(c, "as_json=", st_set_as_json, 1);
    d(c, "max_nesting", st_max_nesting, 0); d(c, "max_nesting=", st_set_max_nesting, 1);
    d(c, "script_safe", st_script_safe, 0); d(c, "script_safe?", st_script_safe, 0); d(c, "script_safe=", st_set_script_safe, 1);
    if two { d(c, "escape_slash", st_script_safe, 0); d(c, "escape_slash?", st_script_safe, 0); d(c, "escape_slash=", st_set_script_safe, 1); }
    d(c, "strict", st_strict, 0); d(c, "strict?", st_strict, 0); d(c, "strict=", st_set_strict, 1);
    d(c, "check_circular?", st_check_circular, 0);
    d(c, "allow_nan?", st_allow_nan, 0); d(c, "allow_nan=", st_set_allow_nan, 1);
    d(c, "ascii_only?", st_ascii_only, 0); d(c, "ascii_only=", st_set_ascii_only, 1);
    d(c, "depth", st_depth, 0); d(c, "depth=", st_set_depth, 1);
    d(c, "buffer_initial_length", st_buffer_initial_length, 0); d(c, "buffer_initial_length=", st_set_buffer_initial_length, 1);
    d(c, "generate", st_generate, -1);
    if two {
        d(c, "generate_new", st_generate, -1);
        define_singleton_cfunc(c, st, "generate", st_s_generate, 3);
    } else {
        d(c, "_generate_no_fallback", st_generate_no_fallback, -1);
        d(c, "sort_keys", st_sort_keys, 0); d(c, "sort_keys=", st_set_sort_keys, 1);
        d(c, "rfc8785?", st_rfc8785, 0); d(c, "rfc8785=", st_set_rfc8785, 1);
        define_private_cfunc(c, st, "allow_duplicate_key?", st_allow_duplicate_key, 0);
        define_singleton_cfunc(c, st, "generate", st_s_generate, 3);
        define_singleton_cfunc(c, st, "_generate_no_fallback", st_s_generate_no_fallback, 3);
    }
    if two {
        let gm = define_module_under(c, gen, "GeneratorMethods");
        let mm = |c: &mut Ctx, n: &str, f: CFunc| { let x = define_module_under(c, gm, n); define_cfunc(c, x, "to_json", f, -1); x };
        mm(c, "Object", gm_object); mm(c, "Hash", gm_hash); mm(c, "Array", gm_array); mm(c, "Integer", gm_integer); mm(c, "Float", gm_float);
        let ms = mm(c, "String", gm_string);
        define_singleton_cfunc(c, ms, "included", gm_string_included, 1);
        define_cfunc(c, ms, "to_json_raw", gm_raw, -1);
        define_cfunc(c, ms, "to_json_raw_object", gm_raw_object, 0);
        let se = define_module_under(c, ms, "Extend");
        define_cfunc(c, se, "json_create", gm_json_create, 1);
        M_STRING_EXTEND.set(c, se);
        mm(c, "TrueClass", gm_true); mm(c, "FalseClass", gm_false); mm(c, "NilClass", gm_nil);
    }
    let f = c.str_new(b"json/ext/generator/state");
    require_feature(c, f, false)?;
    let _ = s::mesg;
    Ok(NIL)
}
