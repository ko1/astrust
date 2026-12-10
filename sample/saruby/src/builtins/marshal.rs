// Marshal (format 4.8): dump / load, after CRuby's marshal.c (w_object / r_object_for).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::{obj_flags, obj_klass, obj_set_flags, obj_set_klass};
use crate::array::*;
use crate::bignum::BigInt;
use crate::builtins::numeric_methods::num_to_long;
use crate::fxhash::HashMap;
use crate::hash::*;
use crate::string::*;
use crate::symbol::{intern, s, sym_bytes};
use crate::args::{Args, Fixed, Rooted};
use crate::cfa;
use crate::slots::Slot;
use crate::value::*;
use crate::vm::*;

fn w_long(out: &mut Vec<u8>, x: i64) {
    if x == 0 { out.push(0); }
    else if 0 < x && x < 123 { out.push((x + 5) as u8); }
    else if -124 < x && x < 0 { out.push(((x - 5) & 0xff) as u8); }
    else {
        let mut buf = vec![];
        let mut v = x;
        for _ in 0..4 {
            buf.push((v & 0xff) as u8);
            v >>= 8;
            if v == 0 || v == -1 { break; }
        }
        out.push(if x < 0 { (-(buf.len() as i64)) as u8 } else { buf.len() as u8 });
        out.extend(buf);
    }
}
fn w_bytes(out: &mut Vec<u8>, b: &[u8]) { w_long(out, b.len() as i64); out.extend_from_slice(b); }
/// CRuby's shortest round-trip float text (flo_to_s without the trailing ".0").
fn float_repr(f: f64) -> String {
    if f.is_nan() { return "nan".into(); }
    if f.is_infinite() { return if f < 0.0 { "-inf".into() } else { "inf".into() }; }
    if f == 0.0 { return if f.is_sign_negative() { "-0".into() } else { "0".into() }; }
    let e = format!("{:e}", f.abs());
    let (mant, exp) = e.split_once('e').unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let decpt = exp.parse::<i32>().unwrap() + 1;
    let n = digits.len() as i32;
    let body = if decpt < -3 || decpt > n {
        format!("{}{}{}e{}", &digits[..1], if n > 1 { "." } else { "" }, &digits[1..], decpt - 1)
    } else if decpt > 0 {
        if n <= decpt { format!("{}{}", digits, "0".repeat((decpt - n) as usize)) } else { format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..]) }
    } else { format!("0.{}{}", "0".repeat((-decpt) as usize), digits) };
    if f < 0.0 { format!("-{}", body) } else { body }
}

/// encoding_name(): nil, US-ASCII / UTF-8 as false / true, or the name String.
#[derive(Clone, Copy, PartialEq)]
enum EncName { None, Short(bool), Name(usize) }   // Name: its String's index in `keep`

fn data_class(c: &Ctx) -> Value { const_get_at(c, c.vm().c_object.get(), intern(b"Data")).unwrap_or(NIL) }
/// T_STRUCT in CRuby: Struct and Data instances (saruby keeps their members as hidden ivars).
fn is_struct_class(c: &Ctx, k: Value) -> bool {
    let d = data_class(c);
    crate::builtins::inherits(c, k, c.vm().c_struct.get()) || (d != NIL && crate::builtins::inherits(c, k, d))
}
/// Is `k` Set or a subclass of it?
fn is_set(c: &Ctx, k: Value) -> bool {
    let s = const_get_at(c, c.vm().c_object.get(), intern(b"Set")).unwrap_or(NIL);
    s != NIL && crate::builtins::inherits(c, k, s)
}
/// A Dir is T_DATA in CRuby (an Object with ivars here).
fn is_dir(c: &Ctx, v: Value) -> bool { crate::builtins::inherits(c, real_class_of(c, v), c.vm().c_dir.get()) }
/// The instance variables Marshal sees on v (the ones Ruby code can name; Exception's internal ones).
fn dump_ivars(c: &mut Ctx, v: Value) -> Vec<(Sym, Value)> {
    if !v.is_heap() || is_class_or_module(v) { return vec![]; }
    let user = |l: Vec<(Sym, Value)>| l.into_iter().filter(|(n, _)| sym_bytes(*n).starts_with(b"@")).collect::<Vec<_>>();
    if !matches!(c.body_of(v), Body::Object(_)) {
        // generic ivars: also the ones C code sets (Time#_dump's nano_num, zone, ...), not saruby's "__" ones
        return ivar_list(c, v).into_iter().filter(|(n, _)| !sym_bytes(*n).starts_with(b"__")).collect();
    }
    if is_set(c, real_class_of(c, v)) {
        // set.rb keeps `@hash` (elements => true, default false); here it is the hidden `__h` without a default
        let h = ivar_get(c, v, intern(b"__h"));
        if crate::heap::is_hash(h) {
            let (v, d) = c.park_low(2, |c, p| {
                p.set(0, v);
                let d = c.hash_dup(ivar_get(c, p.get(0), intern(b"__h")));
                p.set(1, d);
                c.hash_mut(d).default = Value::bool(false);
                (p.get(0), p.get(1))
            });
            let mut l = vec![(intern(b"@hash"), d)];
            l.extend(user(ivar_list(c, v)));
            return l;
        }
    }
    if !is_exception(c, v) { let l = ivar_list(c, v); return user(l); }
    // exc_init sets mesg and bt; raising adds cause and bt_locations (the same Array as bt once dumped)
    // exc_bt may build the backtrace Array: the exception is read again from a slot, and nothing below allocates
    let (v, bt) = c.park_low(1, |c, p| { p.set(0, v); let bt = exc_bt(c, v); (p.get(0), bt) });
    let raised = bt != NIL && ivar_defined(c, v, intern(b"__bt_nids"));
    let mut l = vec![(s::mesg, ivar_get(c, v, s::mesg)), (s::bt, bt)];
    let all = ivar_list(c, v);
    for n in [&b"cause"[..], b"name", b"args", b"private_call?"] {
        if let Some(&(k, x)) = all.iter().find(|(k, _)| sym_bytes(*k) == n) { l.push((k, x)); }
    }
    if raised { l.push((intern(b"bt_locations"), bt)); }
    l.extend(user(all));
    l
}
fn path_of(c: &mut Ctx, k: Value) -> (Vec<u8>, u8) {
    match c.class(k).name {
        Some(n) => (c.str_bytes(n).to_vec(), c.str_enc(n)),
        None => (class_path(c, k).into_bytes(), ENC_ASCII),
    }
}
fn must_not_be_anonymous(c: &mut Ctx, kind: &str, p: &[u8]) -> Result<(), Esc> {
    if p.first() == Some(&b'#') { return type_err(c, format!("can't dump anonymous {} {}", kind, String::from_utf8_lossy(p))); }
    Ok(())
}
/// rb_path_to_class: each segment in the namespace's own table (autoload included), no lexical fallback.
pub fn path_to_class(c: &mut Ctx, path: &[u8]) -> RV {
    let ps = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if path.is_empty() || path[0] == b'#' { return arg_err(c, format!("can't retrieve anonymous class {}", ps(path))); }
    let mut k = c.vm().c_object.get();
    let mut p = 0;
    while p < path.len() {
        let beg = p;
        while p < path.len() && path[p] != b':' { p += 1; }
        let id = &path[beg..p];
        let undefined = |c: &mut Ctx, end: usize| -> RV { arg_err(c, format!("undefined class/module {}", ps(&path[..end]))) };
        let end = p;
        if p < path.len() {
            if path.len() - p < 2 || path[p + 1] != b':' { return undefined(c, end); }
            p += 2;
        }
        if id.is_empty() { return undefined(c, p); }
        let name = intern(id);
        let v = match const_get_at(c, k, name) {
            Some(v) => Some(v),
            None if c.class(k).autoload.contains_key(&name) => do_autoload(c, k, name)?,
            None => None,
        };
        let Some(v) = v else { return undefined(c, p) };
        if !is_class_or_module(v) { return type_err(c, format!("{} does not refer to class/module", ps(path))); }
        k = v;
    }
    Ok(k)
}
fn class2path(c: &mut Ctx, k: Value) -> Result<(Vec<u8>, u8), Esc> {
    // a class or module: non-moving space
    let k = Fixed::class(k).get();
    let (p, e) = path_of(c, k);
    let kind = if c.class(k).is_module { "module" } else { "class" };
    must_not_be_anonymous(c, kind, &p)?;
    if path_to_class(c, &p)? != k { return type_err(c, format!("{} can't be referred to", String::from_utf8_lossy(&p))); }
    Ok((p, e))
}
/// Modules between a singleton class and its object's class, in method-lookup order.
fn extended_modules(c: &Ctx, sing: Value, real: Value) -> Vec<Fixed> {
    ancestors(c, sing).iter().copied().take_while(|&m| m != real).filter(|&m| m != sing).map(Fixed::class).collect()
}
// v rooted: its singleton class is allocated before v goes on m's extended_by (m, a module, does not move)
fn extend_object(c: &mut Ctx, v: Value, m: Value) -> Result<(), Esc> {
    if is_frozen(v) && v.is_heap() { return Err(raise_frozen(c, v)); }
    crate::args::rooted(c, v, |c, v| {
        let k = singleton_class(c, v.get());
        if k == NIL { return type_err(c, "can't define singleton"); }
        include_module_c(c, k, m);
        crate::gc::live(v.get(), "a module's extended_by"); c.class_mut(m).extended_by.push(v.get());
        Ok(())
    })
}

// keep, userdefs (the objects inside their _dump, an Array) and the object table's keys are parked: dumping runs Ruby code
struct Dumper<'s> { out: Vec<u8>, syms: HashMap<Sym, usize>, objs: crate::addrtab::AddrTable<'s, usize>, n: usize, keep: &'s Slot, encs: HashMap<u8, usize>, userdefs: &'s Slot }

