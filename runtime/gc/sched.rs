// gc_check only: forced-collection schedules and the failure bundle (docs/gc_moving.md "Schedule modes").
//   SARUBY_GC_AT=N | N1,N2,... | A-B    collect at these allocation ordinals (1-based, counted from boot; A-B = every one in it)
//   SARUBY_GC_RANDOM=seed:p/k           collect at ordinal n when splitmix64(seed ^ n * golden) % k < p (same run, same ordinals)
//   SARUBY_GC_MAJOR=1                   copy_gen: every collection is a major one
// A bad value aborts at boot: a schedule that silently does nothing would look like "no crash".
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;

struct Sched { ranges: Vec<(u64, u64)>, rand: Option<(u64, u64, u64)> }

static CFG: OnceLock<Sched> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static MAJOR: AtomicBool = AtomicBool::new(false);
static ORDINAL: AtomicU64 = AtomicU64::new(0);
static GCS: AtomicU64 = AtomicU64::new(0);

fn bad(name: &str, v: &str, why: &str) -> ! { eprintln!("saruby gc_check: bad {name}={v}: {why}"); std::process::exit(2) }

fn num(name: &str, whole: &str, s: &str) -> u64 { s.trim().parse().unwrap_or_else(|_| bad(name, whole, &format!("{s:?} is not a number"))) }

/// Read the env once, at boot (Gc::set_stress's caller).
pub fn init_from_env() {
    let at = std::env::var("SARUBY_GC_AT").ok();
    let rnd = std::env::var("SARUBY_GC_RANDOM").ok();
    let major = std::env::var("SARUBY_GC_MAJOR").ok();
    if let Some(m) = &major {
        match m.as_str() { "1" => MAJOR.store(true, Relaxed), "0" => {}, _ => bad("SARUBY_GC_MAJOR", m, "0 or 1") }
    }
    let mut ranges = vec![];
    if let Some(v) = &at {
        for part in v.split(',') {
            let (a, b) = match part.split_once('-') {
                Some((a, b)) => (num("SARUBY_GC_AT", v, a), if b.is_empty() { u64::MAX } else { num("SARUBY_GC_AT", v, b) }),
                None => { let n = num("SARUBY_GC_AT", v, part); (n, n) }
            };
            if a == 0 || b < a { bad("SARUBY_GC_AT", v, "ordinals start at 1 and a range is A-B with A <= B"); }
            ranges.push((a, b));
        }
    }
    let mut rand = None;
    if let Some(v) = &rnd {
        let (seed, d) = v.split_once(':').unwrap_or_else(|| bad("SARUBY_GC_RANDOM", v, "seed:p/k"));
        let (p, k) = d.split_once('/').unwrap_or_else(|| bad("SARUBY_GC_RANDOM", v, "seed:p/k"));
        let (seed, p, k) = (num("SARUBY_GC_RANDOM", v, seed), num("SARUBY_GC_RANDOM", v, p), num("SARUBY_GC_RANDOM", v, k));
        if k == 0 || p > k { bad("SARUBY_GC_RANDOM", v, "need 0 <= p <= k and k > 0"); }
        rand = Some((seed, p, k));
    }
    let on = at.is_some() || rnd.is_some();
    let watch = on || major.is_some() || std::env::var_os("SARUBY_GC_STRESS").is_some() || std::env::var_os("ASTRO_GC_STRESS").is_some();
    if on {
        let _ = CFG.set(Sched { ranges, rand });
        ACTIVE.store(true, Relaxed);
    }
    if watch { install_panic_hook(); }
}

#[inline(always)] pub fn active() -> bool { ACTIVE.load(Relaxed) }
#[inline(always)] pub fn major() -> bool { MAJOR.load(Relaxed) }
pub fn collected() { GCS.fetch_add(1, Relaxed); }
pub fn ordinal() -> u64 { ORDINAL.load(Relaxed) }

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// One allocation: take the next ordinal; true when the schedule says to collect here.
pub fn tick() -> bool {
    let n = ORDINAL.fetch_add(1, Relaxed) + 1;
    let Some(c) = CFG.get() else { return false };
    c.ranges.iter().any(|&(a, b)| a <= n && n <= b) || c.rand.is_some_and(|(seed, p, k)| mix(seed ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15)) % k < p)
}

fn env_or(name: &str) -> String { std::env::var(name).unwrap_or_else(|_| "-".into()) }

/// One machine-readable line to stderr: what failed and where in the allocation sequence, with the schedule and the file,
/// enough to replay (SARUBY_GC_AT=<ordinal> alone reproduces it only when one collection suffices: tools/gc_bisect.rb).
pub fn bundle(kind: &str) {
    let file = std::env::args().skip(1).find(|a| !a.starts_with('-')).unwrap_or_else(|| "-".into());
    eprintln!("GCSCHED-FAIL kind={kind} ordinal={} gcs={} stress={} at={} random={} major={} file={file}",
              ordinal(), GCS.load(Relaxed), env_or("SARUBY_GC_STRESS"), env_or("SARUBY_GC_AT"), env_or("SARUBY_GC_RANDOM"), major() as u8);
}

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| { prev(info); bundle("panic"); }));
}
