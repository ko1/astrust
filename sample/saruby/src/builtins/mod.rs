// Built-in classes: module registry (the boot sequence is boot.rs).
pub mod kernel;
pub mod object;
pub mod module;
pub mod proc;
pub mod exception;
pub mod numeric_methods;
pub mod string_methods;
pub mod symbol_methods;
pub mod array_methods;
pub mod hash_methods;
pub mod range_methods;
pub mod enumerator;
pub mod lazy;
pub mod sprintf;
pub mod io;
pub mod io_conv;
pub mod io_buffer;
pub mod io_console;
pub mod marshal;
pub mod strscan;
pub mod psych;
pub mod yaml_parser;
pub mod yaml_emitter;
pub mod bigdecimal;
pub mod json;
pub mod json_fpconv;
pub mod json_generator;
pub mod json_parser;
pub mod env;
pub mod extras;
pub mod thread;
pub mod ractor;
pub mod svar;
pub mod fiber_methods;
pub mod sys;
pub mod blop;
pub mod file;
pub mod process;
pub mod pty;
pub mod pack;
pub mod random;
pub mod binding;
pub mod prelude;
pub mod misc;
pub mod regexp_methods;
pub mod structs;
pub mod time;
pub mod math;
pub mod rational;
pub mod complex;
pub mod enum_native;
pub mod encoding;
pub mod stringio;
pub mod enc_tables;
pub mod case_tables;
pub mod crypt;
pub mod trans_tables;
pub mod econv;
pub mod transcode;
pub mod tracepoint;
pub mod digest;
pub mod etc;
pub mod syslog;
pub mod error_highlight;
pub mod syntax_suggest;
pub mod did_you_mean;
pub mod cgi_escape;
pub mod coverage;
pub mod objspace;
pub mod zlib;
pub mod zlib_check;
pub mod zlib_deflate;
pub mod zlib_inflate;
pub mod boot;
pub mod socket;
pub mod socket_consts;

pub use boot::{alloc_data, boot, dup_data, inherits, lazy_const, lazy_consts};

/// `f` (a cleanup that may allocate) runs while the pending raise (`esc` / `esc_val`) and the result `r` of the
/// guarded code sit in slots; afterwards `r` is returned read from its slot, and when `r` is an Err its raise
/// state is put back, unless `f` failed too and `r_wins` is false (the later error then stands).  The copies a
/// Rust local would hold go stale when `f` collects.  `f` is given the guarded code's value (the result, or the
/// raised exception) as it is when `f` starts.
pub fn after_cleanup<T>(c: &mut crate::vm::Ctx, r: crate::vm::RV, r_wins: bool, f: impl FnOnce(&mut crate::vm::Ctx, crate::value::Value) -> Result<T, crate::vm::Esc>) -> (crate::vm::RV, Result<T, crate::vm::Esc>) {
    let ek = c.esc;
    c.park_low(1, |c, q| {
        q.set(0, match &r { Ok(v) => *v, Err(_) => c.esc_val });
        let t = f(c, q.get(0));
        let r = match r { Ok(_) => Ok(q.get(0)), Err(e) => { if r_wins || t.is_ok() { c.esc = ek; c.esc_val = q.get(0); } Err(e) } };
        (r, t)
    })
}