impl Dumper<'_> {
    fn remember(&mut self, c: &mut Ctx, v: Value) { let n = self.n; self.objs.insert(c, v, n); self.n += 1; }
    fn enc_name(&mut self, c: &mut Ctx, e: u8) -> EncName {
        match e {
            ENC_BINARY => EncName::None,
            ENC_ASCII => EncName::Short(false),
            ENC_UTF8 => EncName::Short(true),
            e => {
                if let Some(&i) = self.encs.get(&e) { return EncName::Name(i); }
                let v = c.str_from_vec_enc(crate::builtins::encoding::enc_name(e).as_bytes().to_vec(), ENC_BINARY);
                let i = c.ary_len(self.keep.get());
                c.ary_push(self.keep.get(), v);
                self.encs.insert(e, i);
                EncName::Name(i)
            }
        }
    }
    fn encoding_name(&mut self, c: &mut Ctx, v: Value) -> EncName {
        if is_string(v) { let e = c.str_enc(v); return self.enc_name(c, e); }
        if let Some(r) = crate::regexp::rregexp(c, v) { let e = r.enc; return self.enc_name(c, e); }
        EncName::None
    }
    fn w_encoding(&mut self, c: &mut Ctx, en: EncName, limit: i64) -> Result<usize, Esc> {
        let limit = if limit >= 0 { limit + 1 } else { limit };
        match en {
            EncName::None => Ok(0),
            EncName::Short(b) => { self.sym(c, intern(b"E"))?; self.obj(c, Value::bool(b), limit)?; Ok(1) }
            EncName::Name(i) => { self.sym(c, intern(b"encoding"))?; let v = c.ary_get(self.keep.get(), i); self.obj(c, v, limit)?; Ok(1) }
        }
    }
    /// w_encivar + the bytes + w_encname, for a class path.
    fn w_named(&mut self, c: &mut Ctx, tag: u8, b: &[u8], enc: u8) -> Result<(), Esc> {
        let en = if is_ascii(b) { EncName::None } else { self.enc_name(c, enc) };
        if en != EncName::None { self.out.push(b'I'); }
        self.out.push(tag);
        w_bytes(&mut self.out, b);
        if en != EncName::None { w_long(&mut self.out, 1); self.w_encoding(c, en, 1)?; }
        Ok(())
    }
    fn sym(&mut self, c: &mut Ctx, sy: Sym) -> Result<(), Esc> {
        if let Some(&i) = self.syms.get(&sy) { self.out.push(b';'); w_long(&mut self.out, i as i64); return Ok(()); }
        let b = sym_bytes(sy).to_vec();
        let enc = crate::builtins::symbol_methods::sym_encoding(sy);
        let en = if is_ascii(&b) { EncName::None } else { self.enc_name(c, enc) };
        if en != EncName::None { self.out.push(b'I'); }
        self.out.push(b':');
        w_bytes(&mut self.out, &b);
        let n = self.syms.len();
        self.syms.insert(sy, n);
        if en != EncName::None { w_long(&mut self.out, 1); self.w_encoding(c, en, 1)?; }
        Ok(())
    }
    fn unique(&mut self, c: &mut Ctx, p: &[u8], enc: u8) -> Result<(), Esc> {
        must_not_be_anonymous(c, "class", p)?;
        self.sym(c, crate::string::sym_of(p, if is_ascii(p) { ENC_ASCII } else { enc }))
    }
    fn extended(&mut self, c: &mut Ctx, klass: Value, real: Value, check: bool) -> Result<(), Esc> {
        if !check || !c.class(klass).is_singleton { return Ok(()); }
        if !c.class(klass).mtbl.is_empty() || ivar_list(c, klass).iter().any(|(n, _)| sym_bytes(*n).starts_with(b"@")) { return type_err(c, "singleton can't be dumped"); }
        for m in extended_modules(c, klass, real) {
            self.out.push(b'e');
            let (p, e) = path_of(c, m.get());
            self.unique(c, &p, e)?;
        }
        Ok(())
    }
    fn w_class(&mut self, c: &mut Ctx, tag: u8, v: Value, check: bool) -> Result<(), Esc> {
        let real = real_class_of(c, v);
        self.extended(c, obj_klass(v), real, check)?;
        self.out.push(tag);
        let (p, e) = class2path(c, real)?;
        self.unique(c, &p, e)
    }
    fn w_uclass(&mut self, c: &mut Ctx, v: Value, base: Value) -> Result<(), Esc> {
        let base = Fixed::class(base).get();
        let real = real_class_of(c, v);
        self.extended(c, obj_klass(v), real, true)?;
        if real != base { self.out.push(b'C'); let (p, e) = class2path(c, real)?; self.unique(c, &p, e)?; }
        Ok(())
    }
    /// The ivars' values pushed to `keep` (read back by index: dumping calls out); their names and first index.
    fn keep_ivars(&mut self, c: &mut Ctx, ivs: Vec<(Sym, Value)>) -> (Vec<Sym>, usize) {
        let base = c.ary_len(self.keep.get());
        for &(_, x) in &ivs { c.ary_push(self.keep.get(), x); }
        (ivs.into_iter().map(|(n, _)| n).collect(), base)
    }
    /// has_ivars: (count incl. the encoding, the ivar names, the index of their values in `keep`).
    fn has_ivars(&mut self, c: &mut Ctx, v: Value, en: EncName, generic: bool) -> (usize, Vec<Sym>, usize) {
        // the flag is read before the first GC point (v is no root here)
        let kw = generic && is_hash(v) && obj_flags(v) & crate::object::FL_KWHASH != 0;
        let ivs = if generic { dump_ivars(c, v) } else { vec![] };
        let (mut names, base) = self.keep_ivars(c, ivs);
        let mut n = (en != EncName::None) as usize + names.len();
        if kw { n += 1; names.insert(0, s::ruby2_keywords_flag); }
        (n, names, base)
    }
    fn w_ivar(&mut self, c: &mut Ctx, num: usize, en: EncName, names: &[Sym], base: usize, limit: i64) -> Result<(), Esc> {
        w_long(&mut self.out, num as i64);
        self.w_encoding(c, en, limit)?;
        let mut j = base;
        for &n in names {
            if n == s::ruby2_keywords_flag {
                self.sym(c, intern(b"K"))?;
                let l = if limit >= 0 { limit + 1 } else { limit };
                self.obj(c, TRUE, l)?;
                continue;
            }
            self.sym(c, n)?;
            let x = c.ary_get(self.keep.get(), j);
            j += 1;
            self.obj(c, x, limit)?;
        }
        Ok(())
    }
    fn obj(&mut self, c: &mut Ctx, v: Value, limit: i64) -> Result<(), Esc> {
        if limit == 0 { return arg_err(c, "exceed depth limit"); }
        if v == NIL { self.out.push(b'0'); return Ok(()); }
        if v == TRUE { self.out.push(b'T'); return Ok(()); }
        if v == FALSE { self.out.push(b'F'); return Ok(()); }
        if v.is_fixnum() {
            let n = v.as_fix();
            if (-(1 << 30)..(1 << 30)).contains(&n) { self.out.push(b'i'); w_long(&mut self.out, n); return Ok(()); }
            bignum(&mut self.out, &BigInt::from_i64(n));
            self.n += 1;
            return Ok(());
        }
        if v.is_sym() { return self.sym(c, v.as_sym()); }
        if let Some(i) = self.objs.get(c, v) { self.out.push(b'@'); w_long(&mut self.out, i as i64); return Ok(()); }
        let limit = if limit > 0 { limit - 1 } else { limit };
        // v is re-read from the park slot after anything that may allocate or run Ruby code
        c.park(1, |c, p| { p.set(0, v); self.obj_heap(c, p.slot(0), limit) })
    }
    /// check_userdump_arg: the dump of an object must not be an instance of the same class (CLASS_OF, singleton included).
    fn same_class_check(&mut self, c: &mut Ctx, v: Value, d: Value, name: &str) -> Result<(), Esc> {
        let (kv, kd) = if v.is_heap() && d.is_heap() { (obj_klass(v), obj_klass(d)) } else { (class_of(v), class_of(d)) };
        if kv != kd { return Ok(()); }
        let n = class_path(c, kv);
        err(c, c.vm().c_runtime_error.get(), format!("{}#{} returned same class instance", n, name))
    }
    fn obj_heap(&mut self, c: &mut Ctx, vs: &Slot, limit: i64) -> Result<(), Esc> {
        let v = vs.get();
        if v.is_flonum() { self.remember(c, v); self.out.push(b'f'); w_bytes(&mut self.out, float_repr(float_val(v)).as_bytes()); return Ok(()); }
        if respond_to(c, v, intern(b"marshal_dump"), true) {
            self.remember(c, v);
            let d = funcall(c, v, intern(b"marshal_dump"), &[], std::ptr::null())?;
            self.same_class_check(c, vs.get(), d, "marshal_dump")?;
            let di = c.ary_len(self.keep.get());
            c.ary_push(self.keep.get(), d);
            self.w_class(c, b'U', vs.get(), false)?;
            let d = c.ary_get(self.keep.get(), di);
            return self.obj(c, d, limit);
        }
        if respond_to(c, v, intern(b"_dump"), true) {
            if c.ary(self.userdefs.get()).contains(&v) { return err(c, c.vm().c_runtime_error.get(), "can't dump recursive object using _dump()"); }
            let d = funcall(c, v, intern(b"_dump"), &[Value::fix(limit)], std::ptr::null())?;
            self.same_class_check(c, vs.get(), d, "_dump")?;
            if !is_string(d) { return type_err(c, "_dump() must return string"); }
            let di = c.ary_len(self.keep.get());
            c.ary_push(self.keep.get(), d);
            let en = self.encoding_name(c, vs.get());
            let g = !matches!(c.body_of(vs.get()), Body::Object(_) | Body::Class(_));
            let mut iv = self.has_ivars(c, vs.get(), en, g);
            let mut en = en;
            let d = c.ary_get(self.keep.get(), di);
            let en2 = self.encoding_name(c, d);
            let d = c.ary_get(self.keep.get(), di);
            let iv2 = self.has_ivars(c, d, en2, true);
            if iv2.0 != 0 { iv = iv2; en = en2; }
            if iv.0 != 0 { self.out.push(b'I'); }
            self.w_class(c, b'u', vs.get(), false)?;
            let d = c.ary_get(self.keep.get(), di);
            w_bytes(&mut self.out, c.str_bytes(d));
            if iv.0 != 0 {
                c.ary_push(self.userdefs.get(), vs.get());
                let r = self.w_ivar(c, iv.0, en, &iv.1, iv.2, limit);
                let v = vs.get();
                let u = self.userdefs.get(); if let Some(i) = c.ary(u).iter().rposition(|&x| x == v) { c.ary_mut(u).remove(i); }
                r?;
            }
            self.remember(c, vs.get());
            return Ok(());
        }
        self.remember(c, v);
        let en = self.encoding_name(c, vs.get());
        let v = vs.get();
        // the kind and the fields needed, by value (Values re-read from v's body when used): the arms below call out
        enum K { Big, Class(bool, bool), Str, Re, Ary, Hash(bool), Range(bool), Struct, Obj, Float, Data }
        let kind = match c.body_of(v) {
            Body::Bignum(_) => K::Big, Body::Class(cd) => K::Class(cd.is_singleton, cd.is_module), Body::Array(_) => K::Ary,
            Body::String(_) => K::Str, Body::Float(_) => K::Float,
            Body::Hash(h) => K::Hash(h.identity), Body::Range(_, _, x) => K::Range(*x),
            Body::Object(_) => K::Obj, _ => if crate::regexp::is_regexp(c, v) { K::Re } else { K::Data },
        };
        let kind = if matches!(kind, K::Obj) && is_struct_class(c, real_class_of(c, v)) { K::Struct } else if matches!(kind, K::Obj) && is_dir(c, v) { K::Data } else { kind };
        let (hasiv, ivs, ivb) = match kind { K::Obj | K::Class(..) | K::Range(..) => (0, vec![], 0), _ => self.has_ivars(c, v, en, true) };
        let v = vs.get();
        if hasiv != 0 { self.out.push(b'I'); }
        match kind {
            K::Class(singleton, m) => {
                if singleton { return type_err(c, "singleton class can't be dumped"); }
                let (p, e) = class2path(c, v)?;
                self.w_named(c, if m { b'm' } else { b'c' }, &p, e)?;
            }
            K::Float => { self.out.push(b'f'); w_bytes(&mut self.out, float_repr(float_val(v)).as_bytes()); }
            K::Big => bignum(&mut self.out, c.big(v)),
            K::Str => {
                let k = c.vm().c_string.get();
                self.w_uclass(c, vs.get(), k)?;
                self.out.push(b'"');
                w_bytes(&mut self.out, c.str_bytes(vs.get()));
            }
            K::Re => {
                let k = c.vm().c_regexp.get();
                self.w_uclass(c, vs.get(), k)?;
                let (src, opts) = { let r = crate::regexp::rregexp(c, vs.get()).expect("a Regexp"); (r.src.clone(), r.opts) };
                self.out.push(b'/');
                w_bytes(&mut self.out, &src);
                self.out.push((opts & 0xff) as u8);
            }
            K::Ary => {
                let k = c.vm().c_array.get();
                self.w_uclass(c, vs.get(), k)?;
                self.out.push(b'[');
                let len = c.ary_len(vs.get());
                w_long(&mut self.out, len as i64);
                let mut i = 0;
                while let Some(&x) = c.ary(vs.get()).get(i) {
                    self.obj(c, x, limit)?;
                    if c.ary_len(vs.get()) != len { return err(c, c.vm().c_runtime_error.get(), "array modified during dump"); }
                    i += 1;
                }
            }
            K::Hash(identity) => {
                let kh = c.vm().c_hash.get();
                self.w_uclass(c, vs.get(), kh)?;
                if identity { self.out.push(b'C'); self.sym(c, intern(b"Hash"))?; }
                let (default_proc, def) = { let Body::Hash(h) = c.body_of(vs.get()) else { unreachable!() }; (h.default_proc, h.default) };
                if default_proc != NIL { return type_err(c, "can't dump hash with default proc"); }
                self.out.push(if def == NIL { b'{' } else { b'}' });
                w_long(&mut self.out, c.hash_len(vs.get()) as i64);
                each_pair(c, vs.get(), |c, k, x| { c.park(1, |c, p| { p.set(0, x); self.obj(c, k, limit)?; self.obj(c, p.get(0), limit) }) })?;
                let def = { let Body::Hash(h) = c.body_of(vs.get()) else { unreachable!() }; h.default };
                if def != NIL { self.obj(c, def, limit)?; }
            }
            K::Range(excl) => {
                // range_dumper: an Object with the ivars, then excl / begin / end
                self.w_class(c, b'o', vs.get(), true)?;
                let ivs = dump_ivars(c, vs.get());
                let (names, base) = self.keep_ivars(c, ivs);
                w_long(&mut self.out, names.len() as i64 + 3);
                for (i, &n) in names.iter().enumerate() { self.sym(c, n)?; let x = c.ary_get(self.keep.get(), base + i); self.obj(c, x, limit)?; }
                self.sym(c, intern(b"excl"))?;
                let b = { let Body::Range(b, _, _) = c.body_of(vs.get()) else { unreachable!() }; *b };
                // an allocated, never initialized Range has a nil excl
                let uninit = b == NIL && c.range_parts(vs.get()).1 == NIL && obj_flags(vs.get()) & (crate::object::FL_PRIVATE_CALL | FL_FROZEN) == 0;
                self.obj(c, if uninit { NIL } else { Value::bool(excl) }, limit)?;
                self.sym(c, intern(b"begin"))?;
                self.obj(c, b, limit)?;
                self.sym(c, intern(b"end"))?;
                let e = { let Body::Range(_, e, _) = c.body_of(vs.get()) else { unreachable!() }; *e };
                self.obj(c, e, limit)?;
            }
            K::Struct => {
                self.w_class(c, b'S', vs.get(), true)?;
                let k = real_class_of(c, vs.get());
                let mem = funcall(c, k, intern(b"members"), &[], std::ptr::null())?;
                let mi = c.ary_len(self.keep.get());
                c.ary_push(self.keep.get(), mem);
                w_long(&mut self.out, c.ary_len(mem) as i64);
                let mut i = 0;
                while let Some(&m) = c.ary(c.ary_get(self.keep.get(), mi)).get(i) {
                    let m = m.as_sym();
                    self.sym(c, m)?;
                    let x = ivar_get(c, vs.get(), m);
                    self.obj(c, x, limit)?;
                    i += 1;
                }
            }
            K::Obj => {
                // a Set with ivars of its own: CRuby's compat object holds only @hash, the ivars follow it under an `I`
                let set_iv = is_set(c, real_class_of(c, vs.get())) && crate::heap::is_hash(ivar_get(c, vs.get(), intern(b"__h")));
                // the ivar values go into `keep` before w_class, which may allocate (GC)
                let ivs = dump_ivars(c, vs.get());
                let (names, base) = self.keep_ivars(c, ivs);
                let extra = set_iv && names.len() > 1;
                if extra { self.out.push(b'I'); }
                self.w_class(c, b'o', vs.get(), true)?;
                w_long(&mut self.out, if extra { 1 } else { names.len() } as i64);
                let first = if extra { 1 } else { names.len() };
                for (i, &n) in names.iter().enumerate().take(first) { self.sym(c, n)?; let x = c.ary_get(self.keep.get(), base + i); self.obj(c, x, limit)?; }
                if extra {
                    w_long(&mut self.out, names.len() as i64 - 1);
                    for (i, &n) in names.iter().enumerate().skip(1) { self.sym(c, n)?; let x = c.ary_get(self.keep.get(), base + i); self.obj(c, x, limit)?; }
                }
            }
            K::Data => {
                let k = real_class_of(c, v);
                if crate::builtins::rational::is_rational(c, v) || crate::builtins::complex::is_complex(c, v) {
                    let (x, y) = if crate::builtins::rational::is_rational(c, v) { crate::builtins::rational::rat_parts(c, v) } else { crate::builtins::complex::cpx_parts(c, v) };
                    let xi = c.ary_len(self.keep.get());
                    c.ary_push(self.keep.get(), x);
                    c.ary_push(self.keep.get(), y);
                    self.w_class(c, b'U', vs.get(), false)?;
                    self.n += 1;
                    self.out.push(b'['); w_long(&mut self.out, 2);
                    let x = c.ary_get(self.keep.get(), xi);
                    self.obj(c, x, limit)?;
                    let y = c.ary_get(self.keep.get(), xi + 1);
                    self.obj(c, y, limit)?;
                } else if crate::builtins::io::is_io(c, v) || crate::builtins::inherits(c, k, c.vm().c_match_data.get()) {
                    return type_err(c, format!("can't dump {}", class_path(c, k)));
                } else if respond_to(c, v, intern(b"_dump_data"), true) {
                    let d = funcall(c, v, intern(b"_dump_data"), &[], std::ptr::null())?;
                    let di = c.ary_len(self.keep.get());
                    c.ary_push(self.keep.get(), d);
                    self.w_class(c, b'd', vs.get(), true)?;
                    let d = c.ary_get(self.keep.get(), di);
                    self.obj(c, d, limit)?;
                } else {
                    return type_err(c, format!("no _dump_data is defined for class {}", class_path(c, k)));
                }
            }
        }
        if hasiv != 0 { self.w_ivar(c, hasiv, en, &ivs, ivb, limit)?; }
        Ok(())
    }
}
fn bignum(out: &mut Vec<u8>, b: &BigInt) {
    out.push(b'l');
    out.push(if b.neg { b'-' } else { b'+' });
    let mut bytes: Vec<u8> = b.mag.iter().flat_map(|w| w.to_le_bytes()).collect();
    while bytes.len() > 2 && bytes[bytes.len() - 1] == 0 && bytes[bytes.len() - 2] == 0 { bytes.truncate(bytes.len() - 2); }
    if bytes.len() % 2 == 1 { bytes.push(0); }
    w_long(out, (bytes.len() / 2) as i64);
    out.extend(bytes);
}
/// Each live pair of Hash h, slot by slot (the callback may run Ruby code that changes h); new
/// keys are refused meanwhile, as CRuby's rb_hash_foreach does.
pub fn each_pair(c: &mut Ctx, h: Value, mut f: impl FnMut(&mut Ctx, Value, Value) -> Result<(), Esc>) -> Result<(), Esc> {
    // h is re-read from its slot: the callback allocates and may move it
    c.park(1, |c, p| {
        p.set(0, h);
        c.hash_iter_enter(p.get(0));
        let mut i = 0;
        let mut r = Ok(());
        while let Some((k, x)) = c.hash_entry_at(p.get(0), i) {
            i += 1;
            if k == UNDEF { continue; }
            r = f(c, k, x);
            if r.is_err() { break; }
        }
        c.hash_iter_leave(p.get(0));
        Ok(r)
    }).and_then(|r| r)
}

