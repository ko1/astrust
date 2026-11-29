// String#encode / #encode! and Encoding::Converter on the engine in econv.rs (CRuby's
// transcode.c from str_transcode0 / transcode_loop down to econv_*), and the attributes of
// Encoding::InvalidByteSequenceError / UndefinedConversionError.
#![forbid(unsafe_code)]
use crate::array::*;
use crate::builtins::econv::{self as ev, Econv, Res};
use crate::builtins::encoding as en;
use crate::builtins::misc::REnc;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::string::*;
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;
use crate::args::Rooted;
use crate::{cfa, cfa_pairs};

/// Encoding id of a transcoder-side name (case-insensitive, aliases too).
pub fn enc_id(name: &str) -> Option<u8> { if name.is_empty() { None } else { en::find_enc(name.as_bytes()) } }
fn encobj(c: &Ctx, name: &str) -> Value { match enc_id(name) { Some(e) => en::encoding_value(c, e), None => NIL } }

/// rb_str_dump of a binary string.
pub fn dump_bin(v: &[u8]) -> String {
    let mut out = String::from("\"");
    for (i, &x) in v.iter().enumerate() {
        match x {
            b'"' => out.push_str("\\\""), b'\\' => out.push_str("\\\\"), b'\n' => out.push_str("\\n"), b'\t' => out.push_str("\\t"), b'\r' => out.push_str("\\r"),
            0x0c => out.push_str("\\f"), 0x0b => out.push_str("\\v"), 0x08 => out.push_str("\\b"), 0x07 => out.push_str("\\a"), 0x1b => out.push_str("\\e"),
            b'#' if matches!(v.get(i + 1), Some(b'$' | b'@' | b'{')) => out.push_str("\\#"),
            0x20..=0x7e => out.push(x as char),
            _ => out.push_str(&format!("\\x{:02X}", x)),
        }
    }
    out.push('"');
    out
}

// ---- exceptions ---------------------------------------------------------------------------------

fn set(c: &mut Ctx, e: Value, k: &[u8], v: Value) { ivar_set_raw(c, e, intern(k), v); }
fn attr(c: &Ctx, v: Value, k: &[u8]) -> Value { let x = ivar_get(c, v, intern(k)); if x == UNDEF { NIL } else { x } }

