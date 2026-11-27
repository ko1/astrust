# Source coverage of saruby's Rust code

`make COVERAGE=1` builds with `-C instrument-coverage` into `target-cov/` and copies `cov/saruby` +
`cov/libsaruby.so` (the binary and the dylib; both carry counters).  `./saruby`, `target/` and the default
build are untouched.  The Makefile rule only exists next to the normal one; with `COVERAGE` unset nothing changes.

`tools/coverage.sh` drives it (see its header):

    tools/coverage.sh build
    COV_WORK=/scratch tools/coverage.sh hand                       # rubyharness t/hand -> hand.profdata
    COV_WORK=/scratch tools/coverage.sh hand ~/ruby/rubyharness/t/cov cov
    COV_WORK=/scratch COV_NAME=lang tools/coverage.sh spec language core/array
    COV_WORK=/scratch tools/coverage.sh merge /scratch/all.profdata /scratch/hand.profdata /scratch/cov.profdata
    COV_WORK=/scratch COV_OUT=report tools/coverage.sh report all  # summary.txt / summary.json / functions.txt / full.json

Each process writes `%p-%m.profraw` (one for the binary, one for the dylib, about 1.5 MB each); the script merges and
deletes them every `COV_CHUNK` files, so the scratch dir stays small.
Each corpus process runs under `prlimit --as=$COV_MEM` (2 GiB) and `COV_SKIP` (default `range_huge_|_nmin_stream`) drops the files
that need more; the coverage binary of those two ranges used about 7 GB each.  Children started with a cleared environment write
`default_*.profraw` into their cwd; delete them from the test dir afterwards.  AOT-baked code and prelude Ruby are not covered.

## Branch coverage

`make COVERAGE=branch` adds `-Zcoverage-options=branch` (unstable; the Makefile sets `RUSTC_BOOTSTRAP=1` for it, so the stable toolchain accepts it)
and builds into `target-cov-branch/`, copying `cov-branch/saruby` + `cov-branch/libsaruby.so`; `cov/` and `target-cov/` are separate.  A full build takes about 2.5 min.
`COVERAGE=branch tools/coverage.sh build | hand | spec | report ...` uses that build (the env var picks `cov-branch` and adds branch columns to `report`);
the llvm-cov export (`*.summary.json` / `*.full.json`) carries the branch records, `bin/branch_table.rb` of the trial `~/ruby/src/trials/2026-11-27-saruby-coverage-branch/` turns them into a per-file table.
A "branch" is a llvm branch region: each boolean condition of an `if` / `while` / `&&` / `||` counts 2 (true, false); in a 10-line probe `match` arms and `for` loops produced no branch records.
Do not mix profiles of the `cov` and `cov-branch` builds in one `.profdata` (different binaries).

The trial `~/ruby/src/trials/2026-11-25-saruby-coverage/` has `bin/analyze.rb` (per-file table) and `bin/uncovered.rb`
(largest uncovered line runs) over the llvm-cov export, and the baseline numbers.

Workflow for filling gaps: take the largest uncovered runs in a builtin, write a plain Ruby test in
`~/ruby/rubyharness/t/cov/*_1125c.rb` (prints each case's value or exception, no saruby-specific API), generate the
`.out` with CRuby, run `t/cov/run_suite.sh <interp>`; a difference is a bug (or a CRuby change).