fn io_needed<T>(c: &mut Ctx) -> Result<T, Esc> { type_err(c, "instance of IO needed") }

cfa!(m_dump, |c, a, _b| {
    a.check_argc(c, 1, 3)?;
    // 0 the object, 1 keep, 2 user-defined dumps, 3 the address table, 4 the port: the conversions and #write run Ruby code
    c.park(5, |c, q| {
        q.set(0, a.arg(0).v(c));
        if a.len() >= 2 { q.set(4, a.arg(1).v(c)); }
        let mut port = false; let mut limit = -1;
        if a.len() == 3 {
            if a.arg(2).v(c) != NIL { limit = num_to_long(c, a.arg(2).v(c))?; }
            if q.get(4) == NIL { return io_needed(c); }
            port = true;
        } else if a.len() == 2 {
            if q.get(4).is_fixnum() { limit = q.get(4).as_fix(); q.set(4, NIL); } else if q.get(4) == NIL { return io_needed(c); } else { port = true; }
        }
        if port {
            if !respond_to(c, q.get(4), intern(b"write"), false) { return io_needed(c); }
            if respond_to(c, q.get(4), intern(b"binmode"), true) { funcall(c, q.get(4), intern(b"binmode"), &[], std::ptr::null())?; }
        }
        let keep = c.ary_new();
        q.set(1, keep);
        let u = c.ary_new();
        q.set(2, u);
        let objs = crate::addrtab::AddrTable::new(c, q.slot(3));
        let mut d = Dumper { out: vec![4, 8], syms: HashMap::default(), objs, n: 0, keep: q.slot(1), encs: HashMap::default(), userdefs: q.slot(2) };
        d.obj(c, q.get(0), limit)?;
        let out = c.str_from_vec_enc(std::mem::take(&mut d.out), ENC_BINARY);
        if port {
            funcall(c, q.get(4), intern(b"write"), &[out], std::ptr::null())?;
            return Ok(q.get(4));
        }
        Ok(out)
    })
});

