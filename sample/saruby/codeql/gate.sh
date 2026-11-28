#!/bin/sh
# Ratchet gate for "a heap Value held in a Rust local / Vec across a GC point" (docs/gc_moving.md 2.2 / 2.4).
#   gate.sh [SRC_ROOT]      SRC_ROOT = a sample/saruby tree (default: this tree's)
# Two ratchets, both may only go down:
#   1. vec_after_gc rows == vec_after_gc.baseline (known-true hazards and false positives, each with a reason)
#   2. the files in clean_files.txt have no row of any of the three queries (value / param rows are too
#      many to triage, so they are gated per file: a file that reached zero stays at zero)
# Exit: 0 pass
#       1 NEW rows (ratchet 1) or rows in a clean file (ratchet 2): fix, or triage and record
#       2 harness broken (CLI missing, DB build / query failed, fixture self-test differs, no result file)
#       3 the extraction / call graph is below the floor (it would otherwise read as "0 findings")
# Env: CODEQL_DBDIR (default codeql/.db); GATE_DB=<db> reuse a finished crate DB (skips the ~2 min build);
#      GATE_VEC_ONLY=1 skip ratchet 2 (value / param queries cost ~5 min more).
# Baseline lines: path<TAB>fn<TAB>message<TAB>TRUE|FALSE<TAB>reason  (line numbers are not part of the key).
# Method, numbers and why it is built this way: ~/ruby/src/trials/2026-11-26-saruby-codeql-rust/README.md
set -eu
LC_ALL=C; export LC_ALL   # sort and comm must agree (a UTF-8 locale made comm report "not in sorted order" on sp3)

