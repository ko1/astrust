# saruby (ASTrust): node.def -> src/node_*.rs (astrustgen) -> cargo (libsaruby.so + saruby)
GEN = src/node_head.rs src/node_eval.rs src/node_dispatch.rs src/node_hash.rs src/node_specialize.rs src/node_dump.rs src/node_replace.rs
PROFILE ?= release
# GC backend (../../runtime/gc, ../../docs/gc.md): marksweep | bitmap | copy | copy_gen
# Default: generational copying with precise roots and no machine-stack scan, as koruby (user 2026-12-05).
# The old default is `make GC=marksweep` (ROOTS is empty for the non-moving backends).
GC ?= copy_gen
# root finding for the moving backends: precise value-stack roots, no conservative machine-stack scan
ROOTS ?= $(if $(filter copy copy_gen,$(GC)),precise no_stack_scan)
# the cargo feature: gc-marksweep, gc-copy-gen, ...
GCFEAT = gc-$(subst _,-,$(GC)) $(ROOTS)
SHELL = /bin/bash

# COVERAGE=branch adds llvm branch regions (unstable -Zcoverage-options=branch, enabled by RUSTC_BOOTSTRAP); own dirs
ifeq ($(COVERAGE),branch)
COVDIR = cov-branch
COVTARGET = target-cov-branch
COVFLAGS = -C instrument-coverage -Zcoverage-options=branch
export RUSTC_BOOTSTRAP = 1
else
COVDIR = cov
COVTARGET = target-cov
COVFLAGS = -C instrument-coverage
endif

all: $(if $(COVERAGE),$(COVDIR)/saruby,saruby)

# Regenerate when the content hash of the generator inputs differs from the stamp (timestamps can lie, e.g. git archive).
# tools/gen.sh rewrites only the files whose content changed, so cargo is not woken by an unchanged result.
GENHASH := $(shell cat node.def saruby_gen.rb ../../lib/astrustgen.rb | sha256sum | cut -d' ' -f1)
.gen-stamp: FORCE
	@echo '$(GENHASH)' | cmp -s - $@ || { tools/gen.sh update && echo '$(GENHASH)' > $@; }

# fail if src/node_*.rs differ from a fresh generation (hand edit, or not regenerated); never modifies src/
gen-check:
	@tools/gen.sh check
.PHONY: gen-check

src/prism_ast.rs: tools/gen_prism_ast.rb vendor/prism/config.yml
	ruby tools/gen_prism_ast.rb

# the CRuby saruby follows (src/lib.rs RUBY_VERSION): its stdlib and gems are what require loads
REF_RUBY ?= $(firstword $(wildcard $(HOME)/.rbenv/versions/4.0.10/bin/ruby) ruby)
export SARUBY_REF_RUBY := $(REF_RUBY)

# cargo features, e.g. FEATURES=raw_stack; a change of FEATURES rebuilds
FEATURES ?=
.features: FORCE
	@echo '$(FEATURES) $(ROOTS)' | cmp -s - $@ || echo '$(FEATURES) $(ROOTS)' > $@
FORCE:

saruby: .gen-stamp src/prism_ast.rs build.rs tools/prism_serialize.c $(shell find src ../astrogre/src -name '*.rs') ../astrogre/node.def prelude/core.rb $(wildcard prelude/lib/*.rb prelude/lib/*/*.rb prelude/lib/*/*/*.rb prelude/lib/*/*/*/*.rb) $(wildcard ../../runtime/*.rs) $(wildcard ../../runtime/gc/*.rs) target/.gc-$(GC) .features
	cargo build --$(PROFILE) --features "$(GCFEAT) $(FEATURES)"
	cp target/$(PROFILE)/saruby target/$(PROFILE)/libsaruby.so .

# make COVERAGE=1: source-coverage build (tools/coverage.sh).  Own target dir and output dir, so
# ./saruby and target/ are never touched.  RUSTFLAGS replaces .cargo/config.toml's, so repeat it.
$(COVDIR)/saruby: .gen-stamp src/prism_ast.rs build.rs tools/prism_serialize.c $(shell find src ../astrogre/src -name '*.rs') ../astrogre/node.def prelude/core.rb $(wildcard prelude/lib/*.rb prelude/lib/*/*.rb prelude/lib/*/*/*.rb prelude/lib/*/*/*/*.rb) $(wildcard ../../runtime/*.rs) $(wildcard ../../runtime/gc/*.rs) .features
	CARGO_TARGET_DIR=$(COVTARGET) RUSTFLAGS="-C prefer-dynamic -C target-cpu=native $(COVFLAGS)" cargo build --$(PROFILE) --features "$(GCFEAT) $(FEATURES)"
	mkdir -p $(COVDIR) && cp $(COVTARGET)/$(PROFILE)/saruby $(COVTARGET)/$(PROFILE)/libsaruby.so $(COVDIR)/

# remade when GC= changes, so the binary is rebuilt with the other backend
target/.gc-$(GC):
	mkdir -p target && rm -f target/.gc-* && touch $@

INTERP ?= ./saruby
# the oracle for make test / bench: installed CRuby master, the same binary koruby uses (user 2026-11-26)
RUBY ?= $(firstword $(wildcard $(HOME)/ruby/install/master/bin/ruby) ruby)
# the shared Ruby test/bench harness (its own repository since 2026-11-25; was astro/sample/rubyharness)
RUBYHARNESS ?= $(HOME)/ruby/rubyharness
# optional: build-only hosts (sp3 / sp4) have no harness checkout
-include $(RUBYHARNESS)/harness.mk
test bench: saruby

# koruby make test-gc: t/hand under interval GC stress + PURGE on the end-state build, plain and AOT, against the
# default build without stress (tools/test_gc.sh --help; TEST_GC_SAMPLE=8 for a per-merge sample).  It builds its own
# copies of HEAD under TEST_GC_DIR, so ./saruby is untouched.
test-gc:
	tools/test_gc.sh
.PHONY: test-gc all FORCE
