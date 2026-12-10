#!/usr/bin/env ruby
# heap_audit.rb [--md]: what is left of the migration to the context-borrowing heap accessors
# (docs/safe_heap.md).  Per file: call sites of each old accessor, and `unsafe` occurrences.
# `fn->&'static mut`: functions of the file that return a `&'static mut` (its own unsound accessors).
# `static mut`: mutable statics declared in the file.
# Exit 1 if a converted file (one that imports heap::no_legacy) still names an old accessor, or a file
# that imports heap::no_legacy_body names an object accessor ("converted (object accessors)"), or a
# builtin names a raw block pointer (`*const Block`, `vm_blk`, `BlkArg`, `.ptr()`, `as *const _`, an address-to-pointer fn).
# Generated sources (src/node_*.rs, src/prism_ast.rs) are not counted; node.def is.
ROOT = File.expand_path('..', __dir__)
BODY = %w[obj rary rstr rhash rclass rproc rmethod rbig rdata ivars_of str_bytes]
ARY  = %w[ary_new ary_new_capa ary_new_from ary_from_vec ary_push ary_len ary_get ary_to_vec]
ALLOC = %w[str_new str_from_vec str_from_vec_enc hash_new float_new]
# context-free API of hash.rs, range.rs, numeric.rs, bignum.rs (heap::no_legacy_hn)
HN = %w[hash_new_capa hash_pairs hash_len hash_entry_at hash_clear hash_dup range_new range_parts num_to_f64 big_to_value to_big int_from_i64 int_from_i128 rfloat_heap]
# names of the former context-free String API (str_legacy.rs, gone), banned where heap::no_legacy_str is imported
STR  = %w[str_new_enc str_with_capa str_new_frozen str_enc str_eq str_to_sym str_append_same_enc char_offsets str_char_len str_dup ary_of_strs]
COLS = { 'obj' => %w[obj], 'rary' => %w[rary], 'rstr' => %w[rstr str_bytes], 'rhash' => %w[rhash], 'rclass' => %w[rclass],
         'rproc' => %w[rproc rmethod], 'rbig' => %w[rbig], 'rdata' => %w[rdata], 'ivars_of' => %w[ivars_of],
         'ary_*' => ARY, 'vm' => %w[vm] }
md = ARGV.delete('--md')
files = Dir[File.join(ROOT, 'src/**/*.rs')].reject { _1 =~ %r{/src/(node_\w+|prism_ast)\.rs\z} }.sort + [File.join(ROOT, 'node.def')]