HERE=$(cd "$(dirname "$0")" && pwd)
SRC=${1:-$HERE/..}
SRC=$(cd "$SRC" && pwd)
CQ=$(command -v codeql 2>/dev/null || true)
[ -z "$CQ" ] && CQ=$(ls -d "$HOME"/.local/share/gh/extensions/gh-codeql/dist/release/*/codeql 2>/dev/null | tail -1 || true)
[ -n "$CQ" ] || { echo "ERROR: codeql CLI not found"; exit 2; }
DBDIR=${CODEQL_DBDIR:-$HERE/.db}
mkdir -p "$DBDIR"
BASE=$HERE/vec_after_gc.baseline
CLEAN=$HERE/clean_files.txt
[ -f "$BASE" ] || { echo "ERROR: $BASE missing"; exit 2; }
[ -f "$CLEAN" ] || { echo "ERROR: $CLEAN missing"; exit 2; }

die() { echo "ERROR: $1"; exit 2; }

mkdb() {  # <source root> <db>
  rm -rf "${2:?}"   # a half-built DB (an interrupted run) makes --overwrite fail
  "$CQ" database create "$2" --language=rust --build-mode=none --overwrite --source-root="$1" >"$2.log" 2>&1 \
    || { tail -20 "$2.log"; die "database create failed for $1"; }
}

# run the queries on a DB, decode each to <db>.<q>.rows ("file:line [fn] message")
runqs() {  # <db> <q>...
  db=$1; shift
  rm -rf "${db:?}/results"   # never read a result left by an earlier run
  "$CQ" database run-queries --threads=0 "$db" $(for q in "$@"; do echo "$HERE/$q.ql"; done) >"$db.run.log" 2>&1 \
    || { tail -20 "$db.run.log"; die "query run failed on $db"; }
  for q in "$@"; do
    b=$(find "$db/results" -name "$q.bqrs" 2>/dev/null | head -1 || true)
    [ -n "$b" ] || die "no result file for $q on $db"
    "$CQ" bqrs decode --format=csv --no-titles "$b" >"$db.$q.csv" || die "bqrs decode failed for $q"
    ruby -rcsv -e 'CSV.foreach(ARGV[0]) { |r| puts r[1] }' "$db.$q.csv" >"$db.$q.rows" || die "csv parse failed for $q"
  done
}

COUNTED='\[class\]$\|\[boot\]$'   # rows with these tags are listed, never counted

# 1. fixture self-test: exactly the TP lines, for each query the gate uses
QS="vec_after_gc"
[ -n "${GATE_VEC_ONLY:-}" ] || QS="vec_after_gc value_after_gc param_after_gc"
mkdb "$HERE/test" "$DBDIR/fixture"
runqs "$DBDIR/fixture" $QS
for q in $QS; do
  want=$(grep -n "TP $q" "$HERE/test/lib.rs" | cut -d: -f1 | sort -un)
  [ -n "$want" ] || die "no TP $q lines in the fixture"
  got=$(grep '^lib\.rs:' "$DBDIR/fixture.$q.rows" | grep -v "$COUNTED" | cut -d: -f2 | cut -d' ' -f1 | sort -un)
  [ "$want" = "$got" ] || { echo "want: $want"; echo "got:  $got"; die "fixture self-test ($q): reported lines differ from TP lines"; }
  echo "fixture self-test $q: ok ($(echo "$want" | wc -l) TP lines reported, no TN reported)"
done

# 2. the crate
DB=${GATE_DB:-$DBDIR/saruby}
[ -n "${GATE_DB:-}" ] || mkdb "$SRC" "$DB"
runqs "$DB" sanity $QS

# 3. floors (measured on master 2026-11-27: fns 8293, resolved 68 %, gcfns 3600, gccalls 12478; ~80 % of that)
s=$(grep '^sanity ' "$DB.sanity.rows" | head -1 || true)
[ -n "$s" ] || die "sanity query returned no row"
get() { echo "$s" | tr ' ' '\n' | sed -n "s/^$1=//p"; }
fns=$(get fns); calls=$(get calls); resolved=$(get resolved); gcfns=$(get gcfns); gccalls=$(get gccalls)
echo "sanity: $s"
low=""
[ "${fns:-0}" -ge 6500 ] || low="$low fns($fns<6500)"
{ [ "${calls:-0}" -gt 0 ] && [ $((resolved * 100 / calls)) -ge 55 ]; } || low="$low resolved%($resolved/$calls<55%)"
[ "${gcfns:-0}" -ge 2800 ] || low="$low gcfns($gcfns<2800)"
[ "${gccalls:-0}" -ge 10000 ] || low="$low gccalls($gccalls<10000)"
if [ -n "$low" ]; then echo "FAIL: extraction / call graph below the floor:$low"; exit 3; fi

status=0

# 4. ratchet 1: vec_after_gc, multiset compare on (path, fn, message)
norm() { sed -n 's/^\([^ :]*\):[0-9]* \[\(.*\)\] \(.*\)$/\1\t\2\t\3/p' | sort; }
norm < "$DB.vec_after_gc.rows" > "$DB.cur.keys"
[ "$(wc -l < "$DB.cur.keys")" -eq "$(wc -l < "$DB.vec_after_gc.rows")" ] || die "a vec row did not parse (format changed?)"
grep -v '^#' "$BASE" | cut -f1-3 | sort > "$DB.base.keys"
new=$(comm -13 "$DB.base.keys" "$DB.cur.keys")
gone=$(comm -23 "$DB.base.keys" "$DB.cur.keys")
echo "vec_after_gc: $(wc -l < "$DB.cur.keys") rows, baseline $(wc -l < "$DB.base.keys")"
[ -z "$gone" ] || { echo "fixed (remove from vec_after_gc.baseline):"; echo "$gone" | sed 's/^/  /'; }
if [ -n "$new" ]; then
  echo "FAIL: new vec_after_gc rows (a Value buffer in a Rust local is read after a GC point; no root keeps it):"
  echo "$new" | sed 's/^/  /'
  echo "  full rows with line numbers: $DB.vec_after_gc.rows"
  status=1
fi

# 5. ratchet 2: clean files stay clean
if [ -z "${GATE_VEC_ONLY:-}" ]; then
  for q in $QS; do grep -v "$COUNTED" "$DB.$q.rows" | sed 's/^\([^ :]*\):.*/\1/' ; done | sort -u > "$DB.rowfiles"
  grep -v '^#' "$CLEAN" | sort -u > "$DB.clean.list"
  [ -s "$DB.clean.list" ] || die "clean_files.txt is empty"
  # every listed file must exist (a rename would silently drop it from the gate)
  for f in $(cat "$DB.clean.list"); do [ -f "$SRC/$f" ] || die "clean_files.txt lists $f, which is not in $SRC"; done
  dirty=$(comm -12 "$DB.rowfiles" "$DB.clean.list")
  echo "clean files: $(wc -l < "$DB.clean.list") listed"
  if [ -n "$dirty" ]; then
    echo "FAIL: rows in files listed in clean_files.txt:"
    for f in $dirty; do for q in $QS; do grep -v "$COUNTED" "$DB.$q.rows" | grep "^$f:" | sed "s/^/  [$q] /"; done; done
    status=1
  fi
  ( cd "$SRC" && find src -name '*.rs' | sort ) > "$DB.allfiles"
  newly=$(comm -13 "$DB.rowfiles" "$DB.allfiles" | comm -23 - "$DB.clean.list")
  [ -z "$newly" ] || { echo "newly clean (add to clean_files.txt to lock them in):"; echo "$newly" | sed 's/^/  /'; }
fi

[ "$status" -eq 0 ] && echo "PASS"
exit "$status"