// ---- load -------------------------------------------------------------------------------------

// `data`: the source String's bytes, copied once (hooks run while reading may change the String)
// src / objs / partial (nil: none) / proc_ live in slots the caller parked: read each time (a moving collector updates them)
struct Loader<'s> { src: &'s Slot, data: Vec<u8>, io: bool, readable: i64, buf: Vec<u8>, boff: usize, pos: usize, syms: Vec<Sym>, objs: &'s Slot, partial: &'s Slot, proc_: &'s Slot, freeze: bool }
const TOO_SHORT: &str = "marshal data too short";

fn ps(b: &[u8]) -> String { String::from_utf8_lossy(b).into_owned() }

impl Loader<'_> {
    fn partial(&self) -> Option<Value> { let p = self.partial.get(); if p == NIL { None } else { Some(p) } }
    fn byte(&mut self, c: &mut Ctx) -> Result<u8, Esc> {
        if self.io {
            if self.readable > 0 || self.boff < self.buf.len() { return self.byte_buffered(c); }
            let v = funcall(c, self.src.get(), intern(b"getbyte"), &[], std::ptr::null())?;
            if v == NIL { return err(c, c.vm().c_eof_error.get(), "end of file reached"); }
            return Ok(num_to_long(c, v)? as u8);
        }
        match self.data.get(self.pos) { Some(&b) => { self.pos += 1; Ok(b) } None => arg_err(c, TOO_SHORT) }
    }
    /// r_byte1_buffered: once a container promised `readable` more objects, read that many bytes ahead (at most BUFSIZ) in one call.
    fn byte_buffered(&mut self, c: &mut Ctx) -> Result<u8, Esc> {
        if self.boff >= self.buf.len() {
            let want = (self.readable.max(0) as usize).min(8192);
            let v = funcall(c, self.src.get(), intern(b"read"), &[Value::fix(want as i64)], std::ptr::null())?;
            if v == NIL { return arg_err(c, TOO_SHORT); }
            let v = expect_str(c, v)?;
            if c.str_bytes(v).len() < want || c.str_bytes(v).is_empty() { return arg_err(c, TOO_SHORT); }
            self.buf = c.str_bytes(v).to_vec();
            self.boff = 0;
        }
        self.boff += 1;
        Ok(self.buf[self.boff - 1])
    }
    /// r_bytes1_buffered
    fn bytes_buffered(&mut self, c: &mut Ctx, n: usize) -> Result<Vec<u8>, Esc> {
        let buflen = self.buf.len() - self.boff;
        if n <= buflen { self.boff += n; return Ok(self.buf[self.boff - n..self.boff].to_vec()); }
        let need = n - buflen;
        let read_len = need.max(((self.readable.max(0) as usize).saturating_add(1)).min(8192));
        let v = funcall(c, self.src.get(), intern(b"read"), &[Value::fix(read_len as i64)], std::ptr::null())?;
        if v == NIL { return arg_err(c, TOO_SHORT); }
        let v = expect_str(c, v)?;
        let tmp = c.str_bytes(v);
        if tmp.len() < need { return arg_err(c, TOO_SHORT); }
        let mut out = self.buf[self.boff..].to_vec();
        out.extend_from_slice(&tmp[..need]);
        self.buf = tmp[need..].to_vec();
        self.boff = 0;
        Ok(out)
    }
    fn bytes(&mut self, c: &mut Ctx, n: usize) -> Result<Vec<u8>, Esc> {
        if n == 0 { return Ok(vec![]); }
        if self.io {
            if self.readable > 0 || self.boff < self.buf.len() { return self.bytes_buffered(c, n); }
            let v = funcall(c, self.src.get(), intern(b"read"), &[Value::fix(n as i64)], std::ptr::null())?;
            if v == NIL { return arg_err(c, TOO_SHORT); }
            let v = expect_str(c, v)?;
            if c.str_bytes(v).len() != n { return arg_err(c, TOO_SHORT); }
            return Ok(c.str_bytes(v).to_vec());
        }
        if self.data.len() - self.pos < n { return arg_err(c, TOO_SHORT); }
        self.pos += n;
        Ok(self.data[self.pos - n..self.pos].to_vec())
    }
    fn long(&mut self, c: &mut Ctx) -> Result<i64, Esc> {
        let b = self.byte(c)? as i8 as i64;
        if b == 0 { return Ok(0); }
        if b > 0 {
            if 4 < b && b < 128 { return Ok(b - 5); }
            let mut x: i64 = 0;
            for i in 0..b { x |= (self.byte(c)? as i64) << (8 * i); }
            Ok(x)
        } else {
            if -129 < b && b < -4 { return Ok(b + 5); }
            let n = -b;
            let mut x: i64 = -1;
            for i in 0..n { x &= !(0xff << (8 * i)); x |= (self.byte(c)? as i64) << (8 * i); }
            Ok(x)
        }
    }
    fn len(&mut self, c: &mut Ctx) -> Result<usize, Esc> { let n = self.long(c)?; if n < 0 { return arg_err(c, "negative length"); } Ok(n as usize) }
    fn rbytes(&mut self, c: &mut Ctx) -> Result<Vec<u8>, Esc> { let n = self.long(c)?; if n < 0 { return arg_err(c, "negative length"); } self.bytes(c, n as usize) }
    fn r_string(&mut self, c: &mut Ctx) -> RV { let b = self.rbytes(c)?; Ok(c.str_from_vec_enc(b, ENC_BINARY)) }
    fn entry0(&mut self, c: &mut Ctx, v: Value, idx: usize) -> Value {
        if idx == c.ary_len(self.objs.get()) { c.ary_push(self.objs.get(), v); } else { c.ary_mut(self.objs.get())[idx] = v; }
        if let Some(p) = self.partial() { c.ary_push(p, v); }
        v
    }
    /// The entry `idx` of the object table (its root): objects that live across reads are re-read from here.
    fn at(&self, c: &mut Ctx, idx: usize) -> Value { c.ary_get(self.objs.get(), idx) }
    /// Copies the ivars of `from` that `to` lacks; the list is read again each step (setting an ivar may move objects).
    fn copy_ivars(c: &mut Ctx, from: &Slot, to: &Slot) {
        let mut i = 0;
        while let Some(&(n, x)) = ivar_list(c, from.get()).get(i) {
            i += 1;
            if !ivar_defined(c, to.get(), n) { ivar_set_raw(c, to.get(), n, x); }
        }
    }
    fn entry(&mut self, c: &mut Ctx, v: Value) -> Value { let i = c.ary_len(self.objs.get()); self.entry0(c, v, i) }
    fn prepare(&mut self, c: &mut Ctx) -> usize { c.ary_push(self.objs.get(), UNDEF); c.ary_len(self.objs.get()) - 1 }
    fn post_proc(&mut self, c: &mut Ctx, v: Value) -> RV {
        if self.proc_.get() != NIL { return funcall(c, self.proc_.get(), intern(b"call"), &[v], std::ptr::null()); }
        Ok(v)
    }
    fn leave(&mut self, c: &mut Ctx, v: Value, partial: bool) -> RV {
        if partial { return Ok(v); }
        if let Some(p) = self.partial() { if let Some(i) = c.ary(p).iter().rposition(|&x| x == v) { c.ary_mut(p).remove(i); } }
        let mut v = v;
        if self.freeze && v.is_heap() && !is_class_or_module(v) {
            if is_string(v) { v = interned_str(c, v); } else { obj_set_flags(v, FL_FROZEN); }
        }
        self.post_proc(c, v)
    }
    fn symlink(&mut self, c: &mut Ctx) -> Result<Sym, Esc> {
        let i = self.long(c)?;
        match usize::try_from(i).ok().and_then(|i| self.syms.get(i)) { Some(&sy) => Ok(sy), None => arg_err(c, "bad symbol") }
    }
    fn symreal(&mut self, c: &mut Ctx, ivar: bool) -> Result<Sym, Esc> {
        let b = self.rbytes(c)?;
        let idx = self.syms.len();
        let mut enc = if is_ascii(&b) { ENC_ASCII } else { ENC_BINARY };
        self.syms.push(crate::string::sym_of(&b, enc));
        if ivar {
            let n = self.long(c)?;
            let mut e: Option<u8> = None;
            for _ in 0..n.max(0) { let k = self.symbol(c)?; let v = self.object(c)?; e = sym2enc(c, k, v)?; }
            if let Some(e2) = e {
                if e2 != ENC_BINARY {
                    enc = e2;
                    if !crate::builtins::encoding::is_valid(enc, &b) {
                        let s = c.str_new_enc(&b, enc);
                        let i = crate::builtins::kernel::inspect_str(c, s)?;
                        return arg_err(c, format!("invalid byte sequence in {}: {}", crate::builtins::encoding::enc_name(enc), i));
                    }
                }
            }
        }
        self.syms[idx] = crate::string::sym_of(&b, enc);
        Ok(self.syms[idx])
    }
    fn symbol(&mut self, c: &mut Ctx) -> Result<Sym, Esc> {
        let mut ivar = false;
        loop {
            match self.byte(c)? {
                b'I' => ivar = true,
                b':' => return self.symreal(c, ivar),
                b';' => { if ivar { return arg_err(c, "dump format error (symlink with encoding)"); } return self.symlink(c); }
                t => return arg_err(c, format!("dump format error for symbol(0x{:x})", t)),
            }
        }
    }
    fn unique(&mut self, c: &mut Ctx) -> Result<Vec<u8>, Esc> { let sy = self.symbol(c)?; Ok(sym_bytes(sy).to_vec()) }
    fn path2class(&mut self, c: &mut Ctx, p: &[u8]) -> RV {
        let v = path_to_class(c, p)?;
        if c.class(v).is_module { return arg_err(c, format!("{} does not refer to class", ps(p))); }
        Ok(v)
    }
    fn path2module(&mut self, c: &mut Ctx, p: &[u8]) -> RV {
        let v = path_to_class(c, p)?;
        if !c.class(v).is_module { return arg_err(c, format!("{} does not refer to module", ps(p))); }
        Ok(v)
    }
    /// r_ivar_encoding: an E / encoding pair sets v's encoding.
    fn ivar_encoding(&mut self, c: &mut Ctx, v: impl Rooted, k: Sym, val: Value) -> Result<bool, Esc> {
        let Some(e) = sym2enc(c, k, val)? else { return Ok(false) };
        if is_string(v.v(c)) { if c.str_enc(v.v(c)) != e { c.rstring_mut(v.v(c)).set_enc(e); } }
        else if !crate::regexp::is_regexp(c, v.v(c)) { let sv = crate::builtins::kernel::to_s_value(c, v.v(c))?; let sv = ps(c.str_bytes(sv)); return arg_err(c, format!("{} is not enc_capable", sv)); }
        Ok(true)
    }
    /// r_encname: the first pair if it is the encoding; the count left.
    fn encname(&mut self, c: &mut Ctx, vs: &Slot) -> Result<i64, Esc> {
        let mut n = self.long(c)?;
        if n > 0 { let k = self.symbol(c)?; let x = self.object(c)?; if self.ivar_encoding(c, vs, k, x)? { n -= 1; } }
        Ok(n)
    }
    /// `vs` (a root) is re-read after each ivar is read: reading calls out and may move it.
    fn r_ivar(&mut self, c: &mut Ctx, vs: &Slot, has_enc: &mut bool) -> Result<(), Esc> {
        let n = self.long(c)?;
        if n <= 0 { return Ok(()); }
        let v = vs.get();
        if is_class_or_module(v) {
            let kind = if c.class(v).is_module { "module" } else { "class" };
            return type_err(c, format!("can't override instance variable of {} '{}'", kind, class_path(c, v)));
        }
        let exc = is_exception(c, v);
        for _ in 0..n {
            let k = self.symbol(c)?;
            let x = self.object(c)?;
            // x parked: ivar_encoding may allocate or run Ruby code before it is stored
            c.park(1, |c, xp| -> Result<(), Esc> {
                xp.set(0, x);
                let v = vs.get();
                if self.ivar_encoding(c, vs, k, xp.get(0))? { *has_enc = true; }
                else if sym_bytes(k) == b"K" {
                    if !is_hash(v) { let sv = crate::builtins::kernel::inspect_str(c, v)?; return arg_err(c, format!("ruby2_keywords flag is given but {} is not a Hash", sv)); }
                    obj_set_flags(v, crate::object::FL_KWHASH);
                }
                else if exc && sym_bytes(k) == b"bt_locations" {}
                else if v.is_heap() { ivar_set_raw(c, v, k, xp.get(0)); }
                else { return Err(raise_frozen(c, v)); }
                Ok(())
            })?;
        }
        Ok(())
    }
    fn object(&mut self, c: &mut Ctx) -> RV { self.object0(c, false, None, None) }
    fn object0(&mut self, c: &mut Ctx, partial: bool, ivp: Option<&mut bool>, extmod: Option<&mut Vec<Fixed>>) -> RV {
        let t = self.byte(c)?;
        self.object_for(c, partial, ivp, NIL, extmod, t)
    }
    fn object_for(&mut self, c: &mut Ctx, partial: bool, mut ivp: Option<&mut bool>, klass: Value, mut extmod: Option<&mut Vec<Fixed>>, t: u8) -> RV {
        stack_check(c, 16)?;
        let v = match t {
            b'@' => {
                let id = self.long(c)?;
                let Some(&v) = usize::try_from(id).ok().and_then(|i| c.ary(self.objs.get()).get(i)) else { return arg_err(c, "dump format error (unlinked)") };
                if v == UNDEF { return arg_err(c, "dump format error (bad link)"); }
                let mut v = v;
                if self.partial().is_some_and(|p| !c.ary(p).contains(&v)) {
                    if self.freeze && is_string(v) { v = interned_str(c, v); }
                    v = self.post_proc(c, v)?;
                }
                v
            }
            b'I' => {
                let mut ivar = true;
                let v = self.object0(c, true, Some(&mut ivar), extmod)?;
                let v = c.park(1, |c, p| { p.set(0, v); if ivar { self.r_ivar(c, p.slot(0), &mut false)?; } Ok(p.get(0)) })?;
                self.leave(c, v, partial)?
            }
            b'e' => {
                // modules are non-moving: the list holds them as Fixed, no root needed
                let path = self.unique(c)?;
                let m = Fixed::class(path_to_class(c, &path)?);
                let mut own = Vec::new();
                let extmod: &mut Vec<Fixed> = match extmod { Some(l) => l, None => &mut own };
                let mut v;
                if !c.class(m.get()).is_module {
                    v = self.object0(c, true, None, None)?;
                    if !v.is_heap() || obj_klass(v) != m.get() || c.class(obj_klass(v)).is_singleton {
                        let kn = class_path(c, class_of(v));
                        return arg_err(c, format!("prepended class {} differs from class {}", ps(&path), kn));
                    }
                    // the object parked: its singleton class and each extend allocate
                    v = crate::args::rooted(c, v, |c, vs| {
                        let sk = singleton_class(c, vs.get());
                        while let Some(m2) = extmod.pop() { crate::vm::prepend_module(c, sk, m2.get()); }
                        Ok(vs.get())
                    })?;
                } else {
                    extmod.push(m);
                    v = self.object0(c, true, None, Some(&mut *extmod))?;
                    v = crate::args::rooted(c, v, |c, vs| {
                        while let Some(m2) = extmod.pop() { extend_object(c, vs.get(), m2.get())?; }
                        Ok(vs.get())
                    })?;
                }
                self.leave(c, v, partial)?
            }
            b'C' => {
                let path = self.unique(c)?;
                let k = Fixed::class(self.path2class(c, &path)?).get();
                if c.class(k).is_singleton { return type_err(c, "singleton can't be loaded"); }
                let t2 = self.byte(c)?;
                let v = if k == c.vm().c_hash.get() && (t2 == b'{' || t2 == b'}') {
                    return self.hash(c, partial, t2, true);
                } else { self.object_for(c, partial, None, NIL, extmod, t2)? };   // the class is set after the type check (a Regexp took it early)
                let fmt = |c: &mut Ctx| -> RV { arg_err(c, "dump format error (user class)") };
                if !v.is_heap() || is_class_or_module(v) || (matches!(c.body_of(v), Body::Object(_)) && !is_struct_class(c, real_class_of(c, v))) { return fmt(c); }
                // v is re-read from its slot after the allocation and the `members` calls
                c.park(1, |c, p| {
                    p.set(0, v);
                    let vk = real_class_of(c, p.get(0));
                    if !crate::builtins::inherits(c, k, vk) {
                        let tmp = crate::builtins::object::alloc_instance(c, k)?;
                        let (v0, rx) = (p.get(0), crate::regexp::is_regexp(c, tmp));
                        // TYPE(v) != TYPE(tmp): a Regexp body (typed data) is not told apart by the body variant alone
                        if std::mem::discriminant(c.body_of(tmp)) != std::mem::discriminant(c.body_of(v0)) || rx != crate::regexp::is_regexp(c, v0) || is_string(tmp) != is_string(v0) || is_array(tmp) != is_array(v0) || is_hash(tmp) != is_hash(v0) { return fmt(c); }
                    }
                    if is_struct_class(c, vk) {
                        let n1 = { let m1 = funcall(c, k, intern(b"members"), &[], std::ptr::null())?; c.ary_len(m1) };
                        let m0 = funcall(c, vk, intern(b"members"), &[], std::ptr::null())?;
                        if n1 != c.ary_len(m0) { return type_err(c, format!("struct {} not compatible (struct size differs)", class_path(c, k))); }
                    }
                    obj_set_klass(p.get(0), k);
                    Ok(p.get(0))
                })?
            }
            b'0' => self.leave(c, NIL, false)?,
            b'T' => self.leave(c, TRUE, false)?,
            b'F' => self.leave(c, FALSE, false)?,
            b'i' => { let n = self.long(c)?; self.leave(c, Value::fix(n), false)? }
            b'f' => {
                let b = self.rbytes(c)?;
                let n = b.iter().position(|&x| x == 0).unwrap_or(b.len());
                let f = match &b[..n] { b"nan" => f64::NAN, b"inf" => f64::INFINITY, b"-inf" => f64::NEG_INFINITY, s => strtod(s) };
                let v = c.float_new(f);
                let v = self.entry(c, v);
                self.leave(c, v, false)?
            }
            b'l' => {
                let sign = self.byte(c)?;
                if sign != b'+' && sign != b'-' { return arg_err(c, "invalid Bignum sign"); }
                let n = self.len(c)?;
                let b = self.bytes(c, n * 2)?;
                let mut mag: Vec<u32> = b.chunks(4).map(|ch| { let mut w = [0u8; 4]; w[..ch.len()].copy_from_slice(ch); u32::from_le_bytes(w) }).collect();
                while mag.len() > 1 && *mag.last().unwrap() == 0 { mag.pop(); }
                let v = c.big_to_value(BigInt { neg: sign == b'-', mag });
                let v = self.entry(c, v);
                self.leave(c, v, false)?
            }
            b'"' => { let s = self.r_string(c)?; let v = self.entry(c, s); self.leave(c, v, partial)? }
            b'/' => {
                let str = self.r_string(c)?;
                // the source String (in no table) is kept while its ivars are read and the Regexp is made
                let v = crate::gc::result_slot(c, |c, ss| {
                    ss.set(str);
                    let opts = self.byte(c)? as u32;
                    let idx = self.prepare(c);
                    let mut has_enc = false;
                    if let Some(iv) = ivp.as_deref_mut() { self.r_ivar(c, ss, &mut has_enc)?; *iv = false; }
                    let str = crate::gc::kept(ss, str);
                    let b = if has_enc { c.str_bytes(str).to_vec() } else { strip_18_escapes(c.str_bytes(str)) };
                    let e = c.str_enc(str);
                    let re = crate::regexp::regexp_new_enc(c, &b, e, opts)?;
                    if klass != NIL { obj_set_klass(re, klass); }
                    let str = crate::gc::kept(ss, str);
                    for (n, x) in ivar_list(c, str) { if !ivar_defined(c, re, n) { ivar_set_raw(c, re, n, x); } }
                    obj_set_flags(re, FL_FROZEN);   // r_object0 T_REGEXP: a loaded Regexp is frozen, as a literal
                    Ok(self.entry0(c, re, idx))
                })?;
                self.leave(c, v, partial)?
            }
            b'[' => {
                let n = self.len(c)?;
                let v = c.ary_new();
                // the Array from its entry in the object table (its root) after each element is read
                let at = c.ary_len(self.objs.get());
                self.entry(c, v);
                self.readable += n as i64 - 1;
                for _ in 0..n { let x = self.object(c)?; let v = c.ary_get(self.objs.get(), at); c.ary_push(v, x); self.readable -= 1; }
                let v = c.ary_get(self.objs.get(), at);
                let r = self.leave(c, v, partial)?;
                self.readable += 1;
                r
            }
            b'{' | b'}' => return self.hash(c, partial, t, false),
            b'S' => {
                let idx = self.prepare(c);
                let path = self.unique(c)?;
                let k = Fixed::class(self.path2class(c, &path)?).get();
                let n = self.len(c)?;
                if !is_struct_class(c, k) { return type_err(c, format!("class {} not a struct", class_path(c, k))); }
                let v = crate::builtins::object::alloc_instance(c, k)?;
                // in the table (its root) before `members` runs; CRuby enters it after the size check, which only raises
                self.entry0(c, v, idx);
                crate::gc::result_slot(c, |c, ms| {
                    let mem = funcall(c, k, intern(b"members"), &[], std::ptr::null())?;
                    ms.set(mem);
                    if !is_array(ms.get()) || c.ary_len(ms.get()) != n { return type_err(c, format!("struct {} not compatible (struct size differs)", class_path(c, k))); }
                    self.readable += (n as i64 - 1) * 2;
                    for i in 0..n {
                        let want = c.ary_get(ms.get(), i);
                        let slot = self.symbol(c)?;
                        if !want.is_sym() || sym_bytes(want.as_sym()) != sym_bytes(slot) {
                            let wn = if want.is_sym() { ps(sym_bytes(want.as_sym())) } else { String::new() };
                            return type_err(c, format!("struct {} not compatible (:{} for :{})", class_path(c, k), ps(sym_bytes(slot)), wn));
                        }
                        let x = self.object(c)?;
                        let v = self.at(c, idx);
                        ivar_set_raw(c, v, want.as_sym(), x);
                        self.readable -= 2;
                    }
                    Ok(())
                })?;
                let v = self.at(c, idx);
                let d = data_class(c);
                if d != NIL && crate::builtins::inherits(c, k, d) { obj_set_flags(v, FL_FROZEN); }
                let r = self.leave(c, v, partial)?;
                self.readable += 2;
                r
            }
            b'u' => {
                let name = self.unique(c)?;
                let k = Fixed::class(self.path2class(c, &name)?).get();
                if !respond_to(c, k, intern(b"_load"), true) { return type_err(c, format!("class {} needs to have method '_load'", ps(&name))); }
                let data = self.r_string(c)?;
                // the String (in no table) parked while its ivars are read
                let v = c.park(1, |c, p| {
                    p.set(0, data);
                    if let Some(iv) = ivp.as_deref_mut() { self.r_ivar(c, p.slot(0), &mut false)?; *iv = false; }
                    funcall(c, k, intern(b"_load"), &[p.get(0)], std::ptr::null())
                })?;
                let mut v = self.entry(c, v);
                if !partial {
                    if self.freeze && v.is_heap() && !is_class_or_module(v) { obj_set_flags(v, FL_FROZEN); }
                    v = self.post_proc(c, v)?;
                }
                v
            }
            b'U' => {
                let name = self.unique(c)?;
                let k = Fixed::class(self.path2class(c, &name)?).get();
                let (kr, kc) = (c.vm().c_rational.get(), c.vm().c_complex.get());
                if k == kr || k == kc {
                    let idx = self.prepare(c);
                    let d = self.object(c)?;
                    if !is_array(d) || c.ary_len(d) != 2 {
                        let n = if is_array(d) { c.ary_len(d) } else { 0 };
                        return arg_err(c, format!("marshaled {} must have an array whose length is 2 but {}", if k == kr { "rational" } else { "complex" }, n));
                    }
                    let (x, y) = (c.ary_get(d, 0), c.ary_get(d, 1));
                    // rat_new reads its arguments as Integers (a String denominator panicked, with no GC needed)
                    if k == kr && !(crate::object::is_integer(x) && crate::object::is_integer(y)) { return type_err(c, "not an integer"); }
                    let v = if k == kr { crate::builtins::rational::rat_new(c, x, y) } else { crate::builtins::complex::cpx_raw(c, x, y) };
                    let v = self.entry0(c, v, idx);
                    self.post_proc(c, v)?
                } else {
                    let v = crate::builtins::object::alloc_instance(c, k)?;
                    // in the table (its root) before it is extended; CRuby enters it after, a failed check only raises
                    let v = self.entry(c, v);
                    // slots: unused, the loaded argument, the object
                    c.park(3, |c, p| {
                        p.set(2, v);
                        if let Some(l) = extmod.as_deref_mut() { for m in l.iter().rev() { extend_object(c, p.get(2), m.get())?; } }
                        if !respond_to(c, p.get(2), intern(b"marshal_load"), true) { return type_err(c, format!("instance of {} needs to have method 'marshal_load'", ps(&name))); }
                        let d = self.object(c)?;
                        p.set(1, d);
                        funcall(c, p.get(2), intern(b"marshal_load"), &[p.get(1)], std::ptr::null())?;
                        Self::copy_ivars(c, p.slot(1), p.slot(2));
                        if self.freeze && p.get(2).is_heap() { obj_set_flags(p.get(2), FL_FROZEN); }
                        let v = self.post_proc(c, p.get(2))?;
                        if let Some(l) = extmod.as_deref_mut() { l.clear(); }
                        Ok(v)
                    })?
                }
            }
            b'o' => {
                let idx = self.prepare(c);
                let path = self.unique(c)?;
                let k = Fixed::class(self.path2class(c, &path)?).get();
                if crate::builtins::inherits(c, k, c.vm().c_range.get()) {
                    // range_loader: the ivars of an Object, then the Range
                    let v = crate::builtins::object::alloc_instance(c, k)?;
                    self.entry0(c, v, idx);
                    let n = self.long(c)?;
                    // slots: begin, end (the object is re-read from the table)
                    let (b, e, excl) = c.park(2, |c, p| {
                        let mut excl = NIL;
                        for _ in 0..n.max(0) {
                            let name = self.symbol(c)?; let x = self.object(c)?;
                            match sym_bytes(name) { b"begin" => p.set(0, x), b"end" => p.set(1, x), b"excl" => excl = x, _ => { let v = self.at(c, idx); ivar_set_raw(c, v, name, x) } }
                        }
                        Ok((p.get(0), p.get(1), excl))
                    })?;
                    let v = self.at(c, idx);
                    // range_init only for a non-nil excl; only a plain Range is frozen by it
                    if excl != NIL {
                        c.range_set(v, b, e, excl.truthy());
                        obj_set_flags(v, crate::object::FL_PRIVATE_CALL);
                        if obj_klass(v) == c.vm().c_range.get() { obj_set_flags(v, FL_FROZEN); }
                    }
                    self.leave(c, v, partial)?
                } else {
                    let v = crate::builtins::object::alloc_instance(c, k)?;
                    if !matches!(c.body_of(v), Body::Object(_)) || is_struct_class(c, k) || is_dir(c, v) { return arg_err(c, "dump format error"); }
                    self.entry0(c, v, idx);
                    let set = is_set(c, k);
                    let v = c.park(1, |c, p| {
                        p.set(0, v); self.r_ivar(c, p.slot(0), &mut false)?;
                        if set {
                            // `@hash` becomes the hidden `__h` (no default); a Set without one gets an empty hash
                            let h = ivar_remove(c, p.get(0), intern(b"@hash")).filter(|&h| crate::heap::is_hash(h));
                            let h = match h { Some(h) => { c.hash_mut(h).default = NIL; h } None => c.hash_new() };
                            ivar_set_raw(c, p.get(0), intern(b"__h"), h);
                        }
                        Ok(p.get(0))
                    })?;
                    self.leave(c, v, partial)?
                }
            }
            b'd' => {
                let name = self.unique(c)?;
                let k = Fixed::class(self.path2class(c, &name)?).get();
                let v = crate::builtins::object::alloc_instance(c, k)?;
                if !matches!(c.body_of(v), Body::Data(_)) && !is_dir(c, v) { return arg_err(c, "dump format error"); }
                let at = c.ary_len(self.objs.get());
                self.entry(c, v);
                let dv = self.at(c, at);
                if !respond_to(c, dv, intern(b"_load_data"), true) { return type_err(c, format!("class {} needs to have instance method '_load_data'", ps(&name))); }
                let r = self.object0(c, partial, None, extmod)?;
                let v = self.at(c, at);
                funcall(c, v, intern(b"_load_data"), &[r], std::ptr::null())?;
                let v = self.at(c, at);
                self.leave(c, v, partial)?
            }
            b'M' => {
                let b = self.rbytes(c)?;
                let v = path_to_class(c, &b)?;
                if ivp.as_deref().is_some_and(|x| *x) { return type_err(c, format!("can't override instance variable of class/module '{}'", ps(&b))); }
                let v = self.entry(c, v);
                self.leave(c, v, partial)?
            }
            b'c' | b'm' => {
                let str = self.r_string(c)?;
                let b = c.park(1, |c, p| {
                    p.set(0, str);
                    if let Some(iv) = ivp.as_deref_mut() { if *iv { *iv = self.encname(c, p.slot(0))? > 0; } }
                    Ok(c.str_bytes(p.get(0)).to_vec())
                })?;
                let v = if t == b'c' { self.path2class(c, &b)? } else { self.path2module(c, &b)? };
                if ivp.as_deref().is_some_and(|x| *x) { return type_err(c, format!("can't override instance variable of {} '{}'", if t == b'c' { "class" } else { "module" }, ps(&b))); }
                let v = self.entry(c, v);
                self.leave(c, v, partial)?
            }
            b':' => {
                let iv = match ivp.as_deref_mut() { Some(x) => { let r = *x; *x = false; r } None => false };
                let sy = self.symreal(c, iv)?;
                self.leave(c, Value::sym(sy), partial)?
            }
            b';' => Value::sym(self.symlink(c)?),
            _ => return arg_err(c, format!("dump format error(0x{:x})", t)),
        };
        if v == UNDEF { return arg_err(c, "dump format error (bad link)"); }
        Ok(v)
    }
    fn hash(&mut self, c: &mut Ctx, partial: bool, t: u8, ident: bool) -> RV {
        let n = self.len(c)?;
        let v = c.hash_new();
        if ident { c.hash_mut(v).identity = true; }
        let at = c.ary_len(self.objs.get());
        self.entry(c, v);
        // the Hash is re-read from the table, the key from a slot
        self.readable += (n as i64 - 1) * 2;
        for _ in 0..n {
            let k = self.object(c)?;
            c.park(1, |c, p| {
                p.set(0, k);
                let x = self.object(c)?;
                let v = self.at(c, at);
                hash_aset(c, v, p.get(0), x)?;
                Ok(())
            })?;
            self.readable -= 2;
        }
        self.readable += 2;
        if t == b'}' { let d = self.object(c)?; let v = self.at(c, at); c.hash_mut(v).default = d; }
        let v = self.at(c, at);
        self.leave(c, v, partial)
    }
}

