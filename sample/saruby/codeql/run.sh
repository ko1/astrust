#!/bin/sh
# CodeQL (Rust) rooting check for saruby (docs/gc_moving.md 2.2 / 2.4): a heap Value held in a
# Rust local or Vec across a GC point.  Not a gate yet: it self-tests each query on test/ (TP lines
# must all be reported, no TN line may be) and then prints the counts on the real crate.
# DBs live under codeql/.db (gitignored).  Needs the CodeQL CLI 2.26.2 (gh extension install
# github/gh-codeql) and codeql/rust-all 0.2.18 in ~/.codeql/packages (codeql-pack.lock.yml):
#   codeql pack download codeql/rust-all@0.2.18 (the latest needs a newer CLI)
# Trial and numbers: ~/ruby/src/trials/2026-11-26-saruby-codeql-rust/README.md
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
CQ=$(command -v codeql 2>/dev/null || true)
[ -z "$CQ" ] && CQ=$(ls -d "$HOME"/.local/share/gh/extensions/gh-codeql/dist/release/*/codeql 2>/dev/null | tail -1 || true)
[ -z "$CQ" ] && { echo "codeql CLI not found"; exit 2; }
DBDIR=${CODEQL_DBDIR:-$HERE/.db}
mkdir -p "$DBDIR"

mkdb() {  # <source root> <db>
  "$CQ" database create "$2" --language=rust --build-mode=none --overwrite --source-root="$1" >"$2.log" 2>&1 \
    || { tail -20 "$2.log"; echo "FAIL: database create $1"; exit 1; }
}
runq() { "$CQ" query run --database="$1" "$HERE/$2.ql" 2>/dev/null | grep -o '| [a-z_0-9/]*\.rs:[0-9]* [^|]*' | sed 's/^| //; s/ *$//'; }
fail() { echo "FAIL: $1"; exit 1; }

mkdb "$HERE/test" "$DBDIR/fixture"
[ "${SKIP_CRATE:-}" ] || mkdb "$HERE/.." "$DBDIR/saruby"

for q in value_after_gc param_after_gc vec_after_gc; do
  want=$(grep -n "TP $q" "$HERE/test/lib.rs" | cut -d: -f1 | sort -un)
  [ -n "$want" ] || fail "$q: no TP lines in the fixture"
  got=$(runq "$DBDIR/fixture" $q | grep '^lib\.rs:' | cut -d: -f2 | cut -d' ' -f1 | sort -un)
  [ "$want" = "$got" ] || { echo "want: $want"; echo "got:  $got"; fail "$q self-test (fixture lines differ)"; }
  printf '%-16s self-test %s TP lines, no TN   ok\n' "$q:" "$(echo "$want" | wc -l)"
  [ "${SKIP_CRATE:-}" ] && continue
  runq "$DBDIR/saruby" $q > "$DBDIR/$q.txt"
  printf '%-16s saruby %s rows (%s)\n' "$q:" "$(wc -l < "$DBDIR/$q.txt")" "$DBDIR/$q.txt"
done