def strip(src) = src.gsub(%r{//[^\n]*}, '')            # line comments (doc comments included)
def count(src, name) = src.scan(/(?<![\w.])#{name}(?:::<[^>]*>)?\(/).size

rows = []; bad = []
files.each do |f|
  rel = f.sub(ROOT + '/', '')
  raw = File.read(f); src = strip(raw)
  # definitions are not call sites
  body = src.gsub(/\bfn\s+\w+/, 'fn _')
  c = COLS.transform_values { |ns| ns.sum { count(body, _1) } }
  uns = src.scan(/\bunsafe\b/).size
  converted = src =~ /^\s*use crate::heap::no_legacy::\*/ ? true : false
  body_only = !converted && src =~ /^\s*use crate::heap::no_legacy_body::\*/ ? true : false
  helpers = src.scan(/\bfn\s+\w+[^{;]*->[^{;]*&'static mut/).size   # local accessors handing out &'static mut
  if converted
    banned = BODY + ARY + ALLOC + %w[vm]
    banned += HN if src =~ /^\s*use crate::heap::no_legacy_hn::\*/
    banned += STR if src =~ /^\s*use crate::heap::no_legacy_str::\*/
    left = banned.select { count(body, _1) > 0 || body =~ /::#{_1}\(/ }
    bad << "#{rel}: #{left.join(' ')}" unless left.empty?
  end
  if body_only
    left = BODY.select { count(body, _1) > 0 || body =~ /::#{_1}\(/ }
    bad << "#{rel}: #{left.join(' ')}" unless left.empty?
  end
  # a builtin holds its block as a Blk<'call> (vm.rs): it may not name the raw type, make one from an
  # address, or reach the VM's raw constructor; `// blk-audit:` on the line states why one may
  if rel.start_with?('src/builtins/')
    raw.each_line.with_index(1) do |l, i|
      next if l.include?('// blk-audit:')
      code = l.sub(%r{//.*}, '')
      bad << "#{rel}:#{i}: raw block (#{$&})" if code =~ /\*const Block|\bvm_blk\b|\bBlkArg\b|\.ptr\(\)|as \*const _|\b(without_provenance|with_exposed_provenance|with_addr|map_addr)\b/
    end
  end
  # a file with converted builtins (cfa!, docs/gc_moving_1c.md 8): a root's raw read may not be bound to a `let`
  # (bind `r.read(c)`, which the borrow checker follows)
  if src =~ /^\s*cfa!\(/
    raw.each_line.with_index(1) do |l, i|
      code = l.sub(%r{//.*}, '')
      bad << "#{rel}:#{i}: raw read of a root bound to a let" if code =~ /\blet\s+(?:mut\s+)?[\w(), ]+(?::[^=]+)?=[^;=]*\.(?:v\(c?\)|raw\(\))\s*;/
    end
  end
  statics = src.scan(/\bstatic\s+mut\s+\w+\s*:/).size
  rows << [rel, c, uns, converted ? true : (body_only ? :body : false), raw.include?('#![forbid(unsafe_code)]'), helpers, statics]
  # a Value's pointer dereferenced outside heap.rs / gc.rs bypasses the gc_check freshness check (gc::live); `// live-audit:` says why not
  unless %w[src/heap.rs src/gc.rs].include?(rel)
    raw.each_line.with_index(1) do |l, i|
      next if l.include?('// live-audit:')
      bad << "#{rel}:#{i}: a heap pointer dereferenced without gc::live" if l.sub(%r{//.*}, '') =~ /\(\*\w+\.ptr\(\)\)|\*\w+\.ptr\(\)\)?\.(?:body|klass|flags)\b|\.ptr\(\)\)?\.write\(/
    end
  end
  # a Slot built outside slots.rs is not a root the collector visits: `// slot-audit:` on the line says why it may be
  unless rel == 'src/slots.rs'
    raw.each_line.with_index(1) do |l, i|
      next if l.include?('// slot-audit:')
      bad << "#{rel}:#{i}: Slot constructed (Slot::new / stack_scanned / nil_unrooted) without `// slot-audit:`" if l.sub(%r{//.*}, '') =~ /\bSlot::(?:new|stack_scanned|nil_unrooted)\b/
    end
  end
  # a store into a Block with no holder: on a machine stack only, said on the line (vm.rs / rt.rs)
  raw.each_line.with_index(1) do |l, i|
    next unless l.sub(%r{//.*}, '') =~ /\bno_holder\(\)/ && rel != 'src/heap.rs'
    bad << "#{rel}:#{i}: Wb::no_holder outside vm.rs / rt.rs or without `// wb-audit:`" unless %w[src/vm.rs src/rt.rs].include?(rel) && l.include?('// wb-audit:')
  end
end

# non-moving space holds only classes / modules / immutable literals / Encodings, and nothing is pinned
# (docs/gc_moving.md "Fixed space: what may live there"): each fixed-space allocation site is listed here
FIXED_SITES = { 'src/rt.rs' => 6, 'src/builtins/symbol_methods.rs' => 1, 'src/builtins/marshal.rs' => 1,
                'src/builtins/string_methods.rs' => 1, 'src/builtins/encoding.rs' => 1, 'src/gc.rs' => nil }.freeze
Dir.glob(File.join(ROOT, 'src/**/*.rs')).sort.each do |f|
  rel = f.sub("#{ROOT}/", '')
  code = File.readlines(f).map { _1.sub(%r{//.*}, '') }
  bad << "#{rel}: gc::pin / Heap::pin is gone (no pinning, docs/gc_moving.md)" if code.any? { _1 =~ /\bgc::pin\(|\.pin\(/ }
  n = code.count { _1 =~ /\bgc::fixed\(|\balloc_fixed\(/ }
  next if n == 0 || FIXED_SITES.key?(rel) && FIXED_SITES[rel].nil?
  bad << "#{rel}: #{n} fixed-space allocation(s), allowed #{FIXED_SITES[rel] || 0} (add the site to the doc's list and FIXED_SITES)" if n != (FIXED_SITES[rel] || 0)
end

# the `*_loop` functions baked code calls through inline_iter.rs iter_loop run inside the block's frame, which
# resets sp at every step: a park / park_low / rooted in their own body overlaps the block's slots (Hash#each and
# Array#inject broke that way, 2026-11-28).  The list is read from the match in iter_loop.
ii = File.read(File.join(ROOT, 'src/inline_iter.rs'))
iter_body = ii[/pub fn iter_loop\b.*?^\}/m] or abort 'heap_audit: iter_loop not found in src/inline_iter.rs'
loop_fns = iter_body.scan(/\b\w+::(\w+_loop)\(/).flatten.uniq
bad << 'src/inline_iter.rs: no *_loop function found in iter_loop' if loop_fns.empty?
# a Rust source with comments, string and char literals blanked (line numbers kept) for brace matching
blank = ->(raw) { strip(raw).gsub(/"(?:[^"\\\n]|\\.)*"/, '""').gsub(/'(?:\\.|[^'\\\n])'/, "''") }
loop_fns.each do |name|
  found = false
  files.each do |f|
    next unless f.end_with?('.rs')
    raw = File.read(f)
    next unless raw =~ /\bfn\s+#{name}\b/
    found = true
    src = blank.(raw)
    st = src.index(/\bfn\s+#{name}\b/); i = src.index('{', st)
    j = i; d = 0
    while (ch = src[j])
      d += 1 if ch == '{'
      d -= 1 if ch == '}'
      j += 1
      break if d == 0
    end
    src[i...j].scan(/\b(?:park|park_low|rooted)\s*\(/) do
      line = src[0...(i + $~.begin(0))].count("\n") + 1
      bad << "#{f.sub(ROOT + '/', '')}:#{line}: park inside a baked iterator loop (#{name})"
    end
  end
  bad << "src/inline_iter.rs: baked iterator loop #{name} has no definition" unless found
end

# heap-owned types (Body payloads, RData impls, Block, MethodEntry, and what their definitions name, transitively):
# a Value in a Cell / RefCell there could be written through `&` without the barrier (docs/gc_moving.md 14.6, B2)
defs = Hash.new { |h, k| h[k] = [] }
files.each do |f|
  raw = File.read(f)
  raw.scan(/^[ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|type)\s+(\w+)/) do
    name = $1; start = $~.begin(0); i = raw.index(/[{(;]/, $~.end(0))
    next unless i
    j = i; d = 0
    if raw[i] != ';'
      while (ch = raw[j])
        d += 1 if '{(['.include?(ch); d -= 1 if '})]'.include?(ch)
        j += 1
        break if d == 0
      end
    end
    defs[name] << [f.sub(ROOT + '/', ''), raw[start...j], raw[0...start].count("\n") + 1]
  end
end
todo = %w[IvBuf ClassData RString AVec RHash BigInt ProcData EnvVals MethodObj Block MethodEntry]
files.each { |f| File.read(f).scan(/impl\s+RData\s+for\s+(\w+)/) { todo << $1 } }
owned = []
# not followed: the barriered wrapper itself, and the value stacks (a context's: a root, or a fiber's: the Fiber is
# kept remembered, fiber.rs) — memory written without barriers by design
NOT_HEAP = %w[Member Slot Stack Stk StackRef Sp Fp FpHead Ctx Frame]
until todo.empty?
  n = todo.shift
  next if owned.include?(n) || !defs.key?(n) || NOT_HEAP.include?(n)
  owned << n
  defs[n].each { |_, d, _| d.sub(/\A[^{(]*/, '').scan(/\b[A-Z]\w*/) { todo << $& } }
end
heap_cells = []
owned.each do |n|
  defs[n].each do |rel, d, line0|
    d.each_line.with_index do |l, k|
      next if File.readlines(File.join(ROOT, rel))[line0 + k - 1].include?('// wb-audit:')
      l = l.sub(/\A.*?\b(?:struct|enum|type)\s+\w+/, '') if k == 0   # the type's own name
      heap_cells << "#{rel}:#{line0 + k}: #{n}" if l.sub(%r{//.*}, '') =~ /\bCell<\s*(Option<\s*)?Value\b|RefCell<.*\bValue\b|[\[<]Slot\b|\*const Slot\b/
    end
  end
end
bad.concat(heap_cells.map { "#{_1}: a Value in a Cell of a heap-owned type (Member, or `// wb-audit:` why not)" })
puts "heap Cell<Value>: #{heap_cells.size} (in #{owned.size} heap-owned types)"

heads = COLS.keys
sep = md ? ' | ' : ' '
fmt = ->(a) { md ? "| #{a.join(' | ')} |" : a.join(sep) }
w = rows.map { _1[0].size }.max
puts fmt.([md ? 'file' : 'file'.ljust(w), *heads.map { _1.rjust(6) }, 'sum'.rjust(5), "fn->&'static mut", 'static mut', 'unsafe', 'state'])
puts fmt.(['---'] * (heads.size + 6)) if md
tot = Hash.new(0); tu = 0; th = 0; ts = 0
rows.each do |rel, c, uns, conv, forbid, helpers, statics|
  s = c.values.sum
  next if s == 0 && uns == 0 && !conv && helpers == 0 && statics == 0
  heads.each { tot[_1] += c[_1] }; tu += uns; th += helpers; ts += statics
  state = conv == :body ? 'converted (object accessors)' : conv ? (forbid ? 'converted, forbid(unsafe_code)' : 'converted') : (forbid ? 'forbid(unsafe_code)' : '')
  puts fmt.([md ? rel : rel.ljust(w), *heads.map { c[_1].to_s.rjust(6) }, s.to_s.rjust(5), helpers.to_s.rjust(16), statics.to_s.rjust(10), uns.to_s.rjust(6), state])
end
puts fmt.([md ? 'total' : 'total'.ljust(w), *heads.map { tot[_1].to_s.rjust(6) }, tot.values.sum.to_s.rjust(5), th.to_s.rjust(16), ts.to_s.rjust(10), tu.to_s.rjust(6), ''])
unless bad.empty?
  warn "converted files still naming old accessors, or builtins holding a raw block:\n  " + bad.join("\n  ")
  exit 1
end
