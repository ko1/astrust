#!/usr/bin/env python3
"""cfa_convert.py FILE [--only=NAME,...] [--plain-fn] [--dry]: the mechanical first pass of docs/gc_moving_1c_recipe.md step 2.

--plain-fn: also entries written as `fn name(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk) -> RV { .. }` (any
parameter names; `pub` / `pub(crate)` or private).  They become `cfa!(name, |c, a, blk| { .. });`, which is `pub`.
Only functions with exactly that signature are touched, so check that each one really is a method entry (a helper
with the same signature is converted too: harmless, it keeps its by-value entry).

Rewrites the `cfn!(name, |c, slf, a, blk| body)` entries of a builtin file to `cfa!(name, |c, a, blk| body)`:
every use of the receiver becomes a read of its slot (`a.recv().v(c)`), every `a[i]` a read of the argument's slot,
`let x = a[i];` an `Arg` handle whose uses read it, the whole argument list passed on becomes `&a.vals(c)`,
`check_argc(c, a, ..)` becomes `a.check_argc(c, ..)`, and the names are added to the file's `cfa_pairs!`.

It converts only what it can do without understanding the body.  An entry is left as `cfn!` and listed as MANUAL when
its body binds the argument name again (a closure parameter other than the two yield forms), uses `a.first()` /
`a.get(..)` / `a.iter()` / a slice form it does not know, or rebinds a name it turned into a handle.
What it does NOT do (the compiler does not either): values produced inside the body and kept across a GC point,
`Vec<Value>`s, roots read once (recipe step 5).  Run the gate afterwards.

The file must have `use crate::{cfa, cfa_pairs};` and a `cfa_pairs!(...)` in its init (it adds them to an existing
`cfa_pairs!`; if there is none it prints the list to add).
"""
import re, sys

def find_close(s, i):
    """index of the ')' matching the '(' at s[i], skipping strings, chars and comments"""
    depth = 0; n = len(s)
    while i < n:
        ch = s[i]
        if ch == '/' and s.startswith('//', i):
            i = s.index('\n', i); continue
        if ch == '"':
            i += 1
            while s[i] != '"':
                i += 2 if s[i] == '\\' else 1
        elif ch == 'b' and s.startswith("b'", i) or ch == "'":
            j = i + (2 if ch == 'b' else 1)
            # a char / byte literal ('x', '\n', b'\\') or a lifetime ('a)
            m = re.match(r"(\\.[^']*|[^\\'])'", s[j:j + 12])
            if m: i = j + m.end() - 1
        elif ch in '([{': depth += 1
        elif ch in ')]}':
            depth -= 1
            if depth == 0: return i
        i += 1
    raise ValueError('unbalanced')

def convert_body(body, c, slf, a, blk):
    """the converted body, or (None, reason).  String literals are masked first: nothing inside one is rewritten."""
    lits = []
    def mask(m): lits.append(m.group(0)); return "\x00%d\x00" % (len(lits) - 1)
    masked = re.sub(r'"(?:\\.|[^"\\])*"', mask, body)
    b, why = convert_code(masked, c, slf, a, blk)
    if b is None: return None, why
    return re.sub(r"\x00(\d+)\x00", lambda m: lits[int(m.group(1))], b), None

