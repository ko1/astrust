#!/bin/bash
# test_gc.sh: koruby's `make test-gc` for saruby (`make test-gc` in sample/saruby).
# Every t/hand file runs on the end-state build (GC=copy FEATURES="gc_check precise no_stack_scan": PURGE on, no
# machine-stack scan) under interval GC stress and its output + exit status is compared with the SAME file on the
# default build without stress.  Plain (--plain) and AOT (baked without stress, the baked code run under stress).
#   same     identical output and exit status          differ    output or exit status differs (not a crash)
#   crash    collector abort / panic / stale / signal   timeout   hit the time limit (a slow file, not a failure)
#   base-bad the baseline itself timed out / crashed / differs between two runs: excluded, listed
# Exit status: 1 on any crash or if stress is not shown effective (GC.count must rise in a probe); 2 on usage / build error.
# Variants: one per interval in TEST_GC_INTERVALS (SARUBY_GC_STRESS=n) and per TEST_GC_MAJOR interval with
# ARO_GC_MAJOR_EVERY=1 (every collection a major).  PURGE is on in the gc_check copy build.
# Knobs (environment):
#   TEST_GC_DIR       output + build trees (default ~/ruby/var/test-gc)       TEST_GC_REV   commit to test (default HEAD)
#   TEST_GC_INTERVALS "64 17"   TEST_GC_MAJOR "64"   TEST_GC_MODES "plain aot"
#   TEST_GC_SAMPLE    N: run every N-th corpus file (default 1 = all; use e.g. 8 per merge)
#   TEST_GC_AOT_SAMPLE  AOT mode runs every N-th file (default 8: each file is baked twice, ~1 min a bake); at least SAMPLE
#   TEST_GC_JOBS      default nproc/2     TEST_GC_TIMEOUT per run, seconds (default 300)   TEST_GC_MEM per run (default 4G)
#   TEST_GC_CORPUS    default $RUBYHARNESS/t/hand     TEST_GC_REUSE=1  reuse the built trees in TEST_GC_DIR
#   TEST_GC_KEEP_TREES=1  keep the two build copies at the end (default: delete them, keep logs)
HERE="$(cd "$(dirname "$0")" && pwd)"
SARUBY_DIR="$(cd "$HERE/.." && pwd)"
REPO="$(cd "$SARUBY_DIR/../.." && pwd)"
DIR="${TEST_GC_DIR:-$HOME/ruby/var/test-gc}"
REV="${TEST_GC_REV:-HEAD}"
INTERVALS="${TEST_GC_INTERVALS:-64 17}"; MAJOR="${TEST_GC_MAJOR:-64}"; MODES="${TEST_GC_MODES:-plain aot}"
SAMPLE="${TEST_GC_SAMPLE:-1}"; ASAMPLE="${TEST_GC_AOT_SAMPLE:-8}"; [ "$ASAMPLE" -ge "$SAMPLE" ] || ASAMPLE="$SAMPLE"; TO="${TEST_GC_TIMEOUT:-300}"; MEM="${TEST_GC_MEM:-4G}"
JOBS="${TEST_GC_JOBS:-$(( $(nproc) / 2 ))}"; [ "$JOBS" -ge 1 ] || JOBS=1
CORPUS="${TEST_GC_CORPUS:-${RUBYHARNESS:-$HOME/ruby/rubyharness}/t/hand}"
EXCLUDE='gem_w19_core_fixes_1027|cruby_test_ruby_fixes_1017|proc_marshal_compat_1018|huge_index_count_1126|range_nmin_stream_1125'
[ "${1:-}" = --help ] && { sed -n 2,21p "$0"; exit 0; }
[ -d "$CORPUS" ] || { echo "test-gc: corpus $CORPUS not found" >&2; exit 2; }
mkdir -p "$DIR" || exit 2
DIR="$(cd "$DIR" && pwd)"
BASE="$DIR/base"; STR="$DIR/stress"; OUT="$DIR/out"; WORK="$DIR/work"
BASEBIN="$BASE/sample/saruby/saruby"; STRBIN="$STR/sample/saruby/saruby"