/// sym2encidx: the encoding an E / encoding ivar names (None: not an encoding ivar).
fn sym2enc(c: &mut Ctx, k: Sym, v: Value) -> Result<Option<u8>, Esc> {
    match sym_bytes(k) {
        b"encoding" => { let s = expect_str(c, v)?; Ok(crate::builtins::encoding::find_enc(c.str_bytes(s))) }
        b"E" if v == FALSE => Ok(Some(ENC_ASCII)),
        b"E" if v == TRUE => Ok(Some(ENC_UTF8)),
        _ => Ok(None),
    }
}
/// strtod on the text before the NUL: the longest leading float.
fn strtod(s: &[u8]) -> f64 {
    let t = String::from_utf8_lossy(s);
    let t = t.trim_start();
    let mut end = t.len();
    while end > 0 { if let Ok(f) = t[..end].parse::<f64>() { return f; } end -= 1; while end > 0 && !t.is_char_boundary(end) { end -= 1; } }
    0.0
}
/// A Regexp source dumped by 1.8 without an encoding: drop escapes 1.8 did not define.
fn strip_18_escapes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut bs = 0usize;
    for &ch in b {
        match ch {
            b'\\' => bs += 1,
            b'g' | b'h' | b'i' | b'j' | b'k' | b'l' | b'm' | b'o' | b'p' | b'q' | b'u' | b'y' | b'E' | b'F' | b'H' | b'I' | b'J' | b'K'
            | b'L' | b'N' | b'O' | b'P' | b'Q' | b'R' | b'S' | b'T' | b'U' | b'V' | b'X' | b'Y' => { if bs & 1 == 1 { out.pop(); } bs = 0; }
            _ => bs = 0,
        }
        out.push(ch);
    }
    out
}
/// rb_str_to_interned_str: a bare String becomes the shared frozen one.
fn interned_str(c: &mut Ctx, v: Value) -> Value {
    let has_iv = !ivar_list(c, v).is_empty();
    if obj_klass(v) != c.vm().c_string.get() || has_iv { obj_set_flags(v, FL_FROZEN); return v; }
    let key = c.str_bytes(v).to_vec();
    let e = c.str_enc(v);
    if let Some(&f) = c.vm().frozen_lits.borrow().get(&key) { if c.str_enc(f) == e { return f; } }
    let f = if is_frozen(v) { v } else { let f = c.str_new_enc(&key, e); obj_set_flags(f, FL_FROZEN); crate::gc::fixed(c, f) };
    c.vm().frozen_lits.borrow_mut().insert(key, f);
    f
}

