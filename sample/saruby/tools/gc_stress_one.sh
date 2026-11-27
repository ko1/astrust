#!/bin/bash
# gc_stress_one.sh: one corpus file, one mode, one binary: no-stress baseline x2, then each stress variant.
# Called by gc_stress_gate.sh (xargs -P); not meant to be run by hand.  Parameters come from the environment:
#   GS_BIN GS_MODE(plain|aot) GS_WORK GS_RES GS_VARIANTS ("label=ENV1=a,ENV2=b ..." ; env pairs comma-joined)
#   GS_T_PLAIN GS_T_BAKE GS_T_AOT GS_T_STRESS (seconds)
# Result lines (tab separated: file status rc class detail) go to $GS_RES/<label>.tsv; the 40 last output lines of
# every failure go to $GS_RES/fail/<label>/<file>.tail; baseline trouble goes to $GS_RES/base.tsv.
F="$1"
name=$(basename "$F" .rb)
[ -e "$GS_RES/ABORT" ] && exit 0
while [ -e "$GS_RES/PAUSE" ] && [ ! -e "$GS_RES/ABORT" ]; do sleep 5; done   # low memory: wait
[ -n "$GS_RESUME" ] && grep -qx "$name" "$GS_RES/done.list" 2>/dev/null && exit 0
ulimit -c 0   # a crashing stress run must not leave a core file
W="$GS_WORK/$name"
R="$W/run"
rm -rf "${W:?}"
mkdir -p "$R" "$GS_RES/fail" || exit 1
cp "$F" "$R/$name.rb"
cd "$R" || exit 1

# addresses, the work directory, /tmp paths and pids differ between two runs of the same binary
norm() { LC_ALL=C sed -E "s#$W#WORK#g; s/0x[0-9a-f]+/0xADDR/g; s#/tmp/[A-Za-z0-9_./+-]*#/tmp/X#g; s/(pid|PID)[ =:]*[0-9]+/\\1=N/g" "$1"; }
clean() { find "$R" -mindepth 1 -maxdepth 1 ! -name cs ! -name "$name.rb" -exec rm -rf {} + 2>/dev/null; }

# run <outfile> <timeout> <env...>: raw output to $outfile.raw; echoes the exit status
run() {
  local out="$1" t="$2"; shift 2
  clean
  if [ "$GS_MODE" = aot ]; then
    env "$@" timeout -s KILL "$t" "$GS_BIN" --code-store cs "$name.rb" > "$out.raw" 2>&1 < /dev/null
  else
    env "$@" timeout -s KILL "$t" "$GS_BIN" --plain "$name.rb" > "$out.raw" 2>&1 < /dev/null
  fi
}

if [ "$GS_MODE" = aot ]; then
  timeout -s KILL "$GS_T_BAKE" "$GS_BIN" --aot-compile -q --code-store cs "$name.rb" > /dev/null 2>&1 < /dev/null
  [ -e cs/all.so ] || { printf '%s\tbase-bad\t-\tbake failed or timed out\t\n' "$name" >> "$GS_RES/base.tsv"; echo "$name" >> "$GS_RES/done.list"; cd "$GS_WORK" && rm -rf "${W:?}"; exit 0; }
  TB="$GS_T_AOT"
else
  TB="$GS_T_PLAIN"
fi

run "$W/b1" "$TB" X=1 2>/dev/null; rb1=$?
run "$W/b2" "$TB" X=1 2>/dev/null; rb2=$?
norm "$W/b1.raw" > "$W/b1.n"
norm "$W/b2.raw" > "$W/b2.n"
bad=""
[ "$rb1" -ge 124 ] && bad="baseline rc=$rb1"
[ -z "$bad" ] && [ "$rb1" != "$rb2" ] && bad="baseline rc differs between two runs ($rb1 / $rb2)"
[ -z "$bad" ] && ! cmp -s "$W/b1.n" "$W/b2.n" && bad="baseline output differs between two runs"
if [ -n "$bad" ]; then
  printf '%s\tbase-bad\t%s\t%s\t\n' "$name" "$rb1" "$bad" >> "$GS_RES/base.tsv"
  echo "$name" >> "$GS_RES/done.list"
  cd "$GS_WORK" && rm -rf "${W:?}"; exit 0
fi

# source says the result may legitimately depend on when the GC runs
timing_re='GC\.(count|stat|start|stress|compact|measure_total_time|total_time|latest_gc_info|config)|ObjectSpace|define_finalizer|WeakRef|WeakMap|WeakKeyMap|GC::Profiler|\.object_id|__id__|allocation_(count|sourcefile)|trace_object_allocations'

for v in $GS_VARIANTS; do
  label="${v%%=*}"; envs="${v#*=}"
  mkdir -p "$GS_RES/fail/$label"
  envarr=(${envs//,/ })
  s="$GS_T_STRESS"
  [ "$GS_MODE" = aot ] && s="$GS_T_AOT"
  run "$W/s" "$s" "${envarr[@]}" 2>/dev/null; rs=$?
  detail=""
  # ARO_GC_VERIFY_WB=report prints one line per unbarriered edge: count them, then compare the rest
  nwb=$(grep -ac '^VERIFY_WB: ' "$W/s.raw")
  if [[ "$envs" == *ARO_GC_VERIFY_WB=report* ]]; then
    grep -av '^VERIFY_WB: ' "$W/s.raw" > "$W/s.raw2"; mv "$W/s.raw2" "$W/s.raw"; detail="wb_edges=$nwb"
  fi
  norm "$W/s.raw" > "$W/s.n"
  status=same; cls=""
  if [ "$rs" = 124 ]; then
    status=slow; cls="timeout ${s}s"
  elif [ "$rs" != "$rb1" ] || ! cmp -s "$W/b1.n" "$W/s.n"; then
    status=fail
    if grep -aq 'a visited slot holds' "$W/s.raw"; then
      cls="collector abort: $(grep -a -m1 -o 'a visited slot holds[^,;:]*' "$W/s.raw" | cut -c1-80)"
    elif grep -aq 'VERIFY_WB' "$W/s.raw"; then
      cls="VERIFY_WB abort"
    elif grep -aq 'panicked at' "$W/s.raw"; then
      cls="panic: $(grep -a -m1 -A1 'panicked at' "$W/s.raw" | tail -n 1 | cut -c1-100)"
    elif [ "$rs" -ge 128 ]; then
      case "$rs" in 139) cls="SIGSEGV";; 134) cls="SIGABRT";; 135) cls="SIGBUS";; 132) cls="SIGILL";; 137) cls="SIGKILL (not the timeout)";; *) cls="signal $((rs-128))";; esac
    elif grep -Eaq "$timing_re" "$F"; then
      cls="depends on GC timing (expected)"
    else
      cls="output differs"
    fi
    {
      echo "rc=$rs baseline_rc=$rb1 class=$cls"
      echo "--- first differing lines (baseline < / stress >)"
      diff -a "$W/b1.n" "$W/s.n" | head -n 10 | cut -c1-300
      echo "--- last 5 lines of the stress output"
      tail -n 5 "$W/s.raw" | cut -c1-300
    } > "$GS_RES/fail/$label/$name.tail"
  fi
  printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$status" "$rs" "$cls" "$detail" >> "$GS_RES/$label.tsv"
done
echo "$name" >> "$GS_RES/done.list"
cd "$GS_WORK" && rm -rf "${W:?}"
exit 0