build() { # <tree> <make args...>: from a clean git archive (AOT needs the tree it was built in)
  local tree="$1"; shift
  if [ -z "${TEST_GC_REUSE:-}" ] || [ ! -x "$tree/sample/saruby/saruby" ]; then
    rm -rf "${tree:?}"; mkdir -p "$tree"
    git -C "$REPO" archive "$REV" | tar -x -C "$tree" || return 1
    make -C "$tree/sample/saruby" saruby "$@" > "$DIR/build-$(basename "$tree").log" 2>&1 || { echo "test-gc: build of $tree failed, see $DIR/build-$(basename "$tree").log" >&2; return 1; }
    local w; w=$(grep -c '^warning' "$DIR/build-$(basename "$tree").log")
    echo "build $(basename "$tree"): ok, warnings=$w"
  fi
}
echo "test-gc: rev $(git -C "$REPO" rev-parse --short "$REV"), corpus $CORPUS, jobs=$JOBS, timeout=${TO}s, sample=1/$SAMPLE, load $(cut -d' ' -f1-3 /proc/loadavg), $(date '+%F %T %Z')"
T0=$(date +%s)
build "$BASE" || exit 2
build "$STR" GC=copy FEATURES="gc_check" || exit 2   # copy => ROOTS = precise no_stack_scan

# variants
VARIANTS=""
for i in $INTERVALS; do VARIANTS="$VARIANTS s$i=SARUBY_GC_STRESS=$i"; done
for i in $MAJOR; do VARIANTS="$VARIANTS s${i}_major=SARUBY_GC_STRESS=$i,ARO_GC_MAJOR_EVERY=1"; done

