# saruby — ASTrustGen extension.
#
# Dispatcher signature: (c: &mut Ctx, n: NodePtr, fp: Fp) -> RV
#   fp: the current frame on the VM value stack, a window of Cell slots (fp[0] = self, fp[1] = env).
#   RV = Result<Value, Esc>; an eager (@eval) operand propagates Err with `?`.
#
# Operand types beyond astrustgen's built-ins:
#   Sym       symbol id: per-process, so read from the node at run time; not hashed (kind only)
#   Value     immediate literal: fixnum/flonum/nil/true/false baked, symbols read at run time (hashed by kind only)
#   LitObj    a literal object made at load time (Bignum, boxed Float, Rational, Complex): the node holds the Value (a
#             pinned, rooted object, filled right after the parse: compile.rs lit_fill), read at run time, never baked;
#             not hashed (kind only), so `3r` and `4r` share code (the type decides: koruby's `korb_lit`)
#   Str       &'static [u8] literal bytes: read from the node; hashed by content
#   IseqRef   &'static Iseq (method/block/class body): read from the node; hashed by its body and parameters
#   CiRef     &'static CallInfo: read from the node; hashed by content
require_relative '../../lib/astrustgen'
ASTrustGen.value_type = 'Value'

class SarubyNodeDef < ASTrustGen::NodeDef
  class Node < ASTrustGen::NodeDef::Node
    def common_param_count = 3
    def result_type = @ret || 'RV'
    def unwrap_expr(e) = "#{e}?"
    def each_arg_type = "Value"
    def each_arg(e) = "#{e}?"
    def each_type = "Result<(), Esc>"
    def each_stmt(e) = "#{e}?;"
    def each_ok = "Ok(())"
    # cargo feature `nodeprof`: count executions per node kind (interpreter only; SARUBY_NODEPROF=1 prints them)
    def dispatch_prologue = "    #[cfg(feature = \"nodeprof\")] crate::nodeprof::hit(\"#{@name}\");\n"
    # each @eval is kept (child_keep!: a value-stack slot under feature `precise`, the plain value otherwise);
    # after the last one child_reread! reads them back, and child_done! releases the slots when the body returns
    # (later children and the body may allocate: docs/gc_moving.md 12.7)
    def kept_slot? = true
    # Bodies that root their operands themselves before any GC point (operators: the inline fast path reads them,
    # every out-of-line path is srb_binop / srb_arith_out, which stage a and b into the value stack first or read them
    # as flonum / fixnum only).  Their last @eval needs no keep, and an earlier one none when every later @eval is a
    # node that cannot reach a GC point (compile.rs kept_nogc).  aref / aset / ltlt / eq: the inline paths and Array / Hash
    # / String / Float cases read them with no GC point, and each out-of-line path hands them to a callee that stages them
    # before its first GC point (call_cfunc / enter_v park, srb_binop / srb_aset stage, hash_* root2 / root3; str_eq,
    # str_append_same_enc and ary_store have none; the results are re-read from roots).
    SELF_ROOTING = %w[node_opt_plus node_opt_minus node_opt_mul node_opt_div node_opt_pow node_opt_mod node_opt_lt
                      node_opt_le node_opt_gt node_opt_ge node_opt_neq node_opt_xor node_opt_and node_opt_or node_opt_gtgt
                      node_opt_eq node_opt_ltlt node_opt_aref node_opt_aset].freeze
    def self_rooting? = SELF_ROOTING.include?(@name)
    # a body with no GC point at all (it stores and returns the value)
    def no_gc_body? = %w[node_lvar_set node_dvar_set node_loop_break node_loop_next node_next].include?(@name)
    # baked code: a child that is an immediate literal is never a heap reference, so it is not kept (compile.rs kept_imm)
    def child_skip_expr(op)
      kids = @operands.select(&:child?)
      return "true" if no_gc_body?
      imm = "crate::compile::kept_imm(u.#{op.name})"
      return imm unless self_rooting?
      later = kids[(kids.index(op) + 1)..].map { "crate::compile::kept_nogc(u.#{it.name})" }
      later.empty? ? "true" : "#{imm} || (#{later.join(' && ')})"
    end
    # true when the child cannot move anything (no GC point while it runs): an earlier kept child need not be read back
    def child_nomove_expr(op) = "crate::compile::kept_imm(u.#{op.name}) || crate::compile::kept_nogc(u.#{op.name})"
    def child_plain_stmt(op, value) = "let v_#{op.name} = #{value};"
    def child_keep_stmt(op, i, value, ks) = "let v_#{op.name} = crate::child_keep!(c, fp, #{ks}, #{i}, #{value});"
    def child_reread_stmt(op, i, ks) = "crate::child_reread!(fp, #{ks}, #{i} => v_#{op.name});"
    def child_storage_stmt(op, value, ks: "u.kslot as u32")
      kids = @operands.select(&:child?)
      i = kids.index(op)
      st = (no_gc_body? || (self_rooting? && op == kids.last)) ? child_plain_stmt(op, value) : child_keep_stmt(op, i, value, ks)
      return st if op != kids.last
      # the earlier ones are read back from their slots (a later child may have moved them); the last is still current
      rr = kids[0...-1].each_with_index.map { |k, j| "#{j} => v_#{k.name}" }.join(', ')
      rr.empty? ? st : "#{st} crate::child_reread!(fp, #{ks}, #{rr});"
    end
    def test_type = "Result<bool, Esc>"
    def test_default(e) = "Ok(#{e}?.truthy())"
    # bodies are laid out in one block each (compile.rs finish_iseq)
    def contiguous? = true
    def head_hole?(op) = op.name == 'line'
    # a line reaches the body as a LineHole (vm.rs): the node's line field (LineAt), or in a patch-bound
    # copy a unit struct whose number is a symbol the loader resolves; its store is one `mov $imm32`
    def hole_trait(op) = op.name == 'line' ? 'crate::vm::LineHole' : nil
    def hole_dyn_type(op) = 'crate::vm::LineAt'
    def hole_arg_expr(op, place) = op.name == 'line' ? "crate::vm::LineAt(&#{place})" : super
    def hole_patch_expr(op) = op.name == 'line' ? 'H_%SYM%' : nil
    def hole_patch_item(op) = <<~RS.gsub("\n", ' ')
      impl Clone for H_%SYM% { #[inline(always)] fn clone(&self) -> Self { *self } }
      impl Copy for H_%SYM% {}
      impl crate::vm::LineHole for H_%SYM% {
        #[inline(always)] fn pos(self) -> crate::vm::Pos { unsafe { crate::vm::Pos::bound(&raw const %SYM%) } }
        #[inline(always)] fn store(self, f: &mut crate::vm::Frame) { unsafe {
          std::arch::asm!("mov qword ptr [{0} + {1}], offset {2}", in(reg) f, const std::mem::offset_of!(crate::vm::Frame, pos), sym %SYM%, options(nostack, preserves_flags)) } }
      }
    RS
    # the method entry cached at this call site when the code is baked
    # what the call site's cache holds when the code is baked (vm.rs SITE_*)
    def bake_value_expr(op)
      case @name
      # 1 + the slot index in the site's cache (0: the site never ran); in the SD's name (profile_node)
      when 'node_ivar_get', 'node_ivar_set', 'node_ivar_arith' then "{ if u.ic.klass.get() != 0 { u.ic.idx.get() + 1 } else { 0 } }"
      # 1 + the operand kinds the interpreter recorded at an operator site (opt.rs TyFb)
      when /\Anode_opt_/ then "{ 1 + u.tf.0.get() }"
      # 1 + the lead parameter count of the block compiled into a yield site
      when 'node_call'
        case op.name
        when 'shared' then "{ crate::vm::spec_shared(u.recv, u.args.len(), crate::vm::spec_callee(&u.cc, u.args.len(), u.flags)) }"
        # 1 + the inline_builtin.rs table index of the builtin the site's cache holds (0: none)
        when 'bi' then "{ crate::inline_builtin::site_builtin(u.args.len(), crate::vm::site_kind(&u.cc, u.args.len(), u.flags), u.mid) }"
        else "{ crate::vm::site_kind(&u.cc, u.args.len(), u.flags) }"
        end
      when 'node_yield' then "{ crate::vm::spec_block_np(&u.yc, u.args.len()) }"
      # the builtin iterator the site's cache holds, with the block's parameter count (inline_iter.rs; 0: none)
      when 'node_call_blk'
        if op.name == 'it' then "{ crate::inline_iter::site_iter(&u.cc, u.args.len(), crate::vm::site_kind(&u.cc, u.args.len(), u.flags), u.blk) }"
        else "{ crate::vm::site_kind(&u.cc, u.args.len(), u.flags) }"
        end
      when 'node_call_kw' then "{ crate::vm::site_kind_kw(&u.cc, u.args.len(), u.ci) }"
      else "{ crate::vm::site_kind(&u.cc, u.args.len(), u.flags) }"
      end
    end
    # an entry's (me, blk): passed by a call that compiled the entry in, else in c.call_me / c.call_blk
    def spec_in_load_expr(op) = "crate::vm::CallArgs::load(c)"
    def spec_in_store_stmt(var) = "#{var}.store(c);"
    def spec_target_expr(op)
      if @name == %q(node_yield) then "{ crate::vm::spec_block(&u.yc, u.args.len()) }"
      elsif @name == %q(node_call_blk) && op.name == 'body' then "{ crate::inline_iter::spec_iter_block(&u.cc, u.args.len(), crate::vm::site_kind(&u.cc, u.args.len(), u.flags), u.blk) }"
      elsif @name == %q(node_call_kw) then "{ crate::vm::spec_callee_kw(&u.cc, u.args.len(), u.ci) }"
      else "{ crate::vm::spec_callee(&u.cc, u.args.len(), u.flags) }"
      end
    end

    # a call site inside its own callee (recursion): a direct call, whatever the callee's size
    def spec_rec_target_expr(op)
      case @name
      when 'node_call' then "{ crate::vm::spec_callee_rec(&u.cc, u.args.len(), u.flags) }"
      when 'node_call_blk' then op.name == 'callee' ? "{ crate::vm::spec_callee_rec(&u.cc, u.args.len(), u.flags) }" : nil
      when 'node_call_kw' then "{ crate::vm::spec_callee_kw_rec(&u.cc, u.args.len(), u.ci) }"
      end
    end
    # that call adds a native frame (a compiled-in callee does not)
    def rec_call_stmt = "crate::vm::native_check(c)?;"
    # CallArgs as two words: three would go through memory
    def rec_spec_in_type(t) = "crate::vm::CallPass"
    def rec_pass_expr(v) = "#{v}.pass()"
    def rec_unpass_expr(v) = "#{v}.unpass()"

    def opaque_hash_expr(op, f)
      case op.type
      when 'Sym' then "hash_str(\"sym\")"  # the id is read from the node at run time, never baked; the name stays out (as koruby)
      when 'Value' then "crate::compile::value_hash(#{f})"
      when 'LitObj' then "hash_str(\"lit_obj\")"
      when 'Str' then "hash_bytes(#{f})"
      when 'IseqRef' then "crate::compile::iseq_hash(#{f})"
      when 'CiRef' then "crate::compile::ci_hash(#{f})"
      else "0u64"
      end
    end

    def opaque_specialize_arg(op, f)
      case op.type
      when 'Value'
        "a.push(crate::compile::value_bake(#{f}).unwrap_or_else(|| \"u.#{op.name}\".to_string()));"
      else
        "a.push(\"u.#{op.name}\".to_string());"
      end
    end

    def opaque_dump_stmt(op, f)
      case op.type
      when 'Sym' then "out.push(':'); out.push_str(&crate::symbol::sym_str(#{f}));"
      when 'Value' then "out.push_str(&format!(\"{:?}\", #{f}));"
      when 'LitObj' then "out.push_str(\"<lit_obj>\");"
      when 'Str' then "out.push_str(&format!(\"{:?}\", String::from_utf8_lossy(#{f})));"
      else "out.push_str(\"<#{op.name}>\");"
      end
    end
  end

  # a node's line (@hole `line`), at offset 0: a frame's Pos to a node is the node's address
  def head_lead_fields = "    pub line: u32,"
  # each laid lit_obj node is registered to be filled after the parse (compile.rs lit_laid);
  # a copied node_const drops its filled cache: the copy is not in vm.const_caches (vm.rs visit_roots)
  def laid_stmt = "if std::ptr::eq(k, &KIND_node_lit_obj) { crate::compile::lit_laid(d); } if std::ptr::eq(k, &KIND_node_const) { node_u::<node_const_struct>(d).cc.reset(); }"
  def head_extra_inits = "line: 0,"
end

ASTrustGen.start(ARGV, node_def_class: SarubyNodeDef)