cfa!(m_load, |c, a, _b| {
    let (pos, opts) = a.kw_split(c);
    pos.check_argc(c, 1, 2)?;
    // the Values of the Loader (a Rust struct, no root) parked: objs, src (#to_str's), partial, proc_
    c.park(5, |c, q| {
    q.set(1, pos.arg(0).v(c)); q.set(3, pos.get(1).map_or(NIL, |x| x.v(c))); q.set(4, opts.map_or(NIL, |x| x.v(c)));
    let objs = c.ary_new();
    q.set(0, objs);
    let mut l = Loader { src: q.slot(1), data: vec![], io: false, readable: 0, buf: vec![], boff: 0, pos: 0, syms: vec![], objs: q.slot(0), partial: q.slot(2), proc_: q.slot(3), freeze: false };
    if opts.is_some() {
        // the unknown keys as their inspect text (a Value list would go stale)
        let mut names: Vec<String> = vec![];
        each_pair(c, q.get(4), |c, k, _| { if k != sym_value("freeze") { names.push(crate::builtins::kernel::inspect_str(c, k)?); } Ok(()) })?;
        if !names.is_empty() {
            return arg_err(c, format!("unknown keyword{}: {}", if names.len() > 1 { "s" } else { "" }, names.join(", ")));
        }
        if let Some(v) = hash_get_opt(c, q.get(4), sym_value("freeze"))? { l.freeze = v.truthy(); }
    }
    if !is_string(l.src.get()) {
        if respond_to(c, l.src.get(), intern(b"to_str"), true) { let v = expect_str(c, l.src.get())?; l.src.set(v); }
        else if respond_to(c, l.src.get(), intern(b"getbyte"), false) && respond_to(c, l.src.get(), intern(b"read"), false) { l.io = true; if respond_to(c, l.src.get(), intern(b"binmode"), true) { funcall(c, l.src.get(), intern(b"binmode"), &[], std::ptr::null())?; } }
        else { return io_needed(c); }
    }
    if l.proc_.get() != NIL || l.freeze { let p = c.ary_new(); l.partial.set(p); }
    if !l.io { l.data = c.str_bytes(l.src.get()).to_vec(); }
    let major = l.byte(c)?;
    let minor = l.byte(c)?;
    if major != 4 || minor > 8 {
        return type_err(c, format!("incompatible marshal file format (can't be read)\n\tformat version 4.8 required; {}.{} given", major, minor));
    }
    l.object(c)
    })
});