# probe: the stress is in effect (GC.count rises) and PURGE is on; fails loudly otherwise
probe() { # <label> <env,env>
  local envs="$2" n d0 d1 want banner pw="$DIR/probe"
  rm -rf "${pw:?}"; mkdir -p "$pw"
  local prog='a = GC.count; 6400.times { Object.new }; print GC.count - a'
  n=$(echo "$envs" | tr ',' '\n' | sed -n 's/^SARUBY_GC_STRESS=//p'); want=$((6400 / n / 2))
  d0=$(cd "$pw" && env X=1 timeout -s KILL 60 "$STRBIN" --plain -e "$prog" 2>/dev/null)
  d1=$(cd "$pw" && env ${envs//,/ } timeout -s KILL 120 "$STRBIN" --plain -e "$prog" 2>/dev/null)
  banner=$(cd "$pw" && env ${envs//,/ } ASTRO_GC_BANNER=1 timeout -s KILL 60 "$STRBIN" --plain -e 0 2>&1 | grep -m1 '^saruby gc=')
  if [ -z "$d1" ] || [ "$d1" -lt "$want" ] || [ "${d0:-999999}" -ge "$want" ]; then
    echo "PROBE FAIL $1: GC.count rise over 6400 allocations: no stress=${d0:-?}, with $envs=${d1:-?} (need >= $want)"; return 1; fi
  [[ "$banner" == *"stress=$n "* && "$banner" == *"purge=true"* ]] || { echo "PROBE FAIL $1: banner '${banner:-none}' lacks stress=$n / purge=true"; return 1; }
  echo "probe ok $1: GC.count rise $d0 -> $d1 (n=$n); $banner"
}
ok=1
for v in $VARIANTS; do probe "${v%%=*}" "${v#*=}" || ok=0; done
[ "$ok" = 1 ] || { echo "test-gc: FAILED: stress is not effective" >&2; exit 1; }
rm -rf "${DIR}/probe"
[ -n "${TEST_GC_PROBE_ONLY:-}" ] && exit 0

rm -rf "${OUT:?}" "${WORK:?}"; mkdir -p "$OUT" "$WORK"
ls "$CORPUS"/*.rb | grep -Ev "_tmp_|\.tmp\.rb\$|/($EXCLUDE)\.rb\$" > "$OUT/all.txt"
awk -v s="$SAMPLE" '(NR - 1) % s == 0' "$OUT/all.txt" > "$OUT/files-plain.txt"
awk -v s="$ASAMPLE" '(NR - 1) % s == 0' "$OUT/all.txt" > "$OUT/files-aot.txt"

MINAVAIL=999; HB=""
stop_hb() { [ -n "$HB" ] && kill "$HB" 2>/dev/null; HB=""; }
trap stop_hb EXIT

for mode in $MODES; do
  res="$OUT/$mode"; mkdir -p "$res"; TOTAL=$(wc -l < "$OUT/files-$mode.txt")
  echo "RUN mode=$mode files=$TOTAL variants:$VARIANTS $(date '+%T') load $(cut -d' ' -f1-3 /proc/loadavg)"
  # heartbeat: progress and the lowest MemAvailable seen
  ( while :; do sleep 60
      a=$(awk '/^MemAvailable:/ {print int($2/1024)}' /proc/meminfo)
      echo "  heartbeat $mode: $(cat "$res"/s*.tsv 2>/dev/null | wc -l) results, MemAvailable ${a}MB, $(date '+%T')"
      echo "$a" >> "$res/memavail.log"
    done ) &
  HB=$!
  TG_BASE="$BASEBIN" TG_STRESS="$STRBIN" TG_MODE="$mode" TG_WORK="$WORK/$mode" TG_RES="$res" TG_TO="$TO" TG_BAKE_TO=300 TG_MEM="$MEM" TG_VARIANTS="$VARIANTS" \
    xargs -P "$JOBS" -n 1 "$HERE/test_gc_one.sh" < "$OUT/files-$mode.txt"
  stop_hb
done

# summary
CRASHES=0
SUM="$OUT/summary.txt"; : > "$SUM"
{
  echo "test-gc summary: rev $(git -C "$REPO" rev-parse --short "$REV"), plain 1/$SAMPLE, aot 1/$ASAMPLE of the corpus, timeout ${TO}s"
  for mode in $MODES; do
    res="$OUT/$mode"
    TOTAL=$(wc -l < "$OUT/files-$mode.txt")
    nb=$(cut -f1 "$res/base.tsv" 2>/dev/null | sort -u | wc -l)
    echo "== $mode: base-bad (excluded) $nb"
    for v in $VARIANTS; do
      l="${v%%=*}"; t="$res/$l.tsv"; [ -e "$t" ] || : > "$t"
      s=$(awk -F'\t' '$2=="same"' "$t" | wc -l); d=$(awk -F'\t' '$2=="differ"' "$t" | wc -l)
      c=$(awk -F'\t' '$2=="crash"' "$t" | wc -l); o=$(awk -F'\t' '$2=="timeout"' "$t" | wc -l)
      printf '%-6s %-12s same=%d differ=%d crash=%d timeout=%d  (ran %d of %d)\n' "$mode" "$l" "$s" "$d" "$c" "$o" "$((s + d + c + o))" "$TOTAL"
      for st in differ crash timeout; do awk -F'\t' -v st="$st" -v m="$mode" -v l="$l" '$2==st {printf "  %s %s %s: %s rc=%s %s\n", st, m, l, $1, $3, $4}' "$t"; done
    done
    [ -s "$res/base.tsv" ] && awk -F'\t' -v m="$mode" '{printf "  base-bad %s: %s %s\n", m, $1, $4}' "$res/base.tsv" | sort -u
  done
} | tee "$SUM"
CRASHES=$(cat "$OUT"/*/s*.tsv 2>/dev/null | awk -F'\t' '$2=="crash"' | wc -l)   # (the summary block above runs in a pipe subshell)
# crash list, one repro line each (the trees are deleted at the end; rebuild them as build() does)
: > "$OUT/crashes.txt"
for mode in $MODES; do for v in $VARIANTS; do l="${v%%=*}"; e="${v#*=}"; e="${e//,/ }"
  [ -e "$OUT/$mode/$l.tsv" ] && awk -F'\t' -v m="$mode" -v l="$l" -v e="$e" -v c="$CORPUS" '$2=="crash" {printf "%s %s: %s: %s; repro: %s stress-build/saruby %s %s.rb (detail out/%s/fail/%s/%s.txt)\n", m, l, $1, $4, e, (m=="plain"?"--plain":"--code-store cs, baked first"), c "/" $1, m, l, $1}' "$OUT/$mode/$l.tsv" >> "$OUT/crashes.txt"
done; done
MINMEM=$(cat "$OUT"/*/memavail.log 2>/dev/null | sort -n | head -n 1)
echo "test-gc: wall $(( $(date +%s) - T0 ))s, lowest MemAvailable seen at heartbeats: ${MINMEM:-n/a} MB, jobs=$JOBS; summary $SUM; failure details $OUT/<mode>/fail/<variant>/<file>.txt" | tee -a "$SUM"
[ -n "${TEST_GC_KEEP_TREES:-}" ] || rm -rf "${BASE:?}" "${STR:?}" "${WORK:?}"
if [ "$CRASHES" -gt 0 ]; then echo "test-gc: FAILED: $CRASHES crash result(s)" | tee -a "$SUM"; exit 1; fi
echo "test-gc: no crash" | tee -a "$SUM"
