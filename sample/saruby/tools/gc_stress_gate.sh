#!/bin/bash
# gc_stress_gate.sh: the t/hand corpus (and bench/*.rb) under interval GC stress; see --help.
usage() {
cat <<'EOF'
gc_stress_gate.sh --trees DIR [options]

Runs every corpus file under GC stress at an interval (koruby's `make test-gc`) and compares it with the SAME binary
without stress.  Needs one gc_check build per backend, each run from the tree it was built in (AOT needs the tree):
  DIR/<backend>/sample/saruby/saruby      backend = marksweep | copy | copy_gen
  (make GC=<backend> FEATURES=gc_check in sample/saruby, from a clean `git archive` of the commit)

Definitions
  stress interval n   SARUBY_GC_STRESS=n: a collection at every n-th allocation (n=1: every allocation, far too slow
                      for the corpus).  Takes effect after the VM has booted.
  PURGE               every collection maps a fresh region and unmaps the old one, so a stale pointer faults for sure.
                      FEATURES=gc_check turns it on for the copy backends; marksweep has none (dead slots are poisoned).
  fail                the stress run's output (stdout+stderr, addresses/pids/work paths normalised) or exit status
                      differs from the no-stress run, or it died on a signal / abort / panic.
  slow                the stress run hit its time limit.  Listed apart: it is not a failure.
  base-bad            the no-stress run itself timed out / died, or two no-stress runs differ from each other
                      (threads, time, ...): the file proves nothing, it is excluded and listed.
  class               fail is classified by its first identifying line: collector abort ("a visited slot holds"),
                      VERIFY_WB, Rust panic message, signal, else "output differs"; a diff in a file whose source
                      uses GC.count / ObjectSpace / finalizers / WeakRef / GC.stat ... is "depends on GC timing (expected)"
                      (a crash is never put there).

Configurations (each is proved first: GC.count delta shows a collection every n allocations, banner where the
backend prints one; a configuration whose proof fails is aborted)
  A  marksweep, gc_check:  stress 64 and 17.  Proves the mark/sweep roots survive a collection at arbitrary points.
  B  copy, gc_check (PURGE): stress 64 and 17.  Proves precise roots under a moving collector: a missed root faults.
  C  copy_gen, gc_check (PURGE): stress 64, 17; 64 with ARO_GC_MAJOR_EVERY=1 (every collection a major: a minor never
                      traces the old generation); 64 with ARO_GC_VERIFY_WB=report (counts stores without a write barrier).
Modes
  plain   --plain, the whole corpus.
  aot     bake without stress (--aot-compile, own --code-store per file), run the baked code under stress; every
          --aot-step-th corpus file (default 8).
  bench   as aot, for rubyharness/bench/*.rb.

  --precise-all      NOT part of A/B/C (those all scan the machine stack: the mostly-copying setup).  Runs ONE configuration, P:
                     a `make GC=copy FEATURES="gc_check precise"` build in TREES/copy_precise, with SARUBY_GC_PRECISE_ALL=1
                     (no machine-stack scan) and stress at the first --intervals value (default 64), --plain only.  Prints
                     pass / crash / differ / timeout counts and writes OUT/P-plain/pa.pass.txt, the files that PASS with no
                     stack scan (pass = same output and exit status as the same binary without stress and without PRECISE_ALL).
                     No address-space limit is set (the copy build reserves ~129 GiB; never use `prlimit --as`).
                     Use --step N to run every N-th file.
Options
  --trees DIR        build trees (required)         --out DIR        results (default ./gc_stress_out)
  --config A,B,C     which configurations (default A,B,C)
  --modes plain,aot,bench                           (default plain,aot,bench)
  --intervals "64 17"   override the interval list of every configuration (the C extras stay)
  --corpus DIR (~/ruby/rubyharness/t/hand)   --bench DIR (~/ruby/rubyharness/bench)
  --step N           plain mode: every N-th file (default 1 = all)   --aot-step N (default 8)
  --jobs N           parallelism (default 4)
  --t-plain S (60)  --t-bake S (300)  --t-aot S (60)  --t-stress S (default: --t-plain)
  --min-mem-gb G     pause when MemAvailable is below G (default 6)
  --proof-only       only the proofs
  --resume           keep OUT/<cfg>-<mode> and skip the files already in its done.list (after an ABORT / kill)
Low memory (MemAvailable < --min-mem-gb) pauses the workers until it recovers (checked every 60 s).
Output: one summary line per (configuration, mode, variant) and the failing-file lists in OUT/<cfg>-<mode>/*.fail.txt.
A configuration is stopped when more than half of its first 100+ files fail.
Excluded files: *_tmp_*.rb, *.tmp.rb, gem_w19_core_fixes_1027, cruby_test_ruby_fixes_1017, proc_marshal_compat_1018,
huge_index_count_1126, range_nmin_stream_1125 (memory runaways / never end).
EOF
}
HERE="$(cd "$(dirname "$0")" && pwd)"
TREES=""; OUT="$PWD/gc_stress_out"; CONFIGS="A,B,C"; MODES="plain,aot,bench"; INTERVALS="64 17"
CORPUS="$HOME/ruby/rubyharness/t/hand"; BENCH="$HOME/ruby/rubyharness/bench"
STEP=1; ASTEP=8; JOBS=4; TP=60; TBAKE=300; TAOT=60; TSTRESS=""; MINMEM=6; PROOF_ONLY=""; RESUME=""; PRECISE=""
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0;;
    --trees) TREES="$2"; shift 2;; --out) OUT="$2"; shift 2;; --config) CONFIGS="$2"; shift 2;;
    --modes) MODES="$2"; shift 2;; --intervals) INTERVALS="$2"; shift 2;;
    --corpus) CORPUS="$2"; shift 2;; --bench) BENCH="$2"; shift 2;;
    --step) STEP="$2"; shift 2;; --aot-step) ASTEP="$2"; shift 2;; --jobs) JOBS="$2"; shift 2;;
    --t-plain) TP="$2"; shift 2;; --t-bake) TBAKE="$2"; shift 2;; --t-aot) TAOT="$2"; shift 2;; --t-stress) TSTRESS="$2"; shift 2;;
    --min-mem-gb) MINMEM="$2"; shift 2;; --proof-only) PROOF_ONLY=1; shift;; --resume) RESUME=1; shift;; --precise-all) PRECISE=1; shift;;
    *) echo "unknown option $1 (see --help)" >&2; exit 2;;
  esac
done
[ -n "$TREES" ] || { echo "--trees is required (see --help)" >&2; exit 2; }
[ -n "$TSTRESS" ] || TSTRESS="$TP"
[ -z "$PRECISE" ] || { CONFIGS=P; MODES=plain; }
mkdir -p "$OUT" || exit 2
OUT="$(cd "$OUT" && pwd)"
WORKROOT="$OUT/work"
EXCLUDE='gem_w19_core_fixes_1027|cruby_test_ruby_fixes_1017|proc_marshal_compat_1018|huge_index_count_1126|range_nmin_stream_1125'

memcheck() {
  local a; a=$(awk '/^MemAvailable:/ {print int($2/1048576)}' /proc/meminfo)
  [ "$a" -ge "$MINMEM" ] || { echo "STOP: MemAvailable ${a}G < ${MINMEM}G" >&2; exit 3; }
}

cfg_backend() { case "$1" in A) echo marksweep;; B) echo copy;; C) echo copy_gen;; P) echo copy_precise;; esac; }
cfg_variants() { # label=ENV,ENV ...
  local v="" i
  [ "$1" = P ] && { echo "pa=SARUBY_GC_STRESS=${INTERVALS%% *},SARUBY_GC_PRECISE_ALL=1"; return; }
  for i in $INTERVALS; do v="$v s$i=SARUBY_GC_STRESS=$i"; done
  [ "$1" = C ] && v="$v s64_major=SARUBY_GC_STRESS=64,ARO_GC_MAJOR_EVERY=1 s64_wbreport=SARUBY_GC_STRESS=64,ARO_GC_VERIFY_WB=report"
  echo "$v"
}

# prove <bin> <label> <env,env>: the stress is in effect (koruby's lesson: green without stress proves nothing)
prove() {
  local bin="$1" label="$2" envs="$3" n d0 d1 pd dd banner
  local pw="$OUT/proof_work"; rm -rf "${pw:?}"; mkdir -p "$pw"
  local prog='a = GC.count; 6400.times { Object.new }; print GC.count - a'
  d0=$(cd "$pw" && env X=1 timeout -s KILL 60 "$bin" --plain -e "$prog" 2>/dev/null)
  n=$(echo "$envs" | tr ',' '\n' | sed -n 's/^SARUBY_GC_STRESS=//p')
  d1=$(cd "$pw" && env ${envs//,/ } timeout -s KILL 120 "$bin" --plain -e "$prog" 2>/dev/null)
  local want=$((6400 / n / 2))
  if [ -z "$d1" ] || [ "$d1" -lt "$want" ] || [ "${d0:-999}" -ge "$want" ]; then
    echo "PROOF FAIL $label: GC.count delta over 6400 allocations: no stress=${d0:-?}, $envs=${d1:-?} (need >= $want)"; return 1
  fi
  banner=$(cd "$pw" && env ${envs//,/ } ASTRO_GC_BANNER=1 timeout -s KILL 60 "$bin" --plain -e 0 2>&1 | grep -m1 '^saruby gc=')
  if [ -n "$banner" ]; then
    [[ "$banner" == *"stress=$n "* ]] || { echo "PROOF FAIL $label: banner says '$banner'"; return 1; }
    case "$bin" in */copy*/*) [[ "$banner" == *"purge=true"* ]] || { echo "PROOF FAIL $label: PURGE not on: $banner"; return 1; };; esac
  fi
  if [[ "$envs" == *SARUBY_GC_PRECISE_ALL=1* ]]; then
    [[ "$banner" == *"precise_all=true"* ]] || { echo "PROOF FAIL $label: banner does not say precise_all=true: ${banner:-none}"; return 1; }
  fi
  if [[ "$envs" == *ARO_GC_MAJOR_EVERY=1* ]]; then
    dd=$(cd "$pw" && env ${envs//,/ } timeout -s KILL 120 "$bin" --plain -e 'a = GC.stat[:major_gc_count]; 6400.times { Object.new }; print GC.stat[:major_gc_count] - a' 2>/dev/null)
    [ -n "$dd" ] && [ "$dd" -ge "$want" ] || { echo "PROOF FAIL $label: major GCs over 6400 allocations: ${dd:-?} (need >= $want)"; return 1; }
    banner="$banner majors=$dd"
  fi
  echo "PROOF OK $label: collections over 6400 allocations: $d0 -> $d1 (n=$n); banner: ${banner:-none (this backend prints none)}"
  rm -rf "${pw:?}"
}

filelist() { # <dir> <step> -> list file
  local dir="$1" step="$2"
  ls "$dir"/*.rb | grep -Ev "_tmp_|\.tmp\.rb$|/($EXCLUDE)\.rb$" | awk -v s="$step" '(NR - 1) % s == 0'
}

HB_PID=""
stop_hb() { [ -n "$HB_PID" ] || return 0; kill $(ps -o pid= --ppid "$HB_PID") "$HB_PID" 2>/dev/null; HB_PID=""; }
trap stop_hb EXIT

run_set() { # <cfg> <backend> <bin> <mode> <listfile>
  local cfg="$1" be="$2" bin="$3" mode="$4" list="$5" res="$OUT/$1-$4" total
  if [ -n "$RESUME" ]; then rm -f "$res/ABORT" "$res/PAUSE"; else rm -rf "${res:?}"; fi
  mkdir -p "$res" "$WORKROOT"
  total=$(wc -l < "$list")
  local gm=plain; [ "$mode" != plain ] && gm=aot
  local variants; variants="$(cfg_variants "$cfg")"
  if [ "$gm" = aot ]; then   # the first bake in a tree builds shared pieces: parallel first bakes fail ("bake failed")
    mkdir -p "$WORKROOT/warm" && echo 'puts 1' > "$WORKROOT/warm/w.rb" && ( cd "$WORKROOT/warm" && timeout -s KILL "$TBAKE" "$bin" --aot-compile -q --code-store cs w.rb > /dev/null 2>&1 < /dev/null )
    rm -rf "${WORKROOT:?}/warm"
  fi
  echo "RUN $cfg ($be) mode=$mode files=$total variants: $variants  $(date '+%F %T') load: $(cut -d' ' -f1-3 /proc/loadavg)"
  # heartbeat; also the stop conditions: more than half of 100+ files failing, or low memory -> ABORT marker (workers skip the rest)
  ( while :; do
      sleep 60
      echo "  heartbeat $cfg-$mode: $(wc -l < "$res/done.list" 2>/dev/null || echo 0)/$total files done $(date '+%T')"
      for v in $variants; do
        v="${v%%=*}"
        nrun=$(wc -l < "$res/$v.tsv" 2>/dev/null || echo 0); nfail=$(grep -c "	fail	" "$res/$v.tsv" 2>/dev/null)
        if [ "$nrun" -ge 100 ] && [ $((nfail * 2)) -gt "$nrun" ]; then echo "ESCALATE $cfg-$mode-$v: $nfail of $nrun files fail; configuration stopped"; touch "$res/ABORT"; fi
      done
      a=$(awk '/^MemAvailable:/ {print int($2/1048576)}' /proc/meminfo)
      if [ "$a" -lt "$MINMEM" ]; then [ -e "$res/PAUSE" ] || echo "PAUSE: MemAvailable ${a}G < ${MINMEM}G (workers wait)"; touch "$res/PAUSE"; else rm -f "$res/PAUSE"; fi
    done ) &
  HB_PID=$!
  memcheck
  GS_RESUME="$RESUME" GS_BIN="$bin" GS_MODE="$gm" GS_WORK="$WORKROOT/$cfg-$mode" GS_RES="$res" GS_VARIANTS="$variants" \
    GS_T_PLAIN="$TP" GS_T_BAKE="$TBAKE" GS_T_AOT="$TAOT" GS_T_STRESS="$TSTRESS" \
    xargs -P "$JOBS" -n 1 "$HERE/gc_stress_one.sh" < "$list"
  stop_hb
  [ -e "$res/ABORT" ] && echo "ABORTED $cfg-$mode (see the line above): the numbers below cover the files run before the stop"
  mkdir -p "$WORKROOT/$cfg-$mode"; rm -rf "${WORKROOT:?}/$cfg-$mode"
  echo "SUMMARY $cfg ($be) mode=$mode  $(date '+%F %T')"
  ruby "$HERE/gc_stress_summarize.rb" "$res"
}

echo "gc_stress_gate: commit tree $TREES; load $(cut -d' ' -f1-3 /proc/loadavg); jobs=$JOBS; $(date '+%F %T %Z')"
T0=$(date +%s)
for cfg in ${CONFIGS//,/ }; do
  be=$(cfg_backend "$cfg"); bin="$TREES/$be/sample/saruby/saruby"
  [ -x "$bin" ] || { echo "missing binary $bin" >&2; exit 2; }
  ok=1
  for v in $(cfg_variants "$cfg"); do
    prove "$bin" "$cfg-${v%%=*}" "${v#*=}" || ok=0
  done
  [ "$ok" = 1 ] || { echo "ESCALATE: stress not shown in effect for configuration $cfg; skipped"; continue; }
  [ -z "$PROOF_ONLY" ] || continue
  for mode in ${MODES//,/ }; do
    L="$OUT/files-$cfg-$mode.txt"
    case "$mode" in
      plain) filelist "$CORPUS" "$STEP" > "$L";;
      aot) filelist "$CORPUS" "$ASTEP" > "$L";;
      bench) ls "$BENCH"/*.rb > "$L";;
      *) echo "unknown mode $mode" >&2; exit 2;;
    esac
    run_set "$cfg" "$be" "$bin" "$mode" "$L"
  done
done
echo "gc_stress_gate END wall=$(( $(date +%s) - T0 ))s $(date '+%F %T %Z')"