/// The conversion errors' messages are ASCII-8BIT in CRuby (rb_sprintf of dumped bytes).
fn bin_message(c: &mut Ctx, e: &crate::slots::Slot, msg: &str) { let m = c.str_new_enc(msg.as_bytes(), ENC_BINARY); ivar_set_raw(c, e.get(), crate::symbol::s::mesg, m); }
/// make_econv_exception: the exception for the last error, None if there was none.
// the exception parked while its message and attribute Strings are made
pub fn econv_exception(c: &mut Ctx, ec: &Econv) -> Option<Value> { c.park_low(1, |c, q| econv_exception_p(c, ec, &q)) }
fn econv_exception_p(c: &mut Ctx, ec: &Econv, q: &crate::gc::Park<'_>) -> Option<Value> {
    let le = &ec.last_error;
    let e = match le.result {
        Some(r @ (Res::InvalidByteSequence | Res::IncompleteInput)) => {
            let d = dump_bin(&le.error_bytes);
            let msg = if r == Res::IncompleteInput { format!("incomplete {} on {}", d, le.src) }
                      else if !le.readagain.is_empty() { format!("{} followed by {} on {}", d, dump_bin(&le.readagain), le.src) }
                      else { format!("{} on {}", d, le.src) };
            let e = make_exception(c, c.vm().c_invalid_byte_seq_error.get(), "");
            q.set(0, e);
            bin_message(c, q.slot(0), &msg);
            let b = c.str_new_enc(&le.error_bytes, ENC_BINARY);
            set(c, q.get(0), b"__tc_bytes", b);
            let ra = if r == Res::IncompleteInput || le.readagain.is_empty() { NIL } else { c.str_new_enc(&le.readagain, ENC_BINARY) };
            set(c, q.get(0), b"__tc_again", ra);
            set(c, q.get(0), b"__tc_incomplete", Value::bool(r == Res::IncompleteInput));
            q.get(0)
        }
        Some(Res::UndefinedConversion) => {
            let b = &le.error_bytes;
            let mut dumped = None;
            if le.src == "UTF-8" {
                if let Some(n) = en::utf8_precise(b) { if n == b.len() { dumped = Some(format!("U+{:04X}", decode_utf8(b, 0).0)); } }
            }
            let dumped = dumped.unwrap_or_else(|| dump_bin(b));
            let msg = if le.src == ec.sname && le.dst == ec.dname { format!("{} from {} to {}", dumped, le.src, le.dst) } else {
                let mut m = format!("{} to {} in conversion from {}", dumped, le.dst, ec.sname);
                for el in &ec.elems { if !ev::is_decorator(el.tc.tr) { m.push_str(" to "); m.push_str(el.tc.tr.dst); } }
                m
            };
            let e = make_exception(c, c.vm().c_undef_conv_error.get(), "");
            q.set(0, e);
            bin_message(c, q.slot(0), &msg);
            let ch = c.str_new_enc(b, enc_id(le.src).unwrap_or(ENC_BINARY));
            set(c, q.get(0), b"__tc_char", ch);
            q.get(0)
        }
        _ => return None,
    };
    // each name stored as soon as it is made (the second allocation could free the first)
    let _ = e;
    let sn = c.str_new_enc(le.src.as_bytes(), ENC_BINARY);
    set(c, q.get(0), b"__tc_src_name", sn);
    let dn = c.str_new_enc(le.dst.as_bytes(), ENC_BINARY);
    set(c, q.get(0), b"__tc_dst_name", dn);
    let (se, de) = (encobj(c, le.src), encobj(c, le.dst));
    if se != NIL { set(c, q.get(0), b"__tc_src", se); }
    if de != NIL { set(c, q.get(0), b"__tc_dst", de); }
    Some(q.get(0))
}
pub fn exc_source_encoding(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_src")) }
pub fn exc_destination_encoding(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_dst")) }
pub fn exc_source_encoding_name(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_src_name")) }
pub fn exc_destination_encoding_name(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_dst_name")) }
pub fn exc_error_bytes(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_bytes")) }
pub fn exc_readagain_bytes(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_again")) }
pub fn exc_incomplete_input(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_incomplete")) }
pub fn exc_error_char(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { Ok(attr(c, slf, b"__tc_char")) }

/// econv_description
fn description(sname: &str, dname: &str, ecflags: u32, mut m: String) -> String {
    let mut has = false;
    if !sname.is_empty() || !dname.is_empty() {
        if sname.is_empty() { m.push_str(dname); } else if dname.is_empty() { m.push_str(sname); } else { m.push_str(&format!("{} to {}", sname, dname)); }
        has = true;
    }
    if ecflags & (ev::NEWLINE_DECORATOR_MASK | ev::XML_TEXT_DECORATOR | ev::XML_ATTR_CONTENT_DECORATOR | ev::XML_ATTR_QUOTE_DECORATOR) != 0 {
        if has { m.push_str(" with "); }
        let mut pre = "";
        for (f, n) in [(ev::UNIVERSAL_NEWLINE_DECORATOR, "universal_newline"), (ev::CRLF_NEWLINE_DECORATOR, "crlf_newline"), (ev::CR_NEWLINE_DECORATOR, "cr_newline"),
                       (ev::LF_NEWLINE_DECORATOR, "lf_newline"), (ev::XML_TEXT_DECORATOR, "xml_text"), (ev::XML_ATTR_CONTENT_DECORATOR, "xml_attr_content"), (ev::XML_ATTR_QUOTE_DECORATOR, "xml_attr_quote")] {
            if ecflags & f != 0 { m.push_str(pre); m.push_str(n); pre = ","; }
        }
        has = true;
    }
    if !has { m.push_str("no-conversion"); }
    m
}
/// rb_econv_open_exc
pub fn open_exc(c: &mut Ctx, sname: &str, dname: &str, ecflags: u32) -> Esc {
    let m = description(sname, dname, ecflags, "code converter not found (".into()) + ")";
    raise_msg(c, c.vm().c_converter_not_found_error.get(), &m)
}

// ---- options ------------------------------------------------------------------------------------

/// The parts of an option hash the converter keeps (rb_econv_prepare_options' new hash).
#[derive(Clone, Copy, Default)]
pub struct Opts { pub replace: Option<Value>, pub fallback: Option<Value> }

fn sym_name(v: Value) -> String { String::from_utf8_lossy(crate::symbol::sym_bytes(v.as_sym())).into_owned() }
fn get(c: &mut Ctx, h: Value, k: &str) -> RV { crate::hash::hash_aref(c, h, sym_value(k)) }

/// econv_opts
pub fn econv_opts(c: &mut Ctx, h: Value, ecflags: u32) -> Result<u32, Esc> { crate::args::rooted(c, h, |c, h| econv_opts_r(c, h, ecflags)) }
fn econv_opts_r(c: &mut Ctx, h: &crate::slots::Slot, mut ecflags: u32) -> Result<u32, Esc> {
    let rep = sym_value("replace");
    let v = get(c, h.get(), "invalid")?;
    if v == rep { ecflags |= ev::INVALID_REPLACE; } else if v != NIL { return arg_err(c, "unknown value for invalid character option"); }
    let v = get(c, h.get(), "undef")?;
    if v == rep { ecflags |= ev::UNDEF_REPLACE; } else if v != NIL { return arg_err(c, "unknown value for undefined character option"); }
    if get(c, h.get(), "replace")? != NIL && ecflags & ev::INVALID_REPLACE == 0 { ecflags |= ev::UNDEF_REPLACE; }
    let v = get(c, h.get(), "xml")?;
    if v != NIL {
        if v == sym_value("text") { ecflags |= ev::XML_TEXT_DECORATOR | ev::UNDEF_HEX_CHARREF; }
        else if v == sym_value("attr") { ecflags |= ev::XML_ATTR_CONTENT_DECORATOR | ev::XML_ATTR_QUOTE_DECORATOR | ev::UNDEF_HEX_CHARREF; }
        else if v.is_sym() { return arg_err(c, format!("unexpected value for xml option: {}", sym_name(v))); }
        else { return arg_err(c, "unexpected value for xml option"); }
    }
    let mut nlflag = 0;
    let v = get(c, h.get(), "newline")?;
    if v != NIL {
        nlflag = 2;
        ecflags &= !ev::NEWLINE_DECORATOR_MASK;
        if v == sym_value("universal") { ecflags |= ev::UNIVERSAL_NEWLINE_DECORATOR; }
        else if v == sym_value("crlf") { ecflags |= ev::CRLF_NEWLINE_DECORATOR; }
        else if v == sym_value("cr") { ecflags |= ev::CR_NEWLINE_DECORATOR; }
        else if v == sym_value("lf") { ecflags |= ev::LF_NEWLINE_DECORATOR; }
        else if v.is_sym() { return arg_err(c, format!("unexpected value for newline option: {}", sym_name(v))); }
        else { return arg_err(c, "unexpected value for newline option"); }
    }
    let mut setflags = 0;
    for (k, f) in [("universal_newline", ev::UNIVERSAL_NEWLINE_DECORATOR), ("crlf_newline", ev::CRLF_NEWLINE_DECORATOR), ("cr_newline", ev::CR_NEWLINE_DECORATOR), ("lf_newline", ev::LF_NEWLINE_DECORATOR)] {
        let v = get(c, h.get(), k)?;
        if v.truthy() { setflags |= f; }
        if v != NIL { nlflag |= 1; }
    }
    match nlflag {
        1 => { ecflags &= !ev::NEWLINE_DECORATOR_MASK; ecflags |= setflags; }
        3 => if c.vm().verbose.get() == TRUE { crate::builtins::kernel::warn_str(c, "warning: :newline option precedes other newline options\n"); },
        _ => {}
    }
    Ok(ecflags)
}

/// rb_econv_prepare_options
pub fn prepare_options(c: &mut Ctx, h: Value, ecflags: u32) -> Result<(u32, Opts), Esc> {
    // q0 the options Hash, q1 the replacement's frozen copy: the lookups and conversions collect
    c.park(2, |c, q| {
        q.set(0, h);
        let ecflags = econv_opts_r(c, q.slot(0), ecflags)?;
        let v = get(c, q.get(0), "replace")?;
        if v != NIL {
            let s = expect_str(c, v)?;
            if !en::is_valid(c.str_enc(s), c.str_bytes(s)) {
                return crate::args::rooted(c, s, |c, s| {
                    let d = funcall(c, s.get(), intern(b"dump"), &[], std::ptr::null())?;
                    let d = String::from_utf8_lossy(c.str_bytes(d)).into_owned();
                    arg_err(c, format!("replacement string is broken: {} as {}", d, en::enc_name(c.str_enc(s.get()))))
                });
            }
            let f = c.str_copy(s);
            obj_set_flags(f, FL_FROZEN);
            q.set(1, f);
        }
        let mut o = Opts::default();
        let v = get(c, q.get(0), "fallback")?;
        if v != NIL {
            let fb = crate::args::rooted(c, v, |c, v| Ok(match crate::hash::check_hash(c, v.get())? {
                Some(hh) => Some(hh),
                None => { let v = v.get(); if is_proc(v) || is_method_obj(v) || respond_to(c, v, intern(b"[]"), false) { Some(v) } else { None } }
            }))?;
            o.fallback = fb;
        }
        if q.get(1) != NIL { o.replace = Some(q.get(1)); }
        Ok((ecflags, o))
    })
}
/// rb_econv_open_opts
pub fn open_opts(c: &Ctx, sname: &str, dname: &str, ecflags: u32, o: &Opts) -> Option<Econv> {
    let mut ec = Econv::open(sname, dname, ecflags)?;
    if let Some(r) = o.replace {
        let (b, e) = (c.str_bytes(r).to_vec(), en::enc_name(c.str_enc(r)));
        if !ec.set_replacement(&b, e) { return None; }
    }
    Some(ec)
}

// ---- transcode_loop / String#encode ---------------------------------------------------------------

/// transcode_loop: all of `src` converted; raises the conversion errors.
pub fn transcode_loop(c: &mut Ctx, src: &[u8], sname: &str, dname: &str, ecflags: u32, o: &Opts) -> Result<Vec<u8>, Esc> {
    transcode_loop_src(c, src, sname, dname, ecflags, o, None)
}
/// `source`: the String being encoded; a fallback that resizes it raises "string modified" (4.0.10).
/// The fallback and the source parked: each fallback call collects.
fn transcode_loop_src(c: &mut Ctx, src: &[u8], sname: &str, dname: &str, ecflags: u32, o: &Opts, source: Option<Value>) -> Result<Vec<u8>, Esc> {
    let source_len = source.map(|v| c.str_bytes(v).len());
    let Some(mut ec) = open_opts(c, sname, dname, ecflags, o) else { return Err(open_exc(c, sname, dname, ecflags)) };
    let max_output = ec.last_tc.map(|i| ec.elems[i].tc.tr.max_out as usize).unwrap_or(1);
    let has_fb = o.fallback.is_some();
    c.park(2, |c, q| {
        q.set(0, o.fallback.unwrap_or(NIL)); q.set(1, source.unwrap_or(NIL));
        let mut out = Vec::with_capacity(src.len() + 30);
        let mut cap = src.len() + 30;
        let mut ip = 0;
        loop {
            let ret = ec.convert(src, &mut ip, &mut out, cap, 0);
            if let (true, Res::UndefinedConversion) = (has_fb, ret) {
                let le = &ec.last_error;
                let rep = c.str_new_enc(&le.error_bytes.clone(), enc_id(le.src).unwrap_or(ENC_BINARY));
                let fb = q.get(0);
                let r = if is_hash(fb) { crate::hash::hash_aref(c, fb, rep)? }
                        else if is_proc(fb) || is_method_obj(fb) { funcall(c, fb, intern(b"call"), &[rep], std::ptr::null())? }
                        else { funcall_public(c, fb, intern(b"[]"), &[rep], std::ptr::null())? };
                if let Some(n) = source_len { if c.str_bytes(q.get(1)).len() != n { return err(c, c.vm().c_runtime_error.get(), "string modified"); } }
                let r = if r != NIL && r != UNDEF { Some(expect_str(c, r)?) } else { None };
                if let Some(r) = r {
                    let (b, e) = (c.str_bytes(r).to_vec(), en::enc_name(c.str_enc(r)));
                    if !ec.insert_output(&b, e) { return arg_err(c, "too big fallback string"); }
                    continue;
                }
            }
            match ret {
                Res::InvalidByteSequence | Res::IncompleteInput | Res::UndefinedConversion => {
                    let e = econv_exception(c, &ec).unwrap();
                    return Err(raise_exc(c, e));
                }
                Res::DestinationBufferFull => { cap = (out.len() + max_output) * 2; }
                _ => return Ok(out),
            }
        }
    })
}

/// enc_arg: (name, encoding) of an Encoding or a name.
fn enc_arg(c: &mut Ctx, v: Value) -> Result<(String, Option<u8>), Esc> {
    if let Some(e) = to_encoding_index(c, v) { return Ok((en::enc_name(e).to_string(), Some(e))); }
    let was_str = is_string(v);
    let s = expect_str(c, v)?;
    // rb_to_encoding_index converts with to_str too (v itself is not read again: it may have moved)
    if !was_str { if let Some(e) = to_encoding_index(c, s) { return Ok((en::enc_name(e).to_string(), Some(e))); } }
    let b = c.str_bytes(s);
    if b.contains(&0) { return arg_err(c, "string contains null byte"); }
    Ok((String::from_utf8_lossy(b).into_owned(), None))
}
/// rb_to_encoding_index
fn to_encoding_index(c: &mut Ctx, v: Value) -> Option<u8> {
    if let Some(e) = c.data::<REnc>(v) { return Some(e.id); }
    if !is_string(v) { return None; }
    if !en::ascii_compat(c.str_enc(v)) { return None; }
    en::find_enc(c.str_bytes(v))
}

/// The options of an encode call from their park slots (q0 replace, q1 fallback; nil: none).
fn opts_of(q: &crate::gc::Park<'_>) -> Opts {
    let some = |v: Value| if v == NIL { None } else { Some(v) };
    Opts { replace: some(q.get(0)), fallback: some(q.get(1)) }
}
/// str_transcode0: Ok(None) = unchanged (dup), Ok(Some((bytes or None = same bytes, enc))).
fn str_transcode0(c: &mut Ctx, slf: impl Rooted, pos: crate::args::Args<'_>, mut ecflags: u32, q: &crate::gc::Park<'_>) -> Result<Option<(Option<Vec<u8>>, u8)>, Esc> {
    if pos.len() > 2 { return argc_err(c, pos.len(), 0, 2); }
    let mut explicit_invalid = true;
    let arg1 = if pos.is_empty() {
        let a = match en::default_internal() { Some(e) => en::encoding_value(c, e), None => {
            if ecflags == 0 { return Ok(None); }
            en::encoding_value(c, c.str_enc(slf.v(c)))
        } };
        if ecflags & ev::INVALID_MASK == 0 { explicit_invalid = false; }
        ecflags |= ev::INVALID_REPLACE | ev::UNDEF_REPLACE;
        a
    } else { pos.arg(0).v(c) };
    let (dname, denc) = enc_arg(c, arg1)?;
    let src = match pos.get(1) { None => None, Some(v) => Some(enc_arg(c, v.v(c))?) };
    transcode1_r(c, slf, dname, denc, src, ecflags, explicit_invalid, q)
}
/// rb_str_encode(str, to, ecflags, ecopts) for IO's do_writeconv: the converted bytes, None when they stay as they are.
pub fn str_encode(c: &mut Ctx, slf: Value, dname: &str, ecflags: u32, o: &Opts) -> Result<Option<Vec<u8>>, Esc> {
    let o = *o;
    c.park(3, |c, q| {
        q.set(0, o.replace.unwrap_or(NIL)); q.set(1, o.fallback.unwrap_or(NIL)); q.set(2, slf);
        Ok(match transcode1_r(c, q.slot(2), dname.to_string(), enc_id(dname), None, ecflags, true, &q)? { Some((Some(b), _)) => Some(b), _ => None })
    })
}
/// str_transcode0 after its arguments are read: `src` is the given source encoding, if any; the options in `q`.
#[allow(clippy::too_many_arguments)]
fn transcode1_r(c: &mut Ctx, slf: impl Rooted, dname: String, denc: Option<u8>, src: Option<(String, Option<u8>)>, ecflags: u32, explicit_invalid: bool, q: &crate::gc::Park<'_>) -> Result<Option<(Option<Vec<u8>>, u8)>, Esc> {
    let arg2 = if src.is_some() { Some(()) } else { None };
    let (mut sname, mut senc) = match src { None => { let e = c.str_enc(slf.v(c)); (en::enc_name(e).to_string(), Some(e)) } Some(x) => x };
    let dencidx = denc;
    let mut src = c.str_bytes(slf.v(c)).to_vec();
    let (mut sn, mut dn) = (sname.clone(), dname.clone());
    if ecflags & (ev::NEWLINE_DECORATOR_MASK | ev::XML_TEXT_DECORATOR | ev::XML_ATTR_CONTENT_DECORATOR | ev::XML_ATTR_QUOTE_DECORATOR) == 0 {
        if senc.is_some() && senc == denc {
            if ecflags & ev::INVALID_MASK != 0 && explicit_invalid {
                let s2 = c.str_copy_enc(slf.v(c), senc.unwrap());
                let r = crate::builtins::string_methods::scrub_bytes(c, s2, q.get(0))?;
                return Ok(Some((r, senc.unwrap())));
            }
            return Ok(if arg2.is_none() { None } else { Some((None, senc.unwrap())) });
        }
        if let (Some(s), Some(d)) = (senc, denc) {
            if en::ascii_compat(s) && en::ascii_compat(d) && is_ascii(&src) { return Ok(Some((None, d))); }
        }
        if ev::enc_eq(&sname, &dname) { return Ok(if arg2.is_none() { None } else { denc.map(|d| (None, d)) }); }
    } else {
        if let (Some(s), Some(d)) = (senc, denc) {
            if !en::ascii_compat(s) && !en::ascii_compat(d) {
                src = transcode_loop(c, &src, &sname, "UTF-8", 0, &Opts::default()).unwrap_or(src);
                senc = Some(ENC_UTF8);
                sname = "UTF-8".into();
                sn = sname.clone();
            }
        }
        if ev::enc_eq(&sname, &dname) { sn = String::new(); dn = String::new(); }
    }
    let out = transcode_loop_src(c, &src, &sn, &dn, ecflags, &opts_of(q), Some(slf.v(c)))?;
    let _ = senc;
    Ok(Some((Some(out), dencidx.unwrap_or(ENC_BINARY))))
}

/// The options of an encode call (its keyword Hash `kw`, if any) into q0 / q1; the ecflags.
fn encode_opts(c: &mut Ctx, kw: Option<crate::args::Arg<'_>>, q: &crate::gc::Park<'_>) -> Result<u32, Esc> {
    let Some(h) = kw else { return Ok(0) };
    let (f, o) = prepare_options(c, h.v(c), 0)?;
    q.set(0, o.replace.unwrap_or(NIL)); q.set(1, o.fallback.unwrap_or(NIL));
    Ok(f)
}
/// The positional arguments and the keyword Hash of an encode call.
fn encode_split<'s>(c: &Ctx, a: crate::args::Args<'s>) -> (crate::args::Args<'s>, Option<crate::args::Arg<'s>>) {
    if kw_arg(c, &a.vals(c)).is_some() { (a.first_n(a.len() - 1), Some(a.arg(a.len() - 1))) } else { (a, None) }
}
cfa!(s_encode, |c, a, blk| {
    let (pos, kw) = encode_split(c, a);
    c.park(2, |c, q| {
        let f = encode_opts(c, kw, &q)?;
        let r = str_transcode0(c, a.recv(), pos, f, &q)?;
        let v = match r {
            None => c.str_copy(a.recv().v(c)),
            Some((None, e)) => c.str_copy_enc(a.recv().v(c), e),
            Some((Some(b), e)) => c.str_from_vec_enc(b, e),
        };
        let k = real_class_of(c, a.recv().v(c));
        if k != c.vm().c_string.get() { obj_set_klass(v, k); }
        Ok(v)
    })
});
cfa!(s_encode_bang, |c, a, blk| {
    check_frozen(c, a.recv().v(c))?;
    let (pos, kw) = encode_split(c, a);
    c.park(2, |c, q| {
        let f = encode_opts(c, kw, &q)?;
        match str_transcode0(c, a.recv(), pos, f, &q)? {
            None => {}
            Some((None, e)) => c.rstring_mut(a.recv().raw()).set_enc(e),
            Some((Some(b), e)) => { let r = c.rstring_mut(a.recv().raw()); r.set_bytes(b.into()); r.set_enc(e); }
        }
        Ok(a.recv().v(c))
    })
});
/// Convert bytes between two encodings with flags/options (for IO, JSON, ...): CRuby's
/// rb_str_encode path without the String-level shortcuts.
pub fn convert_bytes(c: &mut Ctx, src: &[u8], from: u8, to: u8, ecflags: u32, o: &Opts) -> Result<Vec<u8>, Esc> {
    let (mut sn, mut dn) = (en::enc_name(from).to_string(), en::enc_name(to).to_string());
    let deco = ecflags & ev::DECORATOR_MASK != 0;
    if from == to {
        if !deco {
            if ecflags & ev::INVALID_MASK != 0 {
                let s = c.str_new_enc(src, from);
                return Ok(crate::builtins::string_methods::scrub_bytes(c, s, o.replace.unwrap_or(NIL))?.unwrap_or_else(|| src.to_vec()));
            }
            return Ok(src.to_vec());
        }
        sn.clear(); dn.clear();
    }
    transcode_loop(c, src, &sn, &dn, ecflags, o)
}

// ---- Encoding::Converter ------------------------------------------------------------------------

pub struct REconv { ec: Option<Econv>, senc: Option<u8>, denc: Option<u8> }
impl RData for REconv {
    fn visit(&mut self, _m: &mut crate::gc::Visitor) {}
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    let k = c.vm().c_econv.get();
    if k != NIL && crate::builtins::inherits(c, klass, k) { return Ok(Some(c.alloc(klass, Body::Data(Box::new(REconv { ec: None, senc: None, denc: None }))))); }
    Ok(None)
}
/// check_econv
fn ecm(c: &mut Ctx, v: Value) -> Result<&mut REconv, Esc> {
    if c.data::<REconv>(v).is_none_or(|r| r.ec.is_none()) { return type_err(c, "uninitialized encoding converter"); }
    Ok(c.data_mut::<REconv>(v).unwrap())
}
fn ec_of(c: &mut Ctx, v: Value) -> Result<&mut Econv, Esc> { Ok(ecm(c, v)?.ec.as_mut().unwrap()) }

fn to_i32(c: &mut Ctx, v: Value) -> Result<i64, Esc> { crate::builtins::numeric_methods::num_to_long(c, v) }

/// econv_args: (sname, dname, senc, denc, ecflags, opts)
#[allow(clippy::type_complexity)]
fn econv_args(c: &mut Ctx, a: &[Value]) -> Result<(String, String, Option<u8>, Option<u8>, u32, Opts), Esc> {
    let kw = kw_arg(c, a);
    let pos = if kw.is_some() { &a[..a.len() - 1] } else { a };
    if pos.len() < 2 || pos.len() > 3 { return argc_err(c, pos.len(), 2, 3); }
    // the two encodings parked (q0 / q1), and the options' Values (q2 / q3): the flags' #to_int, the options and
    // each #to_str run Ruby code
    let (p0, p1, p2) = (pos[0], pos[1], pos.get(2).copied());
    c.park(4, |c, q| {
        q.set(0, p0); q.set(1, p1);
        let (ecflags, o) = if let Some(f) = p2.filter(|&f| f != NIL) {
            if kw.is_some() { return argc_err(c, pos.len() + 1, 2, 3); }
            let f = to_int_val(c, f)?;
            (f as u32, Opts::default())
        } else if let Some(h) = kw { prepare_options(c, h, 0)? } else { (0, Opts::default()) };
        let (has_r, has_f) = (o.replace.is_some(), o.fallback.is_some());
        q.set(2, o.replace.unwrap_or(NIL)); q.set(3, o.fallback.unwrap_or(NIL));
        let one = |c: &mut Ctx, v: Value| -> Result<(String, Option<u8>), Esc> {
            match to_encoding_index(c, v) { Some(e) => Ok((en::enc_name(e).to_string(), Some(e))), None => { let s = expect_str(c, v)?; Ok((String::from_utf8_lossy(c.str_bytes(s)).into_owned(), None)) } }
        };
        let (sn, se) = one(c, q.get(0))?;
        let (dn, de) = one(c, q.get(1))?;
        let o = Opts { replace: has_r.then(|| q.get(2)), fallback: has_f.then(|| q.get(3)) };
        Ok((sn, dn, se, de, ecflags, o))
    })
}
fn to_int_val(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    if v.is_fixnum() { return Ok(v.as_fix()); }
    c.park(1, |c, q| {
        q.set(0, v);
        let i = funcall(c, q.get(0), intern(b"to_int"), &[], std::ptr::null())?;
        if !i.is_fixnum() { let s = crate::builtins::kernel::inspect_str(c, q.get(0))?; return type_err(c, format!("can't convert {} to Integer", s)); }
        Ok(i.as_fix())
    })
}

// parked: q0 self, q1 the convpath Array (each element's conversion runs Ruby code)
fn ec_initialize(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    c.park(2, |c, q| {
        q.set(0, slf);
        if c.data::<REconv>(q.get(0)).is_some_and(|r| r.ec.is_some()) { return type_err(c, "already initialized"); }
        let convpath = if a.len() == 1 { crate::array::check_array(c, a[0])? } else { None };
        let (ec, senc, denc) = if let Some(cp) = convpath {
            q.set(1, cp);
            let mut ec = Econv::empty();
            let (mut senc, mut denc) = (None, None);
            let mut sname = String::new();
            let mut dname = String::new();
            let mut first = true;
            let n = c.ary(q.get(1)).len();
            for i in 0..n {
                let elt = c.ary(q.get(1)).get(i).copied().unwrap_or(NIL);
                let (sn, dn, se, de) = if let Some(pair) = crate::array::check_array(c, elt)? {
                    if c.ary(pair).len() != 2 { return arg_err(c, "not a 2-element array in convpath"); }
                    let (p0, p1) = (c.ary(pair)[0], c.ary(pair)[1]);
                    let (sn, se) = enc_arg(c, p0)?;
                    let (dn, de) = enc_arg(c, p1)?;
                    (sn, dn, se, de)
                } else {
                    let s = expect_str(c, elt)?;
                    (String::new(), String::from_utf8_lossy(c.str_bytes(s)).into_owned(), None, None)
                };
                if sn.is_empty() {
                    let n = ec.elems.len();
                    if !ec.add_converter("", &dn, n) { return arg_err(c, format!("decoration failed: {}", dn)); }
                } else {
                    let j = ec.elems.len();
                    let path = ev::search_path(&sn, &dn);
                    let ok = match path { Some(p) => p.iter().all(|tr| { let n = ec.elems.len(); ec.add_converter(tr.src, tr.dst, n) }), None => false };
                    if !ok { return arg_err(c, format!("adding conversion failed: {} to {}", sn, dn)); }
                    if first { first = false; senc = se; sname = ec.elems[j].tc.tr.src.to_string(); }
                    denc = de;
                    dname = ec.elems[ec.elems.len() - 1].tc.tr.dst.to_string();
                }
            }
            if first { senc = None; denc = None; }
            ec.sname = sname; ec.dname = dname;
            (ec, senc, denc)
        } else {
            let (sn, dn, se, de, f, o) = econv_args(c, a)?;
            match open_opts(c, &sn, &dn, f, &o) { Some(ec) => (ec, se, de), None => return Err(open_exc(c, &sn, &dn, f)) }
        };
        let (senc, denc) = if ec.sname.is_empty() && ec.dname.is_empty() { (senc, denc) } else { (senc.or(enc_id(&ec.sname)), denc.or(enc_id(&ec.dname))) };
        *c.data_mut::<REconv>(q.get(0)).unwrap() = REconv { ec: Some(ec), senc, denc };
        Ok(q.get(0))
    })
}

fn ec_inspect(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV {
    let cname = class_path(c, real_class_of(c, slf));
    let s = match c.data::<REconv>(slf).and_then(|r| r.ec.as_ref()) {
        None => format!("#<{}: uninitialized>", cname),
        Some(ec) => description(&ec.sname, &ec.dname, ec.flags, format!("#<{}: ", cname)) + ">",
    };
    Ok(c.str_new_enc(s.as_bytes(), ENC_BINARY))
}
fn ec_convpath(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV {
    let items: Vec<(&'static str, &'static str)> = ec_of(c, slf)?.elems.iter().map(|e| (e.tc.tr.src, e.tc.tr.dst)).collect();
    // the result parked while each entry is made
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        for (s, d) in items {
            let v = if s.is_empty() { c.str_new_enc(d.as_bytes(), ENC_BINARY) } else { let (a, b) = (encobj(c, s), encobj(c, d)); c.ary_from_vec(vec![a, b]) };
            c.ary_push(q.get(0), v);
        }
        Ok(q.get(0))
    })
}
fn ec_source_encoding(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { let e = ecm(c, slf)?.senc; Ok(e.map(|e| en::encoding_value(c, e)).unwrap_or(NIL)) }
fn ec_destination_encoding(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV { let e = ecm(c, slf)?.denc; Ok(e.map(|e| en::encoding_value(c, e)).unwrap_or(NIL)) }

fn res_sym(r: Res) -> Value {
    sym_value(match r {
        Res::InvalidByteSequence => "invalid_byte_sequence", Res::IncompleteInput => "incomplete_input", Res::UndefinedConversion => "undefined_conversion",
        Res::DestinationBufferFull => "destination_buffer_full", Res::SourceBufferEmpty => "source_buffer_empty", Res::Finished => "finished", Res::AfterOutput => "after_output",
    })
}

/// econv_primitive_convert
fn ec_primitive_convert(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    let kw = kw_arg(c, a);
    let pos = if kw.is_some() { &a[..a.len() - 1] } else { a };
    if pos.len() < 2 || pos.len() > 5 { return argc_err(c, a.len(), 2, 5); }
    let g = |i: usize| pos.get(i).copied().unwrap_or(NIL);
    // parked: q0 self, q1 the input, q2 the output, q3..5 offset / size / flags, q6 the keywords — each
    // conversion below may run Ruby code
    c.park(7, |c, q| {
    for (i, v) in [slf, g(0), g(1), g(2), g(3), g(4), kw.unwrap_or(NIL)].into_iter().enumerate() { q.set(i, v); }
    ecm(c, q.get(0))?;
    let mut off: i64 = if q.get(3) == NIL { 0 } else { to_i32(c, q.get(3))? };
    let mut size: i64 = if q.get(4) == NIL { 0 } else { to_i32(c, q.get(4))? };
    let size_nil = q.get(4) == NIL;
    let flags = if q.get(5) != NIL {
        if q.get(6) != NIL { return argc_err(c, pos.len() + 1, 2, 5); }
        to_int_val(c, q.get(5))? as u32
    } else if q.get(6) != NIL {
        let mut f = 0;
        if get(c, q.get(6), "partial_input")?.truthy() { f |= ev::PARTIAL_INPUT; }
        if get(c, q.get(6), "after_output")?.truthy() { f |= ev::AFTER_OUTPUT; }
        f
    } else { 0 };
    let out_s = expect_str(c, q.get(2))?;
    q.set(2, out_s);
    let has_input = q.get(1) != NIL;
    if has_input { let i = expect_str(c, q.get(1))?; q.set(1, i); }
    c.str_modify(q.get(2))?;
    if has_input && q.get(1) == q.get(2) { return arg_err(c, "cannot convert into the source string"); }
    if size_nil {
        size = (c.str_len(q.get(2)).max(23)) as i64;
        if has_input { size = size.max(c.str_len(q.get(1)) as i64); }
    }
    let mut off_nil = q.get(3) == NIL;
    let res = loop {
        let output = q.get(2);
        if off_nil { off = c.str_len(output) as i64; }
        if off < 0 { return arg_err(c, "negative output_byteoffset"); }
        if (c.str_len(output) as i64) < off { return arg_err(c, "output_byteoffset too big"); }
        if size < 0 { return arg_err(c, "negative output_bytesize"); }
        if off.checked_add(size).is_none() { return arg_err(c, "output_byteoffset+output_bytesize too big"); }
        let src: Vec<u8> = if has_input { c.str_bytes(q.get(1)).to_vec() } else { vec![] };
        let mut out: Vec<u8> = c.str_bytes(output)[..off as usize].to_vec();
        let stop = off as usize + size as usize;
        let mut ip = 0;
        let res = ec_of(c, q.get(0))?.convert(&src, &mut ip, &mut out, stop, flags);
        c.rstring_mut(q.get(2)).set_bytes(out.into());
        if has_input && ip > 0 { c.str_modify(q.get(1))?.b.remove_front(ip); }
        if size_nil && res == Res::DestinationBufferFull { size = size.saturating_mul(2); off_nil = true; continue; }
        break res;
    };
    if let Some(d) = ecm(c, q.get(0))?.denc { c.rstring_mut(q.get(2)).set_enc(d); }
    Ok(res_sym(res))
    })
}

/// primitive_convert(q0's source q1, destination q2, nil, nil, flags) and its error / finished checks: q2.
#[inline(always)]
fn ec_convert_rest(c: &mut Ctx, q: &crate::gc::Park, flags: i64, finished_err: bool) -> RV {
    let r = ec_primitive_convert(c, q.get(0), &[q.get(1), q.get(2), NIL, NIL, Value::fix(flags)], Blk::NONE)?;
    if r == res_sym(Res::InvalidByteSequence) || r == res_sym(Res::UndefinedConversion) || r == res_sym(Res::IncompleteInput) {
        let ec = ec_of(c, q.get(0))?.clone();
        let e = econv_exception(c, &ec).unwrap();
        return Err(raise_exc(c, e));
    }
    if finished_err && r == res_sym(Res::Finished) { return arg_err(c, "converter already finished"); }
    Ok(q.get(2))
}
// parked: q0 self, q1 the source copy, q2 the destination (to_str and the allocations move self)
fn ec_convert(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    let src = a[0];
    c.park(3, |c, q| {
        q.set(0, slf);
        q.set(1, src);
        let s = expect_str(c, q.get(1))?;
        q.set(1, s);
        ecm(c, q.get(0))?;
        q.set(1, c.str_copy(q.get(1)));
        q.set(2, c.str_new_enc(b"", ENC_BINARY));
        ec_convert_rest(c, &q, ev::PARTIAL_INPUT as i64, true)
    })
}
fn ec_finish(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV {
    ecm(c, slf)?;
    c.park(3, |c, q| {
        q.set(0, slf);
        q.set(2, c.str_new_enc(b"", ENC_BINARY));
        ec_convert_rest(c, &q, 0, false)
    })
}
fn ec_primitive_errinfo(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV {
    let le = ec_of(c, slf)?.last_error.clone();
    let r = res_sym(le.result.unwrap_or(Res::SourceBufferEmpty));
    // [result, src, dst, error_bytes, readagain]: each String pushed into the parked Array as it is made
    c.park(1, |c, q| {
        q.set(0, c.ary_new_from(&[r]));
        if le.error_tc.is_none() { for _ in 0..4 { c.ary_push(q.get(0), NIL); } return Ok(q.get(0)); }
        for b in [le.src.as_bytes(), le.dst.as_bytes(), &le.error_bytes[..], &le.readagain[..]] { let x = c.str_new_enc(b, ENC_BINARY); c.ary_push(q.get(0), x); }
        Ok(q.get(0))
    })
}
fn ec_insert_output(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    c.park(1, |c, q| {
    q.set(0, slf);
    let s = expect_str(c, a[0])?;
    let ins = ec_of(c, q.get(0))?.insert_encoding();
    let to = enc_id(ins).unwrap_or(ENC_BINARY);
    let from = c.str_enc(s);
    let b = c.str_bytes(s).to_vec();
    let conv = if from == to || ins.is_empty() || en::ascii_compat(from) && en::ascii_compat(to) && is_ascii(&b) { b }
               else { transcode_loop(c, &b, en::enc_name(from), ins, 0, &Opts::default())? };
    if !ec_of(c, q.get(0))?.insert_output(&conv, ins) { return arg_err(c, "too big string"); }
    Ok(NIL)
    })
}
fn ec_putback(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    check_argc(c, a, 0, 1)?;
    c.park(1, |c, q| {
    q.set(0, slf);
    let max = match a.first() { Some(&m) if m != NIL => Some(to_i32(c, m)?), _ => None };
    let ec = ec_of(c, q.get(0))?;
    let pb = ec.putbackable();
    let n = match max { None => pb, Some(m) => (m.max(0) as usize).min(pb) };
    let v = ec.putback(n);
    let senc = ecm(c, q.get(0))?.senc;
    Ok(c.str_from_vec_enc(v, senc.unwrap_or(ENC_BINARY)))
    })
}
fn ec_last_error(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV {
    let ec = ec_of(c, slf)?.clone();
    Ok(econv_exception(c, &ec).unwrap_or(NIL))
}
fn ec_replacement(c: &mut Ctx, slf: Value, _a: &[Value], _b: Blk) -> RV {
    let (b, e) = ec_of(c, slf)?.replacement();
    Ok(c.str_from_vec_enc(b, enc_id(&e).unwrap_or(ENC_BINARY)))
}
fn ec_set_replacement(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    c.park(2, |c, q| {
    q.set(0, slf); q.set(1, a[0]);
    let s = expect_str(c, q.get(1))?;
    let (b, e) = (c.str_bytes(s).to_vec(), en::enc_name(c.str_enc(s)));
    if !ec_of(c, q.get(0))?.set_replacement(&b, e) { return err(c, c.vm().c_undef_conv_error.get(), "replacement character setup failed"); }
    Ok(q.get(1))
    })
}
fn ec_eq(c: &mut Ctx, slf: Value, a: &[Value], _b: Blk) -> RV {
    ecm(c, slf)?;
    let Some(o) = c.data::<REconv>(a[0]) else { return Ok(NIL) };
    let Some(e2) = o.ec.as_ref() else { return Ok(FALSE) };
    let e1 = c.data::<REconv>(slf).unwrap().ec.as_ref().unwrap();
    let same = e1.sname == e2.sname && e1.dname == e2.dname && e1.flags == e2.flags && e1.replacement == e2.replacement
        && e1.elems.len() == e2.elems.len() && e1.elems.iter().zip(&e2.elems).all(|(x, y)| std::ptr::eq(x.tc.tr, y.tc.tr));
    Ok(Value::bool(same))
}
fn ec_s_asciicompat_encoding(c: &mut Ctx, _s: Value, a: &[Value], _b: Blk) -> RV {
    let (n, _) = enc_arg(c, a[0])?;
    Ok(match ev::asciicompat_encoding(&n) { Some(r) => encobj(c, r), None => NIL })
}
fn ec_s_search_convpath(c: &mut Ctx, _s: Value, a: &[Value], _b: Blk) -> RV {
    let (sn, dn, _, _, f, _) = econv_args(c, a)?;
    let Some(path) = ev::search_path(&sn, &dn) else { return Err(open_exc(c, &sn, &dn, f)) };
    let Some(decos) = ev::decorator_names(f) else { return Err(open_exc(c, &sn, &dn, f)) };
    // new Arrays / Strings go into the parked result, not a Vec (docs/gc_moving.md 2.4); p1: the held-back last pair
    c.park(2, |c, p| {
        let out = c.ary_new();
        p.set(0, out);
        for tr in &path { let (x, y) = (encobj(c, tr.src), encobj(c, tr.dst)); let e = c.ary_new_from(&[x, y]); c.ary_push(p.get(0), e); }
        // decorate_convpath: decorators go before a last ASCII-incompatible encoder
        let hold = !decos.is_empty() && path.last().is_some_and(|t| t.asciicompat == 2);
        if hold { let l = c.ary_mut(p.get(0)).pop().unwrap_or(NIL); p.set(1, l); }
        for d in decos { let s = c.str_new_enc(d.as_bytes(), ENC_BINARY); c.ary_push(p.get(0), s); }
        if hold { c.ary_push(p.get(0), p.get(1)); }
        Ok(p.get(0))
    })
}

/// Encoding::Converter, defined on its first reference ("saruby/econv", builtins/prelude.rs).
pub fn init(c: &mut Ctx) {
    cfa_pairs!(s_encode, s_encode_bang);
    if c.vm().c_econv.get() != NIL { return; }
    let k = define_class_under(c, c.vm().c_encoding.get(), "Converter", c.vm().c_object.get());
    class_set_alloc(c, k, AllocKind::None);
    c.vm().c_econv.set(k);
    define_singleton_cfunc(c, k, "asciicompat_encoding", ec_s_asciicompat_encoding, 1);
    define_singleton_cfunc(c, k, "search_convpath", ec_s_search_convpath, -1);
    define_cfunc(c, k, "initialize", ec_initialize, -1);
    define_cfunc(c, k, "inspect", ec_inspect, 0);
    define_cfunc(c, k, "convpath", ec_convpath, 0);
    define_cfunc(c, k, "source_encoding", ec_source_encoding, 0);
    define_cfunc(c, k, "destination_encoding", ec_destination_encoding, 0);
    define_cfunc(c, k, "primitive_convert", ec_primitive_convert, -1);
    define_cfunc(c, k, "convert", ec_convert, 1);
    define_cfunc(c, k, "finish", ec_finish, 0);
    define_cfunc(c, k, "primitive_errinfo", ec_primitive_errinfo, 0);
    define_cfunc(c, k, "insert_output", ec_insert_output, 1);
    define_cfunc(c, k, "putback", ec_putback, -1);
    define_cfunc(c, k, "last_error", ec_last_error, 0);
    define_cfunc(c, k, "replacement", ec_replacement, 0);
    define_cfunc(c, k, "replacement=", ec_set_replacement, 1);
    define_cfunc(c, k, "==", ec_eq, 1);
    for (n, v) in [("INVALID_MASK", ev::INVALID_MASK), ("INVALID_REPLACE", ev::INVALID_REPLACE), ("UNDEF_MASK", ev::UNDEF_MASK), ("UNDEF_REPLACE", ev::UNDEF_REPLACE),
                   ("UNDEF_HEX_CHARREF", ev::UNDEF_HEX_CHARREF), ("PARTIAL_INPUT", ev::PARTIAL_INPUT), ("AFTER_OUTPUT", ev::AFTER_OUTPUT),
                   ("UNIVERSAL_NEWLINE_DECORATOR", ev::UNIVERSAL_NEWLINE_DECORATOR), ("LF_NEWLINE_DECORATOR", ev::LF_NEWLINE_DECORATOR),
                   ("CRLF_NEWLINE_DECORATOR", ev::CRLF_NEWLINE_DECORATOR), ("CR_NEWLINE_DECORATOR", ev::CR_NEWLINE_DECORATOR),
                   ("XML_TEXT_DECORATOR", ev::XML_TEXT_DECORATOR), ("XML_ATTR_CONTENT_DECORATOR", ev::XML_ATTR_CONTENT_DECORATOR),
                   ("XML_ATTR_QUOTE_DECORATOR", ev::XML_ATTR_QUOTE_DECORATOR)] {
        const_set(c, k, intern(n.as_bytes()), Value::fix(v as i64));
    }
}
