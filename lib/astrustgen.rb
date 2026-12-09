require 'optparse'

# ASTrustGen — the Rust counterpart of ASTro's ASTroGen (astro/lib/astrogen.rb).
#
# Reads a node.def whose NODE_DEF bodies are Rust and generates, per node kind:
#   EVAL_<name>       the evaluator (user body), generic over its children's dispatchers
#   DISPATCH_<name>   the interpreter dispatcher (children dispatched through the node head)
#   ALLOC_<name>      the allocator
#   HASH_<name>       the structural (Merkle) hash
#   SPECIALIZE_<name> the partial evaluator: writes Rust source for a specialized dispatcher
#   DUMP_<name>       an S-expression dumper
#   REPLACE_<name>    child replacement
#
# Where ASTroGen passes a lazy child as (NODE *, dispatcher function pointer) and relies
# on the C compiler to constant-fold the pointer in specialized code, ASTrustGen makes
# the evaluator generic over a `Disp` type per child: the interpreter instantiates it
# with `Dyn` (calls through n.head.dispatcher), a specialized dispatcher with the
# child's own zero-sized SD type, so the static call (and inlining) is guaranteed by
# monomorphization rather than hoped for.
#
# Bodies are copied as written (ASTro's rule: the generator never rewrites an EVAL body, idea.md 2.3).  A lazy child
# reaches the body as a handle built by the glue from the NODE_DEF signature: Lazy<D> (x: NODE), LazyList<L> (xs: NODES),
# LazySpec<D> (x@spec: NODE), in node_head.rs; EVAL_ARG! / EVAL_NTH! / EVAL_EACH! / EVAL_LEN! / EVAL_TEST! / EVAL_SPEC! /
# SPEC_HASH! there are plain macro_rules! calling the handle's methods.  x.node() gives the node pointer to an
# out-of-line helper that dispatches it its own way.
#
# node.def syntax:
#
#   <Rust lines, copied to node_eval.rs>
#   x@spec: NODE      speculated callee: not stored in the node.  At specialize time the embedder's
#                     `spec_target_expr` names a node (or null; never an ancestor) to compile in; the body compares
#                     SPEC_HASH!(x) (0 in the interpreter) with the runtime target's hash and then
#                     calls it statically with EVAL_SPEC!(c, x, <node ptr>, <common args...>).
#   x@bake: u32       a scalar that is not stored in the node: 0 in the interpreter, and in specialized
#                     code the value the embedder's `bake_value_expr` computes at specialize time
#                     (e.g. what kind of callee a call site has seen), so the body can keep one case inline.
#   x@specin: T       a value a speculating caller hands to this node directly: EVAL_SPEC!(c, x, <node ptr>,
#                     <common args...>, <value>) passes it through `Disp::spec`, with no memory in between.
#                     Reached any other way (interpreter, `call`) the body gets the embedder's
#                     `spec_in_load_expr` (e.g. a read from the context); a `spec` that cannot pass it on (Dyn,
#                     a node without @specin) stores it with `spec_in_store_stmt` first.  One type per node.def.
#   NODE_TEST { ... }  (optional, right after a node's body) the node evaluated as a condition:
#                     returns the embedder's `test_type` directly; children with EVAL_TEST!(c, x).
#                     Nodes without one fall back to `test_default` over their value.
#   NODE_DEF [@noinline] [@always_inline] [@canonical=BASE]
#   node_name(c: &mut Ctx, n: *mut Node, <common...>, op: TYPE, ...) -> RESULT?
#   {
#       <Rust body>
#   }
#
# Operand forms:
#   x: NODE           lazy child; evaluate with EVAL_ARG!(c, x) (optionally EVAL_ARG!(c, x, <common args...>))
#   x@eval:  VALUE    eager child: evaluated by the generated glue, the body receives the value
#   xs: NODES         a list of lazy children: EVAL_LEN!(xs), EVAL_NTH!(c, xs, i), and
#                     EVAL_EACH!(c, xs, |c, i, r| ...): every child in order, its result r to the closure.  A
#                     specialized list (its length known) makes the calls in a row (ASTroGen's FOR_EACH_NODE_ARG):
#                     the body keeps the plain loop and the generator unrolls it.  The closure returns the
#                     embedder's `each_type`; `each_stmt` says how a step stops the walk (`?`, say).
#   x@ref: T          T (Default) stored inline in the node; the body receives `&T`, so T keeps its mutable state
#                     in Cell fields (caches etc.): a call site re-entered by recursion holds no `&mut`; not hashed
#   x@hole: T         a bound operand (a site's own value: a line number, say): stored in the node, not hashed,
#                     the body receives `&'static T`, its address in the node.  Code is then shared by every site
#                     of the shape (the node is the binding table: root + constant in a laid-out tree), and the
#                     value is read only where it is used.  SPECIALIZE records each in sc.holes (offset, size).
#                     The embedder may keep it in the node head instead (hook `head_hole?`, a field of
#                     `head_lead_fields`): then the address of a head field at offset 0 is the node's own.
#   x: u32|i32|u64|i64|usize|bool|f64   scalars: hashed and baked into specialized code as literals
#   x: <other T>      opaque: read from the node at run time; hashed through the embedder's hook
#
# Contiguous trees (embedder hook `contiguous?`): `layout_tree(root)` copies a finished tree into one block,
# parents before children.  A descendant then sits at an offset from its ancestor that depends only on the
# tree's shape (which the hash covers), so specialized code addresses every node, and so every inline cache,
# as `root + constant` instead of loading child pointers level by level.  Only laid-out trees are specialized.
#
# Node tag: bits NF_TAG_SHIFT.. of a head's flags are the embedder's (`node_allocated` may set them): not hashed,
# copied by layout_tree, read by no generated code (saruby: the prism node id error_highlight looks up).
#
# Node access: generated code (and the code it emits) reads a node only through the primitives of node_head.rs
# (node_u::<T>(n) -> &T, node_u_mut, node_kind / node_dispatcher / node_flags / node_hash_*, node_head_<lead
# field>), whose `unsafe` carries the contract on NodePtr; the per-node templates have none.
module ASTrustGen
  class << self; attr_accessor :value_type; end
  self.value_type = 'Value'

  class NodeDef
    # DynList::each (the interpreter's EVAL_EACH!): this many children before the loop
    DYN_EACH_UNROLL = 3
    GenTask = Struct.new(:name)
    def self.gen_tasks
      @gen_tasks ||= (superclass.respond_to?(:gen_tasks) ? superclass.gen_tasks.dup : [])
    end
    def self.register_gen_task(name)
      gen_tasks.reject! { |t| t.name == name }
      gen_tasks << GenTask.new(name)
    end
    %i[eval dispatch hash specialize dump replace].each { register_gen_task it }

    def initialize file, opt
      @file = file
      @opt = opt
      @nodes = {}
    end

    class Node
      class Operand
        SCALARS = {
          'u32' => '{}u32', 'i32' => '{}i32', 'u64' => '{}u64', 'i64' => '{}i64',
          'usize' => '{}usize', 'bool' => '{}', 'u8' => '{}u8', 'u16' => '{}u16',
        }
        attr_reader :name, :type
        attr_accessor :owner

        def initialize name, type
          @ref = name.end_with?('@ref')
          @hole = name.end_with?('@hole')
          @child = name.end_with?('@eval')
          @spec = name.end_with?('@spec')
          @bake = name.end_with?('@bake')
          @specin = name.end_with?('@specin')
          @name = name.sub(/@(ref|hole|eval|specin|spec|bake)$/, '')
          @type = type.strip
        end

        def ref? = @ref
        def hole? = @hole
        def head_hole? = @hole && @owner.head_hole?(self)
        # the place of a hole in the node, from `np`
        def hole_place = head_hole? ? "head.#{@name}" : "u.#{@name}"
        # the hole as a place in safe code, `u` the operand struct (a head hole through its accessor)
        def hole_place_expr = head_hole? ? "(*node_head_#{@name}(#{@owner.prefix_names[1]}))" : "u.#{@name}"
        def child? = @child
        def spec? = @spec
        def bake? = @bake
        def specin? = @specin
        def virtual? = @spec || @bake || @specin   # not a field of the node
        def node? = !@ref && !@child && !@spec && @type == 'NODE'
        def nodes? = !@ref && @type == 'NODES'
        def any_node? = child? || node? || nodes?
        def scalar? = !ref? && !hole? && !bake? && SCALARS.key?(@type)
        def f64? = !ref? && !hole? && @type == 'f64'

        # Rust type of the field in the node's operand struct.
        def storage_type
          return 'NodePtr' if child? || node?
          return 'NodeList' if nodes?
          @type
        end

        # Parameter(s) of EVAL_<name>.
        def eval_param
          if ref? then "#{@name}: &#{@type}"
          elsif hole? then @owner.hole_trait(self) ? "#{@name}: H_#{@name}" : "#{@name}: #{@owner.hole_param_type(self)}"
          elsif spec? then "#{@name}: LazySpec<D_#{@name}>"
          elsif child? then "#{@name}: #{@type}"
          elsif node? then "#{@name}: Lazy<D_#{@name}>"
          elsif nodes? then "#{@name}: LazyList<D_#{@name}>"
          else "#{@name}: #{@type}"
          end
        end

        def generic_param
          if node? || spec? then "D_#{@name}: Disp"
          elsif nodes? then "D_#{@name}: DispList"
          elsif hole? && (t = @owner.hole_trait(self)) then "H_#{@name}: #{t}"
          end
        end

        def field(u = 'u') = "#{u}.#{@name}"

        # Rust expression (u64) hashing this operand; `u` names the operand struct.
        def hash_expr(u = 'u')
          f = field(u)
          if child? || node? then "hash_node(#{f})"
          elsif nodes? then "hash_node_list(#{f})"
          elsif ref? || hole? || virtual? then nil
          elsif scalar? then "hash_u64(#{f} as u64)"
          elsif f64? then "hash_u64(#{f}.to_bits())"
          else @owner.opaque_hash_expr(self, f)
          end
        end

        # Rust statement(s) in SPECIALIZE_ appending this operand's EVAL argument
        # to `a` (a Vec<String>) — the baked literal, or a read from the node.
        def specialize_arg
          f = "u.#{@name}"
          if ref? then "a.push(\"&u.#{@name}\".to_string());"
          elsif hole?
            at = "n as usize + std::mem::offset_of!(NodeOf<#{@owner.struct_name}>, #{hole_place})"
            read = "a.push(\"#{ASTrustGen.rust_str(@owner.hole_arg_expr(self, hole_place_expr))}\".to_string());"
            push = "if sc.spec_depth == 0 { sc.holes.push((#{at}, std::mem::size_of::<#{@type}>())); } "
            pe = @owner.hole_patch_expr(self)
            item = ASTrustGen.rust_str(@owner.hole_patch_item(self))
            ty = @owner.hole_trait(self) ? "t_#{@name} = \"H_%SYM%\".replace(\"%SYM%\", &s); " : ""
            # patch binding: inside an entry's own tree the argument names the hole's symbol
            pe ? push + "if let Some(s) = sc.hole_sym(\"#{@name}\", #{at}, \"#{item}\") { #{ty}a.push(\"#{ASTrustGen.rust_str(pe)}\".replace(\"%SYM%\", &s)); } else { #{read} }" : push + read
          elsif spec? then "a.push(format!(\"LazySpec::new({}u64)\", h_#{@name}));"
          elsif bake? then "a.push(format!(\"#{SCALARS[@type]}\", #{@owner.bake_value_expr(self)}));"
          elsif specin? then "a.push(\"#{ASTrustGen.rust_str(@owner.spec_in_load_expr(self))}\".to_string());"
          elsif child? then "a.push(\"#{ASTrustGen.rust_str(@owner.child_storage_expr(self))}\".to_string());"
          elsif node? then @owner.contiguous? ? "a.push(format!(\"#{@owner.lazy_new('Lazy', '{}')}\", child_ptr_expr(n, u.#{@name})));" : "a.push(\"#{@owner.lazy_new('Lazy', "u.#{@name}")}\".to_string());"
          elsif nodes? then "a.push(\"#{@owner.lazy_new('LazyList', @owner.contiguous? ? "list_base(#{@owner.prefix_names[1]})" : "u.#{@name}")}\".to_string());"
          elsif scalar? then "a.push(format!(\"#{SCALARS[@type]}\", #{f}));"
          elsif f64? then "a.push(format!(\"f64::from_bits({}u64)\", #{f}.to_bits()));"
          else @owner.opaque_specialize_arg(self, f)
          end
        end

        def dump_stmt
          f = "u.#{@name}"
          if virtual? then ""
          elsif child? || node? then "dump_node(out, #{f});"
          elsif nodes? then "out.push('['); for (i, x) in #{f}.iter().enumerate() { if i > 0 { out.push(' '); } dump_node(out, *x); } out.push(']');"
          elsif ref? then "out.push_str(\"<#{@name}>\");"
          elsif hole? then "out.push_str(&format!(\"{:?}\", #{hole_place_expr}));"
          elsif scalar? || f64? then "out.push_str(&format!(\"{:?}\", #{f}));"
          else @owner.opaque_dump_stmt(self, f)
          end
        end
      end

      attr_reader :name, :operands, :prefix_params

      def initialize name, params_str, ret, option
        @name = name
        @ret = ret
        @option = option&.split(/\s+/) || []
        parse_operands(params_str)
      end

      # ---- embedder hooks ----------------------------------------------------
      # Common parameters shared by every dispatcher (default `c, n`).
      def common_param_count = 2
      def result_type = @ret || ASTrustGen.value_type
      # Extract the value from a child dispatcher's result inside DISPATCH/SD glue
      # (e.g. `e?` when the result is a Result).
      def unwrap_expr(e) = e
      # Condition mode (NODE_TEST / EVAL_TEST!): its result type, and how a value result becomes one. nil = off.
      def test_type = nil
      def test_default(e) = e
      # EVAL_EACH!: what the closure gets for a child's result `e` (`e?` passes the value and stops at an Err) and its
      # type; what the closure and the walk return, one step as a statement (`e?;` stops at an Err), the end.
      def each_arg_type = result_type
      def each_arg(e) = e
      def each_type = "()"
      def each_stmt(e) = "#{e};"
      def each_ok = "()"
      # Opaque (non-scalar, non-node) operands: hash / specialize / dump.
      def opaque_hash_expr(op, f) = "0u64"
      def opaque_specialize_arg(op, f) = "a.push(\"u.#{op.name}\".to_string());"
      def opaque_dump_stmt(op, f) = "out.push_str(\"<#{op.name}>\");"
      # Hook expressions run in safe code with `n` (the node) and `u` (its operand struct, &T) in scope.
      # @spec operand: Rust expr (NodePtr, null = none) evaluated at specialize time.
      def spec_target_expr(op) = "std::ptr::null_mut()"
      # @spec operand whose target is being specialized now (recursion): the target regardless of size, or nil
      # (the call stays dynamic).  Such a site gets `R_<hash>`, a direct call of the target's specialized entry
      # (`S_<hash>::run`, with the @specin value as a parameter); `rec_call_stmt` runs before that call.
      def spec_rec_target_expr(op) = nil
      def rec_call_stmt = ""
      # How S_<hash>::run takes the @specin value (default: as it is): its type, and the conversions to and from it.
      def rec_spec_in_type(t) = t
      def rec_pass_expr(v) = v
      def rec_unpass_expr(v) = v
      # @bake operand: Rust expr of the operand's type, evaluated at specialize time.
      def bake_value_expr(op) = "0"
      # @specin operand: the value when no speculating caller passed it, and how a `spec` that cannot
      # pass it on leaves it where that expression reads it (`var` names the value).
      def spec_in_load_expr(op) = "Default::default()"
      def spec_in_store_stmt(var) = "let _ = #{var};"
      # @hole operand kept in the node head (a field of NodeDef#head_lead_fields) rather than the operand struct.
      def head_hole?(op) = false
      # @hole: the body's parameter type, its argument read through the node at `place`, and for patch binding
      # its argument from the hole's symbol %SYM% (a link-time constant the loader resolves; nil: never patched)
      def hole_param_type(op) = "&'static #{op.type}"
      def hole_arg_expr(op, place) = "&#{place}"
      def hole_patch_expr(op) = nil
      # A hole whose type tells where its value is: the body is generic over a trait (non-nil) and takes
      # `hole_dyn_type` from hole_arg_expr (interpreter, unbound sites) or, bound, the unit struct H_%SYM%
      # (hole_patch_expr "H_%SYM%"), whose impls hole_patch_item gives (Rust items, %SYM% the symbol).
      def hole_trait(op) = nil
      def hole_dyn_type(op) = nil
      def hole_patch_item(op) = ""
      # Trees are laid out by layout_tree and specialized code reaches children at constant offsets.
      def contiguous? = false
      def dispatch_prologue = ""
      # @eval storage: where an eager child's value lives between its evaluation and the
      # node body (the counterpart of ASTroGen's child_storage_decl / child_storage_expr).
      #   child_storage_stmt(op, value)  the statement that evaluates and keeps it; emitted once
      #                                  per @eval, in operand order, in DISPATCH and SD glue
      #   child_storage_expr(op)         the argument passed to EVAL
      # Default: a Rust local — right with no GC, or with one that scans the machine stack.
      # A precise-GC embedder stages the value in a root-scanned slot instead, e.g.
      #   def child_storage_stmt(op, value) = "*fp.add(#{base + child_index(op)}) = #{value};"
      #   def child_storage_expr(op) = "*fp.add(#{base + child_index(op)})"
      #   ks: Rust expression of the node's kslot (the specializer passes the placeholder "@KSLOT@", a baked literal)
      def child_storage_stmt(op, value, ks: "u.kslot as u32") = "let v_#{op.name} = #{value};"
      def child_storage_expr(op) = "v_#{op.name}"
      # Optional, for an embedder whose keep is a store: a Rust bool expression (at specialization time) that is true when
      # the child `op` needs no keep (its value is never a heap reference).  The specializer then emits child_plain_stmt
      # for it, child_keep_stmt (the keep alone, `i` = its number) otherwise, and child_reread_stmt(earlier child, its number)
      # after the last child.  nil = every child goes through child_storage_stmt.
      def child_skip_expr(op) = nil
      # With child_skip_expr: a Rust bool expression, true when running child `op` cannot move a kept value (no GC point);
      # an earlier kept child is read back after the last child only if some later child may.
      def child_nomove_expr(op) = child_skip_expr(op)
      # Text around the EVAL call of DISPATCH and SD glue (no braces): what keeps the children stored by
      # child_storage_stmt until the body returns.  Default: nothing.
      def child_eval_pre = ""
      def child_eval_post = ""
      # Position of `op` among this node's @eval operands.
      def child_index(op) = @operands.select(&:child?).index(op)

      def no_inline? = @option.include?('@noinline')
      def always_inline? = @option.include?('@always_inline')
      def canonical_name
        o = @option.find { it.start_with?('@canonical=') }
        o ? o.sub('@canonical=', '') : @name
      end

      # ------------------------------------------------------------------------
      def split_params(str)
        depth = 0; cur = +""; out = []
        str.each_char do |ch|
          case ch
          when '<', '(', '[' then depth += 1
          when '>', ')', ']' then depth -= 1
          end
          if ch == ',' && depth == 0 then out << cur; cur = +"" else cur << ch end
        end
        out << cur unless cur.strip.empty?
        out.map(&:strip)
      end

      def parse_operands str
        ps = split_params(str)
        @prefix_params = ps.shift(common_param_count)
        @operands = ps.map do |p|
          raise "ill-formed operand: #{p}" unless /\A([a-zA-Z_][a-zA-Z0-9_]*(?:@ref|@hole|@eval|@specin|@spec|@bake)?)\s*:\s*(.+)\z/ =~ p
          op = self.class::Operand.new($1, $2)
          op.owner = self
          op
        end
      end

      def prefix_names = @prefix_params.map { it.split(':').first.strip }
      def extra_call_args = prefix_names.drop(2)
      def struct_name = "#{@name}_struct"

      def parse_body lines
        head = lines.shift.chomp
        raise "illformed body header: #{head.inspect} (#{@name})" unless head == "{"
        @body = +""
        loop do
          line = lines.shift or raise "unterminated body: #{@name}"
          line = line.chomp
          break if line == "}"
          @body << line << "\n"
        end
      end

      attr_reader :test_body
      def parse_test_body lines
        main, @body = @body, nil
        parse_body(lines)
        @test_body, @body = @body, main
      end

      # The handle of a lazy child given to the body: `Kind::new(first, <the glue's common args>)` (the head's Lazy /
      # LazyList / LazySpec).  Bodies are copied as written; EVAL_ARG! etc. are macro_rules! of node_head.rs.
      def lazy_new(kind, first) = "#{kind}::new(#{([first] + extra_call_args).join(', ')})"

      def generics
        g = @operands.filter_map(&:generic_param)
        g.empty? ? "" : "<#{g.join(', ')}>"
      end

      def build_eval
        params = (@prefix_params + @operands.map(&:eval_param)).join(', ')
        <<~RS
        #[inline(always)]
        #[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
        pub fn EVAL_#{@name}#{generics}(#{params}) -> #{result_type} {
        #{@body}}
        #{build_eval_test(params)}
        RS
      end

      def build_eval_test(params)
        return "" unless @test_body
        <<~RS
        #[inline(always)]
        #[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
        pub fn EVAL_TEST_#{@name}#{generics}(#{params}) -> #{test_type} {
        #{@test_body}}
        RS
      end

      # Embedder hook: a node with @eval operands carries `kslot`, the index in its frame of its first kept child's
      # slot (the embedder's compiler sets it through KindKslots, assign_kslots).
      def kept_slot? = false
      def kslot_field? = kept_slot? && @operands.any?(&:child?)

      def build_struct
        fields = @operands.reject { it.virtual? || it.head_hole? }.map { "    pub #{it.name}: #{it.storage_type}," }
        fields << "    pub kslot: u16," if kslot_field?
        <<~RS
        #[allow(non_camel_case_types)]
        #[repr(C)]
        pub struct #{struct_name} {
        #{fields.join("\n")}
        }
        RS
      end

      def alloc_params = @operands.reject { it.ref? || it.virtual? }.map { "#{it.name}: #{it.storage_type}" }.join(', ')

      def build_alloc
        inits = @operands.reject { it.virtual? || it.head_hole? }.map { it.ref? ? "#{it.name}: Default::default()" : it.name }
        inits << "kslot: 0" if kslot_field?
        head =@operands.select(&:head_hole?).map { "h.#{it.name} = #{it.name}; " }.join
        <<~RS
        #[allow(non_snake_case)]
        pub fn ALLOC_#{@name}(#{alloc_params}) -> NodePtr {
            node_allocate_with(&KIND_#{@name}, #{struct_name} { #{inits.join(', ')} }, |#{head.empty? ? '_' : 'h'}| { #{head}})
        }
        RS
      end

      def build_kind
        <<~RS
        #[allow(non_upper_case_globals)]
        pub static KIND_#{@name}: NodeKind = NodeKind {
            name: "#{@name}",
            default_dispatcher: DISPATCH_#{@name},
            hash_func: HASH_#{@name},
            profile: PROF_#{@name},
            holes: #{@operands.count(&:hole?)},
            specializer: SPECIALIZE_#{@name},
            dumper: DUMP_#{@name},
            replacer: REPLACE_#{@name},
            no_inline: #{no_inline?},
            size: std::mem::size_of::<NodeOf<#{struct_name}>>(),
            children: CHILDREN_#{@name},
            nkept: #{@operands.count(&:child?)},
            kslots: KSLOTS_#{@name},
        };
        const _: () = assert!(std::mem::size_of::<NodeOf<#{struct_name}>>() % 8 == 0 && std::mem::align_of::<NodeOf<#{struct_name}>>() <= 8);
        impl NodeStruct for #{struct_name} { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_#{@name} } }
        RS
      end

      # CHILDREN_<name>(n, own, f): f on every child pointer slot, in operand order (lists element by element).
      # own: first give n lists of its own (a copy made by layout_tree must not rewrite the original's lists).
      def build_children
        stmts = @operands.map do |op|
          if op.child? || op.node? then "    f(&mut u.#{op.name});"
          elsif op.nodes? then "    if own { let mut l = u.#{op.name}.to_vec(); for x in l.iter_mut() { f(x); } u.#{op.name} = Box::leak(l.into_boxed_slice()); } else { for &x in u.#{op.name}.iter() { f(&mut { x }); } }"
          end
        end.compact
        <<~RS
        #[allow(non_snake_case, unused_variables)]
        fn CHILDREN_#{@name}(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
            let u = node_u_mut::<#{struct_name}>(n);
        #{stmts.join("\n")}
        }
        RS
      end

      # KSLOTS_<name>(n, base, f): this node's kept children use the frame slots base, base+1, ...; f(child, base of the
      # child) for every child: @eval number i is evaluated while i earlier ones are kept, a lazy one (NODE / NODES)
      # while all of them are.
      def build_kslots
        k = @operands.count(&:child?)
        i = -1
        stmts = @operands.map do |op|
          if op.child? then i += 1; "    f(u.#{op.name}, base + #{i});"
          elsif op.node? then "    f(u.#{op.name}, base + #{k});"
          elsif op.nodes? then "    for &x in u.#{op.name}.iter() { f(x, base + #{k}); }"
          end
        end.compact
        set = kslot_field? ? "    u.kslot = base as u16;" : ""
        <<~RS
        #[allow(non_snake_case, unused_variables)]
        fn KSLOTS_#{@name}(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
            let u = node_u_mut::<#{struct_name}>(n);
        #{set}
        #{stmts.join("\n")}
        }
        RS
      end

      # Argument list for EVAL in DISPATCH and SD bodies.
      def eval_call_args
        args = prefix_names.dup
        @operands.each do |op|
          if op.ref? then args << "&u.#{op.name}"
          elsif op.hole? then args << hole_arg_expr(op, op.hole_place_expr)
          elsif op.spec? then args << "LazySpec::new(0u64)"
          elsif op.bake? then args << "0"
          elsif op.specin? then args << spec_in_load_expr(op)
          elsif op.child? then args << child_storage_expr(op)
          elsif op.node? then args << lazy_new('Lazy', "u.#{op.name}")
          elsif op.nodes? then args << lazy_new('LazyList', "u.#{op.name}")
          else args << "u.#{op.name}"
          end
        end
        args.join(', ')
      end

      def turbofish(types) = types.empty? ? "" : "::<#{types.join(', ')}>"

      def child_eval_stmts(disp_of)
        @operands.select(&:child?).map do |op|
          "    #{child_storage_stmt(op, unwrap_expr("<#{disp_of.(op)} as Disp>::call(#{(prefix_names.take(1) + ["u.#{op.name}"] + extra_call_args).join(', ')})"))}"
        end
      end

      def build_dispatch
        ty = @operands.filter_map { it.generic_param ? (it.hole? ? hole_dyn_type(it) : it.nodes? ? "DynList" : "Dyn") : nil }
        <<~RS
        #[allow(non_snake_case, unused_variables)]
        pub fn DISPATCH_#{@name}(#{@prefix_params.join(', ')}) -> #{result_type} {
        #{dispatch_prologue}    let u = node_u::<#{struct_name}>(#{prefix_names[1]});
        #{child_eval_stmts(->(_) { "Dyn" }).join("\n")}
            #{child_eval_pre}EVAL_#{@name}#{turbofish(ty)}(#{eval_call_args})#{child_eval_post}
        }
        RS
      end

      def build_hash
        hs = @operands.filter_map(&:hash_expr).map { "    h = hash_merge(h, #{it});" }
        hs << "    h = hash_merge(h, hash_u64(u.kslot as u64));" if kslot_field?
        <<~RS
        #[allow(non_snake_case, unused_unsafe, unused_variables, unused_mut)]
        fn HASH_#{@name}(n: NodePtr) -> u64 {
            let u = node_u::<#{struct_name}>(n);
            let mut h = hash_str("#{canonical_name}");
        #{hs.join("\n")}
            h
        }
        #{build_prof}
        RS
      end

      # PROF_<name>(pc, n): what specialization bakes into n's subtree besides its structure: every @bake value
      # and, for every @spec operand, the target it would compile in (its hash and, recursively, its profile).
      # An entry's SD is named by hash_merge(structural hash, profile) (SpecCtx::hopt), so a name never
      # stands for code baked from another profile.
      def build_prof
        stmts = @operands.map do |op|
          if op.child? || op.node? then "    h = hash_merge(h, profile_node(pc, u.#{op.name}));"
          elsif op.nodes? then "    for x in u.#{op.name}.iter() { h = hash_merge(h, profile_node(pc, *x)); }"
          elsif op.bake? then "    h = hash_merge(h, hash_u64((#{bake_value_expr(op)}) as u64));"
          elsif op.spec?
            ts = [spec_target_expr(op), spec_rec_target_expr(op)].compact
            ts.map { |t| "    { let p: NodePtr = #{t}; h = hash_merge(h, if p.is_null() { 0 } else { hash_merge(hash_node(p), profile_node(pc, p)) }); }" }.join("\n")
          end
        end.compact
        <<~RS
        #[allow(non_snake_case, unused_unsafe, unused_variables, unused_mut, unused_braces, unused_parens)]
        fn PROF_#{@name}(pc: &mut ProfCtx, n: NodePtr) -> u64 {
            let u = node_u::<#{struct_name}>(n);
            let mut h = hash_str("#{@name}");
        #{stmts.join("\n")}
            h
        }
        RS
      end

      def build_dump
        parts = @operands.map { "    out.push(' '); #{it.dump_stmt}" }
        <<~RS
        #[allow(non_snake_case, unused_unsafe, unused_variables)]
        fn DUMP_#{@name}(out: &mut String, n: NodePtr) {
            let u = node_u::<#{struct_name}>(n);
            out.push_str("(#{@name}");
        #{parts.join("\n")}
            out.push(')');
        }
        RS
      end

      def build_replace
        stmts = @operands.map do |op|
          if op.child? || op.node? then "    if u.#{op.name} == old { u.#{op.name} = new; }"
          elsif op.nodes? then "    if u.#{op.name}.contains(&old) { u.#{op.name} = Box::leak(u.#{op.name}.iter().map(|&x| if x == old { new } else { x }).collect::<Vec<_>>().into_boxed_slice()); }"
          end
        end.compact
        <<~RS
        #[allow(non_snake_case, unused_variables)]
        fn REPLACE_#{@name}(n: NodePtr, old: NodePtr, new: NodePtr) {
            let u = node_u_mut::<#{struct_name}>(n);
        #{stmts.join("\n")}
        }
        RS
      end

      # SPECIALIZE_<name>(sc, n) -> String: emits (once per name) a zero-sized type
      # `T_<hash of its code>` implementing Disp whose call() is EVAL_<name> instantiated with the
      # children's SD types and the scalar operands baked in; returns the type name.
      def build_specialize_test(params, child_glue, tf)
        return "" unless @test_body
        <<~RS.chomp
            body.push_str(&format!("    #[inline(always)]\\n    fn test(#{params}) -> #{test_type} {{\\n"));
            body.push_str(&format!("        let u = node_u::<#{struct_name}>({});\\n", "#{prefix_names[1]}"));
        #{child_glue.join("\n")}
            body.push_str(&format!("        #{child_eval_pre}EVAL_TEST_#{@name}{}({})#{child_eval_post}\\n    }}\\n", #{tf}, a.join(", ")));
        RS
      end

      # A node with a @specin operand: its `spec` takes the value as a parameter instead of loading it.
      def build_specialize_spec(params, child_glue, tf)
        op = @operands.find(&:specin?) or return ""
        idx = @prefix_params.size + @operands.index(op)
        <<~RS.chomp
            let a_spec: Vec<String> = a.iter().enumerate().map(|(i, x)| if i == #{idx} { "#{op.name}".to_string() } else { x.clone() }).collect();
            body.push_str(&format!("    #[inline(always)]\\n    fn spec(#{params}, #{op.name}: #{op.type}) -> #{result_type} {{\\n"));
            body.push_str(&format!("        let u = node_u::<#{struct_name}>({});\\n", "#{prefix_names[1]}"));
        #{child_glue.join("\n")}
            body.push_str(&format!("        #{child_eval_pre}EVAL_#{@name}{}({})#{child_eval_post}\\n    }}\\n", #{tf}, a_spec.join(", ")));
        RS
      end

      def build_specialize
        if no_inline?
          return <<~RS
          #[allow(non_snake_case)]
          fn SPECIALIZE_#{@name}(_sc: &mut SpecCtx, _n: NodePtr) -> String { "Dyn".to_string() }
          RS
        end
        child_types = @operands.map do |op|
          if op.hole? && hole_trait(op)
            "    let mut t_#{op.name} = \"#{hole_dyn_type(op)}\".to_string();"
          elsif op.child? || op.node?
            "    let t_#{op.name} = specialize_node(sc, u.#{op.name});"
          elsif op.nodes?
            "    let t_#{op.name} = specialize_list(sc, &u.#{op.name}#{contiguous? ? ", n" : ""});"
          elsif op.spec?
            rec = spec_rec_target_expr(op)
            dyn = rec ? "{ let q: NodePtr = #{rec}; if sc.spec_max_depth > 0 && !q.is_null() && sc.open.contains(&hash_node(q)) { (specialize_rec(sc, q), hash_node(q)) } else { (\"Dyn\".to_string(), 0u64) } }" : "(\"Dyn\".to_string(), 0u64)"
            # a (small) recursion target is compiled into its own sites once; the copy's sites call it (R_)
            open_case = rec ? "if sc.rec_unroll && sc.unrolled.insert(hash_node(p)) { sc.spec_depth += 1; let t = specialize_open(sc, p); sc.spec_depth -= 1; sc.unrolled.remove(&hash_node(p)); (t, hash_node(p)) } else #{dyn}" : dyn
            "    let (t_#{op.name}, h_#{op.name}) = { let p: NodePtr = #{spec_target_expr(op)}; if p.is_null() || sc.spec_depth >= sc.spec_max_depth { #{dyn} } else if sc.open.contains(&hash_node(p)) { #{open_case} } else { sc.spec_depth += 1; let t = specialize_node(sc, p); sc.spec_depth -= 1; (t, hash_node(p)) } };"
          end
        end.compact
        generic_names = @operands.select(&:generic_param).map { "t_#{it.name}" }
        kids = @operands.select(&:child?)
        child_glue = kids.map do |op|
          # \u0001 stands for the child's dispatcher type until the statement is escaped for format!
          # \u0002 stands for the child's node pointer (contiguous trees: an offset from this node)
          disp = "<\u0001 as Disp>::call(#{(prefix_names.take(1) + [contiguous? ? "\u0002" : "u.#{op.name}"] + extra_call_args).join(', ')})"
          esc = ->(t) { ASTrustGen.rust_str(t).gsub('{', '{{').gsub('}', '}}').sub("\u0001", '{}').sub("\u0002", '{}') }
          args = "t_#{op.name}#{contiguous? ? ", child_ptr_expr(n, u.#{op.name})" : ""}"
          # the node's kslot is baked as a literal (build_hash has it, so equal names mean equal slots)
          ksub = kslot_field? ? ".replace(\"@KSLOT@\", &u.kslot.to_string())" : ""
          if (skip = child_skip_expr(op))
            # a child that needs no keep (child_skip_expr: decided by the child node, which the hash covers) is a plain let;
            # the last child rereads the earlier kept ones that a later, non-skipped child could have moved
            j = kids.index(op)
            value = unwrap_expr(disp)
            rr = kids[0...j].each_with_index.map do |k, kj|
              later = kids[(kj + 1)..].map { "nm_#{it.name}" }.join(' && ')
              "if !sk_#{k.name} && !(#{later}) { st.push_str(\"        #{ASTrustGen.rust_str(child_reread_stmt(k, kj, '@KSLOT@'))}\\n\"); }"
            end
            rr = op == kids.last ? rr.join(' ') : ''
            "    let sk_#{op.name} = #{skip};\n    let nm_#{op.name} = #{child_nomove_expr(op)};\n" \
            "    { let mut st = if sk_#{op.name} { format!(\"        #{esc.(child_plain_stmt(op, value))}\\n\", #{args}) } else { format!(\"        #{esc.(child_keep_stmt(op, j, value, '@KSLOT@'))}\\n\", #{args}) }; #{rr} body.push_str(&st#{ksub}); }"
          else
            "    body.push_str(&format!(\"        #{esc.(child_storage_stmt(op, unwrap_expr(disp), ks: '@KSLOT@'))}\\n\", #{args})#{ksub});"
          end
        end
        tf = generic_names.empty? ? '""'.dup : "format!(\"::<#{generic_names.map { '{}' }.join(', ')}>\", #{generic_names.join(', ')})"
        params = @prefix_params.join(', ')
        <<~RS
        #[allow(non_snake_case, unused_mut, unused_unsafe, unused_variables)]
        fn SPECIALIZE_#{@name}(sc: &mut SpecCtx, n: NodePtr) -> String {
            let own_hash = hash_node(n);
            let was_open = !sc.open.insert(own_hash);
            let u = node_u::<#{struct_name}>(n);
        #{child_types.join("\n")}
            let mut a: Vec<String> = vec![#{prefix_names.map { "\"#{it}\".to_string()" }.join(', ')}];
        #{@operands.map { "    " + it.specialize_arg }.join("\n")}
            if !was_open { sc.open.remove(&own_hash); }
            // named by its code (children's names, baked operands, bound holes are in it): equal code is
            // one item, whichever entry or position it was reached from
            let mut body = String::new();
            body.push_str(&format!("impl Disp for @SELF@ {{\\n    #[inline(always)]\\n    fn call(#{params}) -> #{result_type} {{\\n"));
            body.push_str(&format!("        let u = node_u::<#{struct_name}>({});\\n", "#{prefix_names[1]}"));
        #{child_glue.join("\n")}
            body.push_str(&format!("        #{child_eval_pre}EVAL_#{@name}{}({})#{child_eval_post}\\n    }}\\n", #{tf}, a.join(", ")));
        #{build_specialize_test(params, child_glue, tf)}
        #{build_specialize_spec(params, child_glue, tf)}
            body.push_str("}\n");
            let name = format!("T_{:016x}", hash_str(&body));
            if sc.emitted.insert(name.clone()) {
                sc.out.push_str(&format!("pub struct {};\\n", name));
                if sc.comments { sc.out.push_str("// "); dump_node(&mut sc.out, n); sc.out.push('\\n'); }
                sc.out.push_str(&body.replace("@SELF@", &name));
            }
            name
        }
        RS
      end
    end

    def parse_def_head(lines, option)
      head = lines.shift.chomp
      if /\A(\w+)\((.*)\)\s*(?:->\s*(.+?))?\s*\z/ =~ head
        self.class::Node.new($1, $2, $3, option)
      else
        raise "illformed node header: #{head}"
      end
    end

    def parse
      lines = File.readlines(@opt[:input])
      @header = []
      while line = lines.shift
        if /\ANODE_DEF(\s+(@.+))?\s*\z/ =~ line.chomp
          node = parse_def_head(lines, $2)
          raise "duplicate node #{node.name}" if @nodes[node.name]
          @nodes[node.name] = node
          node.parse_body(lines)
        elsif line.chomp == "NODE_TEST"
          node = @nodes.values.last or raise "NODE_TEST without a node"
          raise "NODE_TEST needs the embedder's test_type (#{node.name})" unless node.test_type
          node.parse_test_body(lines)
        else
          @header << line.chomp
        end
      end
    end

    def banner = "// This file is auto-generated from #{File.basename(@file)} by astrustgen. Do not edit.\n"

    def first = @nodes.values.first

    # Embedder hooks: extra NodeHead fields (Rust field decls) and their initializers.
    def head_extra_fields = ""
    def head_extra_inits = ""
    # head fields placed first (offset 0: see @hole); their initializers go in head_extra_inits
    def head_lead_fields = ""
    # a statement run on each node layout_tree has just copied (`d` the copy, `k` its kind); default none
    def laid_stmt = ""
    # a head hole's place: a field written only by ALLOC (node_allocate_with), so a borrow of it may live long
    def head_lead_accessors
      head_lead_fields.scan(/pub (\w+): ([^,]+),/).map { |f, t| "#[inline(always)] pub fn node_head_#{f}<'a>(n: NodePtr) -> &'a #{t.strip} { unsafe { &(*n).head.#{f} } }" }.join("\n")
    end

    def build_head
      n = first
      params = n.prefix_params
      ptypes = params.map { it.split(':', 2).last.strip }
      pnames = n.prefix_names
      sins = @nodes.values.flat_map(&:operands).select(&:specin?).map(&:type).uniq
      raise "@specin operands of different types: #{sins.join(', ')}" if sins.size > 1
      spec_in = sins.first
      sin_op = @nodes.values.lazy.map { |x| [x, x.operands.find(&:specin?)] }.find { it[1] }
      esc = ->(s) { ASTrustGen.rust_str(s).gsub('{', '{{').gsub('}', '}}') }
      rec_load = sin_op ? ", #{esc.(n.rec_pass_expr(sin_op[0].spec_in_load_expr(sin_op[1])))}" : ''
      rec_pass = spec_in ? ", #{esc.(n.rec_pass_expr('a'))}" : ''
      rec_unpass = spec_in ? ", #{esc.(n.rec_unpass_expr('a'))}" : ''
      rec_in = spec_in ? ", a: #{n.rec_spec_in_type(spec_in)}" : ''
      rec_stmt = n.rec_call_stmt.empty? ? '' : esc.(n.rec_call_stmt) + ' '
      <<~RS
      #{banner}
      pub type DispatchFn = fn(#{ptypes.join(', ')}) -> #{n.result_type};
      pub type NodePtr = *mut Node;
      pub type NodeList = &'static [NodePtr];

      pub struct NodeKind {
          pub name: &'static str,
          pub default_dispatcher: DispatchFn,
          pub hash_func: fn(NodePtr) -> u64,
          pub profile: fn(&mut ProfCtx, NodePtr) -> u64,
          pub holes: usize,   // bound operands (@hole) of the node itself
          pub specializer: fn(&mut SpecCtx, NodePtr) -> String,
          pub dumper: fn(&mut String, NodePtr),
          pub replacer: fn(NodePtr, NodePtr, NodePtr),
          pub no_inline: bool,
          pub size: usize,
          pub children: fn(NodePtr, bool, &mut dyn FnMut(&mut NodePtr)),
          pub nkept: usize,   // @eval operands
          pub kslots: fn(NodePtr, u32, &mut dyn FnMut(NodePtr, u32)),
      }

      pub const NF_HAS_HASH: u32 = 1;
      pub const NF_SPECIALIZING: u32 = 2;
      pub const NF_NO_INLINE: u32 = 4;
      pub const NF_LAID: u32 = 8;        // part of a block made by layout_tree
      pub const NF_TAG_SHIFT: u32 = 8;   // bits 8..: the embedder's tag

      #[repr(C)]
      pub struct NodeHead {
      #{head_lead_fields}
          pub flags: u32,
          pub dispatcher: DispatchFn,
          pub kind: &'static NodeKind,
          pub hash: u64,
      #{head_extra_fields}
      }
      #[repr(C)]
      pub struct Node { pub head: NodeHead }
      #[repr(C)]
      pub struct NodeOf<T> { pub head: NodeHead, pub u: T }

      pub fn node_allocate<T>(kind: &'static NodeKind, u: T) -> NodePtr { node_allocate_with(kind, u, |_| {}) }
      /// node_allocate, `init` setting head fields (head holes) before the node is shared.
      pub fn node_allocate_with<T>(kind: &'static NodeKind, u: T, init: impl FnOnce(&mut NodeHead)) -> NodePtr {
          let mut b = Box::new(NodeOf { head: NodeHead {
              dispatcher: kind.default_dispatcher, kind, hash: 0,
              flags: if kind.no_inline { NF_NO_INLINE } else { 0 },
              #{head_extra_inits}
          }, u });
          init(&mut b.head);
          let n = Box::into_raw(b) as NodePtr;
          node_allocated(n);
          n
      }

      // ---- node access: the generated code's only unsafe (sample/saruby/docs/unsafe_catalog.md "generated code") ----
      // Contract on every NodePtr given to these (the generator's manual invariant): non-null, made by
      // node_allocate / layout_tree, and live for as long as the returned borrow is used.
      /// The operand struct type of a node kind.
      pub trait NodeStruct { fn kind() -> &'static NodeKind; }
      /// n's operand struct; n is of T's kind (checked in debug builds).  Operand fields other than the Cell state of @ref
      /// are not written while a borrow lives (only CHILDREN / REPLACE write, through node_u_mut).
      #[inline(always)]
      pub fn node_u<'a, T: NodeStruct>(n: NodePtr) -> &'a T {
          debug_assert!(std::ptr::eq(node_kind(n), T::kind()));
          // SAFETY: the contract above
          unsafe { &(*(n as *const NodeOf<T>)).u }
      }
      /// n's operand struct to rewrite (a copy in layout_tree, REPLACE): no other borrow of it lives.
      #[inline(always)]
      pub fn node_u_mut<'a, T: NodeStruct>(n: NodePtr) -> &'a mut T {
          debug_assert!(std::ptr::eq(node_kind(n), T::kind()));
          // SAFETY: the contract above, and unique
          unsafe { &mut (*(n as *mut NodeOf<T>)).u }
      }
      // head fields one at a time, so no borrow of the head overlaps a write of another field
      #[inline(always)] pub fn node_kind(n: NodePtr) -> &'static NodeKind { unsafe { (*n).head.kind } }
      #[inline(always)] pub fn node_dispatcher(n: NodePtr) -> DispatchFn { unsafe { (*n).head.dispatcher } }
      #[inline(always)] pub fn node_flags(n: NodePtr) -> u32 { unsafe { (*n).head.flags } }
      #[inline(always)] pub fn node_set_flags(n: NodePtr, f: u32) { unsafe { (*n).head.flags = f; } }
      #[inline(always)] pub fn node_hash_set(n: NodePtr, h: u64) { unsafe { (*n).head.hash = h; } }
      #[inline(always)] pub fn node_hash_get(n: NodePtr) -> u64 { unsafe { (*n).head.hash } }
      #{head_lead_accessors}
      /// Copy the tree under `root` into one block, parents before children in operand order, and
      /// return the copy.  The original stays valid (other holders of its nodes are unaffected).
      pub fn layout_tree(root: NodePtr) -> NodePtr {
          fn size(n: NodePtr) -> usize {
              if n.is_null() { return 0; }
              let k = node_kind(n);
              let mut s = k.size;
              (k.children)(n, false, &mut |c| s += size(*c));
              s
          }
          fn copy(n: NodePtr, at: &mut *mut u8) -> NodePtr {
              let k = node_kind(n);
              let d = *at;
              // SAFETY: n is k.size bytes; d has k.size bytes left of the block size() measured
              unsafe { std::ptr::copy_nonoverlapping(n as *const u8, d, k.size); }
              *at = d.wrapping_add(k.size);
              let d = d as NodePtr;
              node_set_flags(d, node_flags(d) | NF_LAID);#{laid_stmt.empty? ? '' : ' ' + laid_stmt}
              (k.children)(d, true, &mut |c| if !c.is_null() { *c = copy(*c, at); });
              d
          }
          if root.is_null() { return root; }
          let mut at = Box::leak(vec![0u64; size(root) / 8].into_boxed_slice()).as_mut_ptr() as *mut u8;
          copy(root, &mut at)
      }
      pub fn node_laid(n: NodePtr) -> bool { !n.is_null() && node_flags(n) & NF_LAID != 0 }
      /// Specialized code's pointer to child `c` of `n` (contiguous trees): an address only, node_u reads it.
      pub fn child_ptr_expr(n: NodePtr, c: NodePtr) -> String {
          if c.is_null() { "std::ptr::null_mut()".to_string() } else { format!("#{pnames[1]}.wrapping_byte_offset({}isize)", c as isize - n as isize) }
      }
      /// A list operand in specialized code over a contiguous tree: no elements, the parent's address.
      #[inline(always)]
      pub fn list_base(n: NodePtr) -> NodeList { unsafe { std::slice::from_raw_parts(n as *const NodePtr, 0) } }

      /// Structural (Merkle) hash, cached in the head.
      pub fn hash_node(n: NodePtr) -> u64 {
          if n.is_null() { return hash_str("null"); }
          if node_flags(n) & NF_HAS_HASH != 0 { return node_hash_get(n); }
          let h = (node_kind(n).hash_func)(n);
          node_hash_set(n, h);
          node_set_flags(n, node_flags(n) | NF_HAS_HASH);
          h
      }
      /// What specialization bakes into the subtree at n (PROF_<name>); each node once per ProfCtx.
      pub fn profile_node(pc: &mut ProfCtx, n: NodePtr) -> u64 {
          if n.is_null() || !pc.seen.insert(n as usize) { return 0; }
          (node_kind(n).profile)(pc, n)
      }
      /// Bound operands (@hole) in the whole subtree at n: what the entry's binding descriptor would list.
      pub fn nholes_node(n: NodePtr) -> usize {
          let mut total = 0usize;
          let mut stack = vec![n];
          while let Some(x) = stack.pop() {
              if x.is_null() { continue; }
              let k = node_kind(x);
              total += k.holes;
              (k.children)(x, false, &mut |c| stack.push(*c));
          }
          total
      }
      pub fn hash_node_list(ns: NodeList) -> u64 {
          let mut h = hash_u64(ns.len() as u64);
          for x in ns.iter() { h = hash_merge(h, hash_node(*x)); }
          h
      }
      pub fn dump_node(out: &mut String, n: NodePtr) {
          if n.is_null() { out.push_str("null"); return; }
          (node_kind(n).dumper)(out, n)
      }
      pub fn node_replace_child(parent: NodePtr, old: NodePtr, new: NodePtr) {
          (node_kind(parent).replacer)(parent, old, new)
      }
      /// SD type name for the subtree rooted at n ("Dyn" when it must stay dynamic).
      pub fn specialize_node(sc: &mut SpecCtx, n: NodePtr) -> String {
          if n.is_null() { return "Dyn".to_string(); }
          let f = node_flags(n);
          if f & NF_NO_INLINE != 0 || (f & NF_SPECIALIZING != 0 && sc.reenter == 0)#{n.contiguous? ? ' || f & NF_LAID == 0' : ''} { return "Dyn".to_string(); }
          // past the entry's node budget a child stays a dispatcher call (as in runtime/astro_code_store.c)
          if sc.budget == 0 { return "Dyn".to_string(); }
          sc.budget -= 1;
          node_set_flags(n, f | NF_SPECIALIZING);
          let t = (node_kind(n).specializer)(sc, n);
          node_set_flags(n, node_flags(n) & !NF_SPECIALIZING);
          t
      }
      /// specialize_node for a node being specialized already (a recursion target compiled into itself):
      /// its subtree again; the copy's recursive sites see the target in sc.unrolled and call it instead.
      /// `open` is by hash: n may be another node of the same shape, whose flag must not stay set (it would be Dyn
      /// as an entry of its own, an SD that dispatches to itself).
      pub fn specialize_open(sc: &mut SpecCtx, n: NodePtr) -> String {
          let was = node_flags(n) & NF_SPECIALIZING;
          sc.reenter += 1;
          let t = specialize_node(sc, n);
          sc.reenter -= 1;
          node_set_flags(n, node_flags(n) & !NF_SPECIALIZING | was);
          t
      }
      /// Specialize n as a public entry: an exported `SD_<hash>` with the dispatcher's signature.
      pub fn specialize_entry(sc: &mut SpecCtx, n: NodePtr) -> String {
          let fname = format!("SD_{:016x}", sc.entry_name(hash_node(n)));
          if sc.emitted.contains(&fname)#{n.contiguous? ? ' || !node_laid(n)' : ''} { return fname; }
          // too many holes: not baked, the entry stays on the interpreter (as in runtime/astro_code_store.c)
          if nholes_node(n) > ASTRO_SD_MAX_HOLES { sc.emitted.insert(fname.clone()); return fname; }
          sc.holes.clear();
          sc.begin_entry(n as usize, hash_node(n));
          sc.tag = rec_tag(sc, n);
          sc.budget = ASTRO_SPEC_NODE_BUDGET + 1;   // the entry itself is not counted
          let t = specialize_node(sc, n);
          let p = sc.rec_suffix(hash_node(n));
          let s = format!("S_{:016x}{}{}", hash_node(n), sc.tag, p);
          if sc.emitted.contains(&format!("R_{:016x}{}{}", hash_node(n), sc.tag, p)) && !sc.emitted.contains(&s) {
              // n calls itself: its one body is S_<hash>::run (R_ calls it directly); SD_ passes the spec-in value on
              specialize_run(sc, &s, &t);
              sc.out.push_str(&format!("#[no_mangle]\npub fn {}(#{params.join(', ')}) -> #{n.result_type} {{ {}::run(#{pnames.join(', ')}#{rec_load}) }}\n", fname, s));
          } else {
              sc.out.push_str(&format!("#[no_mangle]\npub fn {}(#{params.join(', ')}) -> #{n.result_type} {{ <{} as Disp>::call(#{pnames.join(', ')}) }}\n", fname, t));
          }
          // binding descriptor: (offset from n, size) of each bound operand the entry reads
          if !sc.holes.is_empty() {
              let d: Vec<String> = sc.holes.iter().map(|&(p, sz)| format!("{},{}", p - n as usize, sz)).collect();
              sc.out.push_str(&format!("#[no_mangle]\npub static {}_HOLES: [u32; {}] = [{}];\n", fname, 2 * d.len(), d.join(",")));
          }
          sc.begin_entry(0, 0);
          sc.emitted.insert(fname.clone());
          fname
      }
      /// R_ / S_ suffix of q: its own profile (what its body bakes), not the entry's: entries reaching q share them.
      pub fn rec_tag(sc: &mut SpecCtx, q: NodePtr) -> String {
          if !sc.profiled { return String::new(); }
          let h = *sc.own.entry(q as usize).or_insert_with(|| hash_merge(hash_node(q), profile_node(&mut ProfCtx::new(), q)));
          format!("_{:016x}", h)
      }
      /// A call from inside the specialization of q to q (recursion): `R_<hash>`, a direct call of
      /// `S_<hash>::run`, q's entry taking the spec-in value as a parameter (specialize_entry / _finish emit it).
      pub fn specialize_rec(sc: &mut SpecCtx, q: NodePtr) -> String {
          let h = hash_node(q);
          let p = sc.rec_suffix(h);
          // P calls the bound entry's own body (S_<hash>P): the entry's suffix
          let tag = if p.is_empty() { rec_tag(sc, q) } else { sc.tag.clone() };
          let name = format!("R_{:016x}{}{}", h, tag, p);
          if !p.is_empty() {
              // the entry's patched body (S_<hash>P::run) holds the values of the one node it was bound to
              if sc.emitted.insert(name.clone()) {
                  sc.out.push_str(&format!("pub struct {0};\\nimpl Disp for {0} {{\\n    #[inline(always)]\\n    fn call(#{params.join(', ')}) -> #{n.result_type} {{ #{rec_stmt}if #{pnames[1]} as usize == &raw const ASTRUST_ROOT as usize {{ S_{1:016x}{2}P::run(#{pnames.join(', ')}#{rec_load}) }} else {{ std::hint::cold_path(); <Dyn as Disp>::call(#{pnames.join(', ')}) }} }}\\n    #[inline(always)]\\n    fn spec(#{params.join(', ')}#{spec_in ? ", a: #{spec_in}" : ''}) -> #{n.result_type} {{ #{rec_stmt}if #{pnames[1]} as usize == &raw const ASTRUST_ROOT as usize {{ S_{1:016x}{2}P::run(#{pnames.join(', ')}#{rec_pass}) }} else {{ std::hint::cold_path(); <Dyn as Disp>::spec(#{pnames.join(', ')}#{spec_in ? ', a' : ''}) }} }}\\n}}\\n", name, h, tag));
              }
              return name;
          }
          if sc.emitted.insert(name.clone()) {
              sc.rec.push((q as usize, tag.clone()));
              sc.out.push_str(&format!("pub struct {0};\\nimpl Disp for {0} {{\\n    #[inline(always)]\\n    fn call(#{params.join(', ')}) -> #{n.result_type} {{ #{rec_stmt}S_{1:016x}{2}::run(#{pnames.join(', ')}#{rec_load}) }}\\n    #[inline(always)]\\n    fn spec(#{params.join(', ')}#{spec_in ? ", a: #{spec_in}" : ''}) -> #{n.result_type} {{ #{rec_stmt}S_{1:016x}{2}::run(#{pnames.join(', ')}#{rec_pass}) }}\\n}}\\n", name, h, tag));
          }
          name
      }
      fn specialize_run(sc: &mut SpecCtx, s: &str, t: &str) {
          sc.out.push_str(&format!("pub struct {0};\\nimpl {0} {{\\n    #[inline(never)]\\n    pub fn run(#{params.join(', ')}#{rec_in}) -> #{n.result_type} {{ <{1} as Disp>::spec(#{pnames.join(', ')}#{rec_unpass}) }}\\n}}\\n", s, t));
          sc.emitted.insert(s.to_string());
      }
      /// After the entries: S_<hash>::run of the recursion targets whose SD_ was not the one to provide it.
      pub fn specialize_finish(sc: &mut SpecCtx) {
          while let Some((q, tag)) = sc.rec.pop() {
              let q = q as NodePtr;
              let s = format!("S_{:016x}{}", hash_node(q), tag);
              if sc.emitted.contains(&s) { continue; }
              sc.budget = ASTRO_SPEC_NODE_BUDGET + 1;
              let t = specialize_node(sc, q);
              specialize_run(sc, &s, &t);
          }
      }

      /// A dispatcher as a type: `Dyn` calls through the node head, an SD type statically.
      pub trait Disp {
          fn call(#{params.join(', ')}) -> #{n.result_type};
          /// call() across a speculation boundary (the embedder only speculates small callees, to a bounded depth).
          #[inline(always)]
          fn spec(#{params.join(', ')}#{spec_in ? ", a: #{spec_in}" : ''}) -> #{n.result_type} { #{spec_in ? n.spec_in_store_stmt('a') + ' ' : ''}Self::call(#{pnames.join(', ')}) }
      #{n.test_type ? "    #[inline(always)]\n    fn test(#{params.join(', ')}) -> #{n.test_type} { #{n.test_default("Self::call(#{pnames.join(', ')})")} }" : ""}
      }
      /// A list of children: `DynList` loops over the heads, an SD list type is unrolled.
      pub trait DispList {
          fn len(ns: NodeList) -> usize;
          fn nth(#{params[0]}, ns: NodeList, i: usize#{params.drop(2).map { ", #{it}" }.join}) -> #{n.result_type};
          /// Every child in order, its result to f (EVAL_EACH!).
          fn each<F: FnMut(#{ptypes[0]}, usize, #{n.each_arg_type}) -> #{n.each_type}>(#{params[0]}, ns: NodeList#{params.drop(2).map { ", #{it}" }.join}, f: F) -> #{n.each_type};
      }
      pub struct Dyn;
      impl Disp for Dyn {
          #[inline(always)]
          fn call(#{params.join(', ')}) -> #{n.result_type} { node_dispatcher(#{pnames[1]})(#{pnames.join(', ')}) }
      }
      pub struct DynList;
      impl DispList for DynList {
          #[inline(always)] fn len(ns: NodeList) -> usize { ns.len() }
          #[inline(always)]
          fn nth(#{params[0]}, ns: NodeList, i: usize#{params.drop(2).map { ", #{it}" }.join}) -> #{n.result_type} {
              let x = ns[i];
              node_dispatcher(x)(#{([pnames[0], 'x'] + pnames.drop(2)).join(', ')})
          }
          #[inline(always)]
          fn each<F: FnMut(#{ptypes[0]}, usize, #{n.each_arg_type}) -> #{n.each_type}>(#{params[0]}, ns: NodeList#{params.drop(2).map { ", #{it}" }.join}, mut f: F) -> #{n.each_type} {
              // the first ones in a row, as ASTroGen's per-arity dispatchers (short lists are the common case)
              #{(0...DYN_EACH_UNROLL).map { |k| "if ns.len() > #{k} { let x = ns[#{k}]; let r = #{n.each_arg("node_dispatcher(x)(#{([pnames[0], 'x'] + pnames.drop(2)).join(', ')})")}; #{n.each_stmt("f(#{pnames[0]}, #{k}, r)")} }" }.join("\n        ")}
              for i in #{DYN_EACH_UNROLL}..ns.len() {
                  let x = ns[i];
                  let r = #{n.each_arg("node_dispatcher(x)(#{([pnames[0], 'x'] + pnames.drop(2)).join(', ')})")};
                  #{n.each_stmt("f(#{pnames[0]}, i, r)")}
              }
              #{n.each_ok}
          }
      }

      // ---- what a body gets for a lazy child ----------------------------------------------------------------------
      // The body is copied from node.def as written; a lazy child reaches it as a handle (the node, or the list, and the
      // glue's common args) over the dispatcher type, and EVAL_ARG! etc. are plain macros calling the handle's methods.
      /// A lazy child (x: NODE).
      pub struct Lazy<D: Disp> { pub n: NodePtr#{params.drop(2).map { |p| ", pub #{p}" }.join}, _d: std::marker::PhantomData<D> }
      impl<D: Disp> Clone for Lazy<D> { #[inline(always)] fn clone(&self) -> Self { *self } }
      impl<D: Disp> Copy for Lazy<D> {}
      impl<D: Disp> Lazy<D> {
          #[inline(always)]
          pub fn new(n: NodePtr#{params.drop(2).map { |p| ", #{p}" }.join}) -> Self { Lazy { n#{pnames.drop(2).map { |x| ", #{x}" }.join}, _d: std::marker::PhantomData } }
          /// The node itself, for an out-of-line helper that dispatches it its own way.
          #[inline(always)]
          pub fn node(&self) -> NodePtr { self.n }
          /// With the common args of the glue.
          #[inline(always)]
          pub fn call(&self, #{params[0]}) -> #{n.result_type} { D::call(#{pnames[0]}, self.n#{pnames.drop(2).map { |x| ", self.#{x}" }.join}) }
          /// With common args of the body's own.
          #[inline(always)]
          pub fn call_with(&self, #{[params[0]].concat(params.drop(2)).join(', ')}) -> #{n.result_type} { D::call(#{pnames[0]}, self.n#{pnames.drop(2).map { |x| ", #{x}" }.join}) }
          #[inline(always)]
          pub fn spec(&self, #{params.join(', ')}#{spec_in ? ", a: #{spec_in}" : ''}) -> #{n.result_type} { D::spec(#{pnames.join(', ')}#{spec_in ? ', a' : ''}) }
      #{n.test_type ? "    #[inline(always)]\n    pub fn test(&self, #{params[0]}) -> #{n.test_type} { D::test(#{pnames[0]}, self.n#{pnames.drop(2).map { |x| ", self.#{x}" }.join}) }" : ""}
      }
      /// A speculated callee (x@spec: NODE): its hash, 0 in the interpreter; the node is given to spec().
      pub struct LazySpec<D: Disp> { pub hash: u64, _d: std::marker::PhantomData<D> }
      impl<D: Disp> Clone for LazySpec<D> { #[inline(always)] fn clone(&self) -> Self { *self } }
      impl<D: Disp> Copy for LazySpec<D> {}
      impl<D: Disp> LazySpec<D> {
          #[inline(always)]
          pub fn new(hash: u64) -> Self { LazySpec { hash, _d: std::marker::PhantomData } }
          #[inline(always)]
          pub fn spec_hash(&self) -> u64 { self.hash }
          #[inline(always)]
          pub fn spec(&self, #{params.join(', ')}#{spec_in ? ", a: #{spec_in}" : ''}) -> #{n.result_type} { D::spec(#{pnames.join(', ')}#{spec_in ? ', a' : ''}) }
      }
      /// A list of lazy children (xs: NODES).
      pub struct LazyList<L: DispList> { pub ns: NodeList#{params.drop(2).map { |p| ", pub #{p}" }.join}, _l: std::marker::PhantomData<L> }
      impl<L: DispList> Clone for LazyList<L> { #[inline(always)] fn clone(&self) -> Self { *self } }
      impl<L: DispList> Copy for LazyList<L> {}
      impl<L: DispList> LazyList<L> {
          #[inline(always)]
          pub fn new(ns: NodeList#{params.drop(2).map { |p| ", #{p}" }.join}) -> Self { LazyList { ns#{pnames.drop(2).map { |x| ", #{x}" }.join}, _l: std::marker::PhantomData } }
          #[inline(always)]
          pub fn len(&self) -> usize { L::len(self.ns) }
          #[inline(always)]
          pub fn nth(&self, #{params[0]}, i: usize) -> #{n.result_type} { L::nth(#{pnames[0]}, self.ns, i#{pnames.drop(2).map { |x| ", self.#{x}" }.join}) }
          #[inline(always)]
          pub fn nth_with(&self, #{params[0]}, i: usize#{params.drop(2).map { |p| ", #{p}" }.join}) -> #{n.result_type} { L::nth(#{pnames[0]}, self.ns, i#{pnames.drop(2).map { |x| ", #{x}" }.join}) }
          /// Every child in order, its result to f.
          #[inline(always)]
          pub fn each<F: FnMut(#{ptypes[0]}, usize, #{n.each_arg_type}) -> #{n.each_type}>(&self, #{params[0]}, f: F) -> #{n.each_type} { L::each(#{pnames[0]}, self.ns#{pnames.drop(2).map { |x| ", self.#{x}" }.join}, f) }
      }
      #[allow(unused_macros)] macro_rules! EVAL_ARG { ($c:expr, $x:expr) => { $x.call($c) }; ($c:expr, $x:expr, $($e:expr),+) => { $x.call_with($c, $($e),+) }; }
      #[allow(unused_macros)] macro_rules! EVAL_NTH { ($c:expr, $xs:expr, $i:expr) => { $xs.nth($c, $i) }; ($c:expr, $xs:expr, $i:expr, $($e:expr),+) => { $xs.nth_with($c, $i, $($e),+) }; }
      #[allow(unused_macros)] macro_rules! EVAL_LEN { ($xs:expr) => { $xs.len() }; }
      #[allow(unused_macros)] macro_rules! EVAL_EACH { ($c:expr, $xs:expr, $f:expr) => { $xs.each($c, $f) }; }
      #[allow(unused_macros)] macro_rules! EVAL_TEST { ($c:expr, $x:expr) => { $x.test($c) }; }
      #[allow(unused_macros)] macro_rules! EVAL_SPEC { ($c:expr, $x:expr, $($e:expr),+) => { $x.spec($c, $($e),+) }; }
      #[allow(unused_macros)] macro_rules! SPEC_HASH { ($x:expr) => { $x.spec_hash() }; }
      #[allow(unused_imports)] pub(crate) use {EVAL_ARG, EVAL_NTH, EVAL_LEN, EVAL_EACH, EVAL_TEST, EVAL_SPEC, SPEC_HASH};

      #{@nodes.values.map(&:build_struct).join("\n")}
      #{@nodes.values.map(&:build_alloc).join("\n")}
      #{@nodes.values.map(&:build_children).join("\n")}
      #{@nodes.values.map(&:build_kslots).join("\n")}
      #{@nodes.values.map(&:build_kind).join("\n")}
      RS
    end

    def build_eval = banner + @header.join("\n") + "\n\n" + @nodes.values.map(&:build_eval).join("\n")
    def build_dispatch = banner + @nodes.values.map(&:build_dispatch).join("\n")
    def build_hash = banner + @nodes.values.map(&:build_hash).join("\n")
    def build_dump = banner + @nodes.values.map(&:build_dump).join("\n")
    def build_replace = banner + @nodes.values.map(&:build_replace).join("\n")

    # The specializer also emits, for an SD list type, an unrolled `nth`.
    def build_specialize
      banner + @nodes.values.map(&:build_specialize).join("\n") + <<~RS

      /// SD type for a NODES operand: a `DispList` whose nth() dispatches statically.
      pub fn specialize_list(sc: &mut SpecCtx, ns: &NodeList#{first.contiguous? ? ', parent: NodePtr' : ''}) -> String {
          let ts: Vec<String> = ns.iter().map(|x| specialize_node(sc, *x)).collect();
          // named by its code, as a T_
          let mut s = format!("impl DispList for @SELF@ {{\\n    #[inline(always)] fn len(_ns: NodeList) -> usize {{ {} }}\\n", ts.len());
          s.push_str(&format!("    #[inline(always)]\\n    fn nth(#{first.prefix_params[0]}, ns: NodeList, i: usize#{first.prefix_params.drop(2).map { ", #{it}" }.join}) -> #{first.result_type} {{\\n        match i {{\\n"));
          for (i, t) in ts.iter().enumerate() {
              #{first.contiguous? ? 'let x = child_ptr_expr(parent, ns[i]).replacen("' + first.prefix_names[1] + '.", "(ns.as_ptr() as NodePtr).", 1);' : 'let x = format!("unsafe {{ *ns.get_unchecked({}) }}", i);'}
              s.push_str(&format!("            {} => <{} as Disp>::call(#{([first.prefix_names[0], '{}'] + first.prefix_names.drop(2)).join(', ')}),\\n", i, t, x));
          }
          // i < len (EVAL_NTH!): a safe default arm adds a range check where i is not a constant (unsafe_catalog.md)
          s.push_str("            _ => unsafe { std::hint::unreachable_unchecked() },\\n        }\\n    }\\n");
          // EVAL_EACH!: the calls in a row
          s.push_str("    #[inline(always)]\\n    fn each<F: FnMut(#{first.prefix_params[0].split(':', 2).last.strip}, usize, #{first.each_arg_type}) -> #{first.each_type}>(#{first.prefix_params[0]}, ns: NodeList#{first.prefix_params.drop(2).map { ", #{it}" }.join}, mut f: F) -> #{first.each_type} {\\n");
          for (i, t) in ts.iter().enumerate() {
              #{first.contiguous? ? 'let x = child_ptr_expr(parent, ns[i]).replacen("' + first.prefix_names[1] + '.", "(ns.as_ptr() as NodePtr).", 1);' : 'let x = format!("unsafe {{ *ns.get_unchecked({}) }}", i);'}
              let call = format!("<{} as Disp>::call(#{([first.prefix_names[0], '{}'] + first.prefix_names.drop(2)).join(', ')})", t, x);
              let step = format!("{{ let r = {}; f(#{first.prefix_names[0]}, {}, r) }}", "#{ASTrustGen.rust_str(first.each_arg('@CALL@'))}".replace("@CALL@", &call), i);
              s.push_str(&format!("        {}\\n", "#{ASTrustGen.rust_str(first.each_stmt('@STEP@'))}".replace("@STEP@", &step)));
          }
          s.push_str("        #{ASTrustGen.rust_str(first.each_ok)}\\n    }\\n}\\n");
          let name = format!("L_{:016x}", hash_str(&s));
          if sc.emitted.insert(name.clone()) { sc.out.push_str(&format!("pub struct {};\\n{}", name, s.replace("@SELF@", &name))); }
          name
      }
      RS
    end

    def gen
      dir = @opt[:output_dir]
      self.class.gen_tasks.each do |task|
        File.write(File.join(dir, "#{@opt[:output_prefix]}_#{task.name}.rs"), send("build_#{task.name}"))
      end
      File.write(File.join(dir, "#{@opt[:output_prefix]}_head.rs"), build_head)
    end
  end

  # `s` as the inside of a Rust string literal.
  def self.rust_str(s) = s.gsub('\\') { '\\\\' }.gsub('"') { '\\"' }

  def self.parse_opt argv
    opt = { input: 'node.def', output_prefix: 'node', output_dir: Dir.pwd }
    op = OptionParser.new
    op.on('--input=FILE') { opt[:input] = it }
    op.on('--output-dir=DIR') { opt[:output_dir] = it }
    op.on('--output-prefix=NAME') { opt[:output_prefix] = it }
    op.parse!(argv)
    opt
  end

  def self.start argv, node_def_class: NodeDef
    opt = parse_opt(argv)
    nd = node_def_class.new(opt[:input], opt)
    nd.parse
    nd.gen
  end
end
