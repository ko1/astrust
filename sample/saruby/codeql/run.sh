#!/bin/sh
# CodeQL (Rust) rooting checks for saruby (docs/gc_moving.md 2.2 / 2.4): a heap Value held in a Rust
# local or Vec across a GC point.  Report only: self-tests each query on test/ (every TP line must be
# reported, no TN line may be), then prints the counts and writes the rows for the real crate.
# The gate is gate.sh (vec_after_gc only).  Why not value / param: the trial README.
# DBs live under codeql/.db (gitignored; CODEQL_DBDIR overrides).  Needs the CodeQL CLI 2.26.2
# (gh extension install github/gh-codeql) and codeql/rust-all 0.2.18 in ~/.codeql/packages
# (codeql-pack.lock.yml): codeql pack download codeql/rust-all@0.2.18 (the latest needs a newer CLI).
#   run.sh [SRC_ROOT]   SRC_ROOT = a sample/saruby tree (default: this one); SKIP_CRATE=1: fixture only
# Trial and numbers: ~/ruby/src/trials/2026-11-26-saruby-codeql-rust/README.md
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
SRC=${1:-$HERE/..}
SRC=$(cd "$SRC" && pwd)
CQ=$(command -v codeql 2>/dev/null || true)
[ -z "$CQ" ] && CQ=$(ls -d "$HOME"/.local/share/gh/extensions/gh-codeql/dist/release/*/codeql 2>/dev/null | tail -1 || true)
[ -z "$CQ" ] && { echo "codeql CLI not found"; exit 2; }
DBDIR=${CODEQL_DBDIR:-$HERE/.db}
mkdir -p "$DBDIR"
QS="value_after_gc param_after_gc vec_after_gc"

fail() { echo "FAIL: $1"; exit 1; }

mkdb() {  # <source root> <db>
  rm -rf "${2:?}"   # a half-built DB (an interrupted run) makes --overwrite fail
  "$CQ" database create "$2" --language=rust --build-mode=none --overwrite --source-root="$1" >"$2.log" 2>&1 \
    || { tail -20 "$2.log"; fail "database create $1"; }
}

runqs() {  # <db>: all queries, rows to <db>.<q>.rows ("file:line [fn] message")
  rm -rf "${1:?}/results"
  "$CQ" database run-queries --threads=0 "$1" $(for q in $QS; do echo "$HERE/$q.ql"; done) >"$1.run.log" 2>&1 \
    || { tail -20 "$1.run.log"; fail "run-queries on $1"; }
  for q in $QS; do
    b=$(find "$1/results" -name "$q.bqrs" | head -1)
    [ -n "$b" ] || fail "no result for $q on $1"
    "$CQ" bqrs decode --format=csv --no-titles "$b" >"$1.$q.csv" || fail "decode $q"
    ruby -rcsv -e 'CSV.foreach(ARGV[0]) { |r| puts r[1] }' "$1.$q.csv" >"$1.$q.rows" || fail "csv $q"
  done
}

mkdb "$HERE/test" "$DBDIR/fixture"
runqs "$DBDIR/fixture"
for q in $QS; do
  want=$(grep -n "TP $q" "$HERE/test/lib.rs" | cut -d: -f1 | sort -un)
  [ -n "$want" ] || fail "$q: no TP lines in the fixture"
  # rows tagged [class] / [boot] are listed but not counted
  got=$(grep '^lib\.rs:' "$DBDIR/fixture.$q.rows" | grep -v '\[class\]$\|\[boot\]$' | cut -d: -f2 | cut -d' ' -f1 | sort -un)
  [ "$want" = "$got" ] || { echo "want: $want"; echo "got:  $got"; fail "$q self-test (fixture lines differ)"; }
  printf '%-16s self-test %s TP lines, no TN   ok\n' "$q:" "$(echo "$want" | wc -l)"
done
[ "${SKIP_CRATE:-}" ] && exit 0

mkdb "$SRC" "$DBDIR/saruby"
runqs "$DBDIR/saruby"
for q in $QS; do
  all=$(wc -l < "$DBDIR/saruby.$q.rows")
  tagged=$(grep -c '\[class\]$\|\[boot\]$' "$DBDIR/saruby.$q.rows" || true)
  printf '%-16s saruby %s rows (%s tagged class/boot) (%s)\n' "$q:" "$all" "$tagged" "$DBDIR/saruby.$q.rows"
done
