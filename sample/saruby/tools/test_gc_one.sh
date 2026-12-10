#!/bin/bash
# test_gc_one.sh FILE: one corpus file for tools/test_gc.sh (called by xargs; not for hand use).
# Baseline = default build, no stress.  Each variant = stress build under its env; plain: --plain, aot: baked first.
# Env: TG_BASE TG_STRESS (binaries) TG_MODE (plain|aot) TG_WORK TG_RES TG_TO TG_BAKE_TO TG_MEM TG_VARIANTS ("label=ENV,ENV ...")
# Result line (tab separated): name status rc class   (status: same | differ | crash | timeout | base-bad)
F="$1"
name=$(basename "$F" .rb)
ulimit -c 0
W="$TG_WORK/$name"; R="$W/run"
rm -rf "${W:?}"; mkdir -p "$R" "$TG_RES"
cp "$F" "$R/$name.rb"; cd "$R" || exit 1

norm() { LC_ALL=C sed -E "s#$W#WORK#g; s/0x[0-9a-f]+/0xADDR/g; s#/tmp/[A-Za-z0-9_./+-]*#/tmp/X#g; s/(pid|PID)[ =:]*[0-9]+/\\1=N/g" "$1"; }
clean() { find "$R" -mindepth 1 -maxdepth 1 ! -name 'cs*' ! -name "$name.rb" -exec rm -rf {} + 2>/dev/null; }
bounded() { systemd-run --user --scope -q -p MemoryMax="$TG_MEM" -p MemorySwapMax=0 timeout -s KILL "$@"; }

# run <bin> <cs dir> <out> <timeout> <env...>: raw output to <out>.raw; the exit status is returned
run() {
  local bin="$1" cs="$2" out="$3" t="$4"; shift 4
  clean
  if [ "$TG_MODE" = aot ]; then
    env "$@" systemd-run --user --scope -q -p MemoryMax="$TG_MEM" -p MemorySwapMax=0 timeout -s KILL "$t" "$bin" --code-store "$cs" "$name.rb" > "$out.raw" 2>&1 < /dev/null
  else
    env "$@" systemd-run --user --scope -q -p MemoryMax="$TG_MEM" -p MemorySwapMax=0 timeout -s KILL "$t" "$bin" --plain "$name.rb" > "$out.raw" 2>&1 < /dev/null
  fi
}
bake() { # <bin> <cs> [log]: output goes to <log> (default discarded); BAKE_RC = its exit status (124/137 = our timeout)
  bounded "$TG_BAKE_TO" "$1" --aot-compile -q --code-store "$2" "$name.rb" > "${3:-/dev/null}" 2>&1 < /dev/null
  BAKE_RC=$?
  [ -e "$2/all.so" ]
}
# crash: a collector abort, a panic, a stale pointer, or a signal (124 = our timeout)
is_crash() { # <raw> <rc>
  grep -aqE 'a visited slot holds|panicked at|VERIFY_WB|[Ss]tale|stack overflow' "$1" && return 0
  [ "$2" -ge 128 ] && [ "$2" != 124 ] && return 0
  return 1
}
cleanup() { cd "$TG_WORK" && rm -rf "${W:?}"; }

if [ "$TG_MODE" = aot ]; then
  if ! bake "$TG_BASE" "$R/cs_base"; then
    printf '%s\tbase-bad\t-\tbaseline bake failed\n' "$name" >> "$TG_RES/base.tsv"; cleanup; exit 0
  fi
fi
run "$TG_BASE" "$R/cs_base" "$W/b1" "$TG_TO" X=1; rb1=$?
if [ "$rb1" = 124 ] || is_crash "$W/b1.raw" "$rb1"; then
  printf '%s\tbase-bad\t%s\tbaseline timeout/crash\n' "$name" "$rb1" >> "$TG_RES/base.tsv"; cleanup; exit 0