def convert_code(body, c, slf, a, blk):
    b = body
    # the two yield closures that rebind the argument name
    b = re.sub(r"\|%s, %s\| yield1\(%s, %s, %s\[0\]\)" % (c, a, c, blk, a), "|%s, yv| yield1(%s, %s, yv[0])" % (c, c, blk), b)
    b = re.sub(r"\|%s, %s\| yield_block\(%s, %s, %s\)" % (c, a, c, blk, a), "|%s, yv| yield_block(%s, %s, yv)" % (c, c, blk), b)
    if re.search(r"\|[^|\n]*\b%s\b[^|\n]*\|" % a, b): return None, 'a closure binds `%s`' % a
    if re.search(r"\|[^|\n]*\b%s\b[^|\n]*\|" % slf, b): return None, 'a closure binds `%s`' % slf
    for bad in [r"\b%s\.first\(\)" % a, r"\b%s\.get\(" % a, r"\b%s\.iter\(\)" % a, r"\b%s\.last\(\)" % a, r"\b%s\.to_vec\(\)" % a, r"(?<!&)\b%s\[[^\]]*\.\.[^\]]*\]" % a,
                r"\blet (mut )?%s\b" % a, r"\blet (mut )?%s\b" % slf, r"\b%s = " % slf, r"for &?\w+ in %s\b" % a, r"\b%s\.contains\(" % a]:
        m = re.search(bad, b)
        if m: return None, 'uses `%s`' % m.group(0)
    # let x = a[i];  ->  an Arg handle
    handles = []
    def let_arg(m):
        handles.append(m.group(1)); return "let %s = %s.arg(%s);" % (m.group(1), a, m.group(2))
    b = re.sub(r"\blet (\w+) = %s\[(\d+)\];" % a, let_arg, b)
    for h in handles:
        if len(re.findall(r"\blet (?:mut )?%s\b" % h, b)) != 1 or re.search(r"\b%s = [^=]" % h, b.replace("let %s = " % h, "")): return None, 'rebinds `%s`' % h
        if re.search(r"\|[^|\n]*\b%s\b[^|\n]*\|" % h, b): return None, 'a closure binds `%s`' % h
        head, tail = b.split("let %s = %s.arg(" % (h, a), 1)
        tail = re.sub(r"(?<![\w.])%s\b(?!\.v\(|\w)" % h, "%s.v(%s)" % (h, c), tail)
        b = head + "let %s = %s.arg(" % (h, a) + tail
    b = re.sub(r"\bcheck_argc\(%s, %s, " % (c, a), "%s.check_argc(%s, " % (a, c), b)
    b = re.sub(r"&%s\[(\w+)\.\.\]" % a, r"&%s.from(\1).vals(%s)" % (a, c), b)
    b = re.sub(r"&%s\[\.\.(\w+)\]" % a, r"&%s.first_n(\1).vals(%s)" % (a, c), b)
    if re.search(r"&%s\[" % a, b): return None, 'a slice form of `%s`' % a
    b = re.sub(r"(?<![\w.])%s\[([^\[\]]+)\]" % a, r"%s.arg(\1).v(%s)" % (a, c), b)
    if re.search(r"(?<![\w.])%s\[" % a, b): return None, 'an index form of `%s`' % a
    # the whole list passed on
    b = re.sub(r"(?<=[(,] )%s(?=[,)])" % a, "&%s.vals(%s)" % (a, c), b)
    b = re.sub(r"(?<=\()%s(?=[,)])" % a, "&%s.vals(%s)" % (a, c), b)
    b = re.sub(r"(?<![\w.])%s\b(?!\w)" % slf, "%s.recv().v(%s)" % (a, c), b)
    left = re.search(r"(?<![\w.&])%s\b(?!\.(recv|arg|get|len|is_empty|vals|check_argc|from|first_n|slots)\b)(?!\w)" % a, re.sub(r"//[^\n]*", "", b))
    if left: return None, "an unhandled use of `%s` (outside comments)" % a
    return b, None

def main():
    args = [x for x in sys.argv[1:] if not x.startswith('--')]
    only = next((x.split('=', 1)[1].split(',') for x in sys.argv[1:] if x.startswith('--only=')), None)
    dry = '--dry' in sys.argv
    path = args[0]; s = open(path).read()
    out = []; pos = 0; done = []; manual = []
    for m in re.finditer(r"^cfn!\(((?:#\[[^\]]*\]\s*)*)(\w+), \|(\w+), (\w+), (\w+), (\w+)\| ", s, re.M):
        if m.start() < pos: continue
        attrs, name, c, slf, a, blk = m.groups()
        end = find_close(s, m.start() + len('cfn!'))
        if only and name not in only: continue
        body, why = convert_body(s[m.end():end], c, slf, a, blk)
        if body is None: manual.append((name, why)); continue
        out.append(s[pos:m.start()]); out.append("cfa!(%s%s, |%s, %s, %s| %s" % (attrs, name, c, a, blk, body)); pos = end; done.append(name)
    out.append(s[pos:]); s2 = ''.join(out)
    if '--plain-fn' in sys.argv:
        s, out, pos = s2, [], 0
        for m in re.finditer(r"^(?:pub(?:\(crate\))? )?fn (\w+)\((\w+): &mut Ctx, (\w+): Value, (\w+): &\[Value\], (\w+): Blk(?:<'_>)?\) -> RV \{", s, re.M):
            if m.start() < pos: continue
            name, c, slf, a, blk = m.groups()
            end = find_close(s, m.end() - 1)
            if only and name not in only: continue
            body = s[m.end():end]
            # an unused context parameter (`_c`) cannot be used for the reads: only bodies that need none
            if c.startswith('_') and re.search(r"\b(%s|%s)\b" % (slf, a), body): manual.append((name, 'the context parameter is `%s` but the body uses the receiver / arguments' % c)); continue
            nb, why = convert_body(body, c, slf, a, blk)
            if nb is None: manual.append((name, why)); continue
            # doc comments directly above would document a macro invocation (a warning): plain comments
            head = re.sub(r"((?:^[ \t]*///[^\n]*\n)+)\Z", lambda d: d.group(1).replace("///", "//"), s[pos:m.start()], flags=re.M)
            out.append(head); out.append("cfa!(%s, |%s, %s, %s| {%s});" % (name, c, a, blk, nb)); pos = end + 1; done.append(name)
        out.append(s[pos:]); s2 = ''.join(out)
    pm = re.search(r"cfa_pairs!\(([^)]*)\)", s2)
    if pm and done:
        have = [x for x in re.split(r"[\s,]+", pm.group(1)) if x]
        s2 = s2[:pm.start()] + "cfa_pairs!(" + ", ".join(have + [d for d in done if d not in have]) + ")" + s2[pm.end():]
    elif done: print("add to the file's init:  cfa_pairs!(" + ", ".join(done) + ");")
    if not dry: open(path, 'w').write(s2)
    print("converted %d: %s" % (len(done), ' '.join(done)))
    print("MANUAL %d:" % len(manual))
    for n, w in manual: print("  %s: %s" % (n, w))

main()