// ---- Time#_dump / Time._load (time.c time_mdump / time_mload) ---------------------------------

fn call0(c: &mut Ctx, o: Value, m: &str) -> RV { funcall(c, o, intern(m.as_bytes()), &[], std::ptr::null()) }
fn call1(c: &mut Ctx, o: Value, m: &str, x: Value) -> RV { funcall(c, o, intern(m.as_bytes()), &[x], std::ptr::null()) }

// slots: getutc's Time, year, nano, the String, the offset (the parts are results of Ruby calls)
cfa!(time_dump, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    c.park(8, |c, p| { p.set(5, a.recv().v(c)); time_dump_p(c, p) })
});
fn time_dump_p(c: &mut Ctx, ps: crate::gc::Park<'_>) -> RV {
    let utc = call0(c, ps.get(5), "utc?")?.truthy();
    ps.set(0, call0(c, ps.get(5), "getutc")?);
    let mut f = [0i64; 6];
    ps.set(1, call0(c, ps.get(0), "year")?);
    for (i, m) in ["year", "mon", "mday", "hour", "min", "sec"].iter().enumerate().skip(1) { let x = call0(c, ps.get(0), m)?; f[i] = num_to_long(c, x)?; }
    // nano = subsec * 10**9: whole ns (usec + nsec) and the rest
    let sub = call0(c, ps.get(5), "subsec")?;
    let nano = call1(c, sub, "*", Value::fix(1_000_000_000))?;
    let dm = call1(c, nano, "divmod", Value::fix(1))?;
    ps.set(2, c.ary_get(dm, 1));
    let whole = c.ary_get(dm, 0);
    let whole = num_to_long(c, whole)?;
    let (usec, nsec) = (whole / 1000, whole % 1000);
    ps.set(2, call1(c, ps.get(2), "+", Value::fix(nsec))?);
    let max_year = 1900 + 0xffff;
    let yv = ps.get(1);
    let (year, ext) = if yv.is_fixnum() && (1900..=max_year).contains(&yv.as_fix()) { (yv.as_fix(), NIL) }
        else if call1(c, yv, ">", Value::fix(max_year))?.truthy() { (max_year, call1(c, ps.get(1), "-", Value::fix(max_year))?) }
        else { (1900, call1(c, Value::fix(1900), "-", ps.get(1))?) };
    f[0] = year;
    let p: u32 = 1 << 31 | (utc as u32) << 30 | ((f[0] - 1900) as u32) << 14 | ((f[1] - 1) as u32) << 10 | (f[2] as u32) << 5 | f[3] as u32;
    let sw: u32 = (f[4] as u32) << 26 | (f[5] as u32) << 20 | usec as u32;
    let mut buf = p.to_le_bytes().to_vec();
    buf.extend_from_slice(&sw.to_le_bytes());
    if ext != NIL {
        let big = c.to_big(ext);
        let mut yb: Vec<u8> = big.mag.iter().flat_map(|w| w.to_le_bytes()).collect();
        while yb.len() > 1 && *yb.last().unwrap() == 0 { yb.pop(); }
        if yb.len() > 4 { let ys = crate::builtins::kernel::inspect_str(c, ps.get(1))?; return arg_err(c, format!("year too {} to marshal: {} UTC", if year == 1900 { "small" } else { "big" }, ys)); }
        w_long(&mut buf, yb.len() as i64);
        buf.extend(yb);
    }
    ps.set(3, c.str_from_vec_enc(buf, ENC_BINARY));
    // the receiver's ivars are read again by index: setting an ivar may collect
    let mut i = 0;
    while let Some(&(n, x)) = ivar_list(c, ps.get(5)).get(i) { if sym_bytes(n).starts_with(b"@") { ivar_set_raw(c, ps.get(3), n, x); } i += 1; }
    let (num, den) = if crate::builtins::rational::is_rational(c, ps.get(2)) { crate::builtins::rational::rat_parts(c, ps.get(2)) } else { (ps.get(2), Value::fix(1)) };
    ps.set(6, num); ps.set(7, den);
    if ps.get(6) != Value::fix(0) {
        ivar_set_raw(c, ps.get(3), intern(b"nano_num"), ps.get(6));
        ivar_set_raw(c, ps.get(3), intern(b"nano_den"), ps.get(7));
    }
    if nsec != 0 {
        let mut sm = vec![(((nsec / 100) << 4) | (nsec / 10 % 10)) as u8];
        let b1 = ((nsec % 10) << 4) as u8;
        if b1 != 0 { sm.push(b1); }
        let smv = c.str_from_vec_enc(sm, ENC_BINARY);
        ivar_set_raw(c, ps.get(3), intern(b"submicro"), smv);
    }
    if !utc {
        ps.set(4, call0(c, ps.get(5), "utc_offset")?);
        let dm = call1(c, ps.get(4), "divmod", Value::fix(1))?;
        let off = if c.ary_get(dm, 1) == Value::fix(0) { c.ary_get(dm, 0) } else { ps.get(4) };
        ivar_set_raw(c, ps.get(3), intern(b"offset"), off);
    }
    // a zone object by its #name (NoMethodError without one)
    let mut zone = call0(c, ps.get(5), "zone")?;
    if zone != NIL && !is_string(zone) { zone = call0(c, zone, "name")?; }
    else if is_string(zone) && is_ascii(c.str_bytes(zone)) { zone = c.str_copy_enc(zone, ENC_ASCII); }
    ivar_set_raw(c, ps.get(3), intern(b"zone"), zone);
    Ok(ps.get(3))
}