fi
norm "$W/b1.raw" > "$W/b1.n"

if [ "$TG_MODE" = aot ]; then
  # a failed bake shows up per variant below: timeout (our SIGKILL) or crash, with the bake's output kept
  if bake "$TG_STRESS" "$R/cs_stress" "$W/bake_stress.log"; then BAKE_FAIL=""
  elif [ "$BAKE_RC" = 124 ] || [ "$BAKE_RC" = 137 ]; then BAKE_FAIL="timeout"
  else BAKE_FAIL="crash"; fi
fi

for v in $TG_VARIANTS; do
  label="${v%%=*}"; envs="${v#*=}"
  envarr=(${envs//,/ })
  if [ "$TG_MODE" = aot ] && [ -n "$BAKE_FAIL" ]; then
    mkdir -p "$TG_RES/fail/$label"
    { echo "stress-build bake $BAKE_FAIL rc=$BAKE_RC (bake timeout ${TG_BAKE_TO}s)"; echo "--- tail of the bake output"; tail -n 20 "$W/bake_stress.log" | cut -c1-300; } > "$TG_RES/fail/$label/$name.txt"
    printf '%s\t%s\t%s\tstress-build bake %s rc=%s\n' "$name" "$BAKE_FAIL" "$BAKE_RC" "$BAKE_FAIL" "$BAKE_RC" >> "$TG_RES/$label.tsv"; continue
  fi
  run "$TG_STRESS" "$R/cs_stress" "$W/s" "$TG_TO" "${envarr[@]}"; rs=$?
  norm "$W/s.raw" > "$W/s.n"
  status=same; cls=""
  if [ "$rs" = 124 ]; then status=timeout; cls="timeout ${TG_TO}s"
  elif is_crash "$W/s.raw" "$rs"; then
    status=crash
    if grep -aq 'a visited slot holds' "$W/s.raw"; then cls="collector abort"
    elif grep -aq 'panicked at' "$W/s.raw"; then cls="panic: $(grep -a -m1 -A1 'panicked at' "$W/s.raw" | tail -n 1 | cut -c1-100)"
    elif grep -aqE '[Ss]tale' "$W/s.raw"; then cls="stale"
    elif [ "$rs" -ge 128 ]; then
      case "$rs" in 139) cls="SIGSEGV";; 134) cls="SIGABRT";; 135) cls="SIGBUS";; 137) cls="SIGKILL (oom?)";; *) cls="signal $((rs-128))";; esac
    else cls="abort message"; fi
  elif [ "$rs" != "$rb1" ] || ! cmp -s "$W/b1.n" "$W/s.n"; then
    # a differing baseline run means the file is not deterministic: do not blame the GC
    run "$TG_BASE" "$R/cs_base" "$W/b2" "$TG_TO" X=1; rb2=$?
    norm "$W/b2.raw" > "$W/b2.n"
    if [ "$rb1" != "$rb2" ] || ! cmp -s "$W/b1.n" "$W/b2.n"; then
      printf '%s\tbase-bad\t%s\tbaseline differs between two runs\n' "$name" "$rb1" >> "$TG_RES/base.tsv"; cleanup; exit 0
    fi
    status=differ; cls="rc=$rs base_rc=$rb1"
  fi
  if [ "$status" != same ]; then
    mkdir -p "$TG_RES/fail/$label"
    { echo "rc=$rs baseline_rc=$rb1 status=$status class=$cls"; echo "--- diff (baseline < / stress >)"
      diff -a "$W/b1.n" "$W/s.n" | head -n 10 | cut -c1-300; echo "--- tail of the stress output"; tail -n 8 "$W/s.raw" | cut -c1-300
    } > "$TG_RES/fail/$label/$name.txt"
  fi
  printf '%s\t%s\t%s\t%s\n' "$name" "$status" "$rs" "$cls" >> "$TG_RES/$label.tsv"
done
cleanup
exit 0