// the ivars taken off the String are held only here: slots nano_num nano_den submicro offset zone year ns t
cfa!(time_load, |c, a, _b| {
    let str = expect_str(c, a.arg(0).v(c))?;
    c.park(9, |c, p| {
        p.set(8, str);
        for (i, n) in [&b"nano_num"[..], b"nano_den", b"submicro", b"offset", b"zone", b"year"].into_iter().enumerate() { p.set(i, ivar_remove(c, p.get(8), intern(n)).unwrap_or(NIL)); }
        time_load_p(c, a, p)
    })
});
fn time_load_p(c: &mut Ctx, a: Args<'_>, ps: crate::gc::Park<'_>) -> RV {
    let (zone, year_iv) = (ps.get(4), ps.get(5));
    let mut offset = ps.get(3);
    if offset != NIL && !(is_integer(offset) || crate::builtins::rational::is_rational(c, offset)) { offset = NIL; ps.set(3, NIL); }
    let b = c.str_bytes(ps.get(8)).to_vec();
    if b.len() < 8 { return type_err(c, "marshaled time format differ"); }
    let p = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let sw = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    if p & (1 << 31) == 0 {
        offset = NIL;
        let t = funcall(c, a.recv().v(c), intern(b"at"), &[Value::fix(p as i64), Value::fix(sw as i64)], std::ptr::null())?;
        ps.set(7, t);
    } else {
        let p = p & !(1 << 31);
        let gmt = (p >> 30) & 1 != 0;
        ps.set(5, if year_iv != NIL { year_iv } else { Value::fix(((p >> 14) & 0xffff) as i64 + 1900) });
        if b.len() > 8 {
            // only reads bytes: the slots stay nil
            let nils = [Slot::nil_unrooted(), Slot::nil_unrooted(), Slot::nil_unrooted(), Slot::nil_unrooted()]; // slot-audit: only read, never stored to
            let mut l = Loader { src: &nils[0], data: b[8..].to_vec(), io: false, readable: 0, buf: vec![], boff: 0, pos: 0, syms: vec![], objs: &nils[1], partial: &nils[2], proc_: &nils[3], freeze: false };
            let ys = l.long(c)?;
            if ys < 0 || ys as usize > l.data.len() - l.pos { return type_err(c, "marshaled time format differ"); }
            let mut ext: i64 = 0;
            for (i, &x) in l.data[l.pos..l.pos + ys as usize].iter().enumerate().take(8) { ext |= (x as i64) << (8 * i); }
            let year = ps.get(5);
            ps.set(5, if year == Value::fix(1900) { call1(c, year, "-", Value::fix(ext))? } else { call1(c, year, "+", Value::fix(ext))? });
        }
        let mut mon = ((p >> 10) & 0xf) as i64;
        if mon >= 12 { mon -= 12; ps.set(5, call1(c, ps.get(5), "+", Value::fix(1))?); }
        let (mday, hour) = (((p >> 5) & 0x1f) as i64, (p & 0x1f) as i64);
        let (min, sec, usec) = (((sw >> 26) & 0x3f) as i64, ((sw >> 20) & 0x3f) as i64, (sw & 0xfffff) as i64);
        let mut ns = Value::fix(usec * 1000);
        if ps.get(0) != NIL {
            let q = call1(c, ps.get(0), "quo", ps.get(1))?;
            ns = call1(c, ns, "+", q)?;
        } else if is_string(ps.get(2)) {
            let sm = c.str_bytes(ps.get(2)).to_vec();
            let mut n = 0i64;
            let d = |x: u8| (x < 10).then_some(x as i64);
            if let Some(&b0) = sm.first() { if let (Some(h), Some(l)) = (d(b0 >> 4), d(b0 & 0xf)) { n = h * 100 + l * 10; if let Some(&b1) = sm.get(1) { if let Some(x) = d(b1 >> 4) { n += x; } } } }
            ns = Value::fix(usec * 1000 + n);
        }
        ps.set(6, ns);
        let base = funcall(c, a.recv().v(c), intern(b"utc"), &[ps.get(5), Value::fix(mon + 1), Value::fix(mday), Value::fix(hour), Value::fix(min), Value::fix(sec)], std::ptr::null())?;
        let secs = call0(c, base, "to_i")?;
        let t = funcall(c, a.recv().v(c), intern(b"at"), &[secs, ps.get(6), sym_value("nsec")], std::ptr::null())?;
        ps.set(7, t);
        if gmt { call0(c, ps.get(7), "utc")?; offset = NIL; }
    }
    if offset != NIL { call1(c, ps.get(7), "localtime", ps.get(3))?; }
    if zone != NIL { crate::builtins::time::mload_zone(c, ps.get(7), ps.get(4))?; }
    // the String (slot 8) and the Time (slot 7) are read again at each step: setting an ivar may collect
    let mut i = 0;
    while let Some(&(n, x)) = ivar_list(c, ps.get(8)).get(i) { ivar_set_raw(c, ps.get(7), n, x); i += 1; }
    Ok(ps.get(7))
}

/// Defines Marshal and returns it (boot).
pub fn init(c: &mut Ctx) -> Value {
    let m = Fixed::class(define_module(c, "Marshal")).get();
    define_module_function(c, m, "dump", m_dump, -1);
    // marshal.rb: singleton methods only
    define_singleton_cfunc(c, m, "load", m_load, -1);
    let ms = singleton_class(c, m);
    crate::builtins::object::alias_builtin(c, ms, "restore", "load");
    const_set(c, m, intern(b"MAJOR_VERSION"), Value::fix(4));
    const_set(c, m, intern(b"MINOR_VERSION"), Value::fix(8));
    m
}
/// Time's marshal hooks (boot, after Time is defined).
pub fn init_time(c: &mut Ctx, t: Value) {
    define_private_cfunc(c, t, "_dump", time_dump, -1);
    let st = singleton_class(c, t);
    define_private_cfunc(c, st, "_load", time_load, 1);
}
