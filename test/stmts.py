#!/usr/bin/env python3
"""The statements of the corpus's programs typed at the top of REPL cells
(NOTES.md §78), through sc's session (sc --replay, src/bin/sc/main.rs).

usage: stmts.py [<engine> [<outdir>]]   (build/sc, build/res/stmts)
ONLY=<name>,... (or a file of names) runs only those programs; JOBS sets the parallelism (48)

test/split.py leaves the body of main inside main. Here the declarations are
cells as there, and then the body of main is:
stmts-  one cell for each statement
one-    one cell
block-  one cell, inside { }
A `return` of main becomes a call of exit, and the one that ends main goes.
The output must be the one of the program compiled whole as a shared object
(pic-, in the one-shot sc.wasm's base, build/res/base). A program that does
not compile whole, or whose main cut() does not understand, is left out.
KNOWN lists the results that differ, with the reason.

Writes <outdir>/<shape>-<name>.txt (the cells' statuses and diagnostics, then
the run) and lists the results that differ.
"""
import glob, os, re, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from cells import expected, run, same, split, std_pcm
from corpuslib import only_names, run_all, source_name, sources

R = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, f'{R}/scripts')
from flags import PACK, session  # the engine's flags
B = f'{R}/build'
ENG = os.path.realpath(sys.argv[1] if len(sys.argv) > 1 else f'{B}/sc')
OUT = os.path.realpath(sys.argv[2] if len(sys.argv) > 2 else f'{B}/res/stmts')
SHAPES = ('stmts', 'one', 'block')
TOP = ('stmts', 'one')  # where the variables of main are global
G = 'gcc-ts_gcc_testsuite_gcc.c-torture_execute_'


def known(shapes, reason, *names):
    return {f'{s}-{n}': reason for s in shapes for n in names}


KNOWN = {
    **known(TOP, 'an asm at the top is a declaration, with no operands, qualifiers or labels', *(G + n for n in (
        '20071211-1', 'pr103376', 'pr110252-2', 'pr121957', 'pr123625-3', 'pr43385', 'pr43560', 'pr45695', 'pr46309',
        'pr49390', 'pr52286', 'pr56205', 'pr56866', 'pr63641', 'pr65053-2', 'pr78438', 'pr78726', 'pr79354',
        'pr79737-2', 'pr82954', 'pr84478', 'pr85156'))),
    **known(TOP, 'a goto to a label of another statement', 'ct-00010', 'ct-00051', 'ct-00129', 'ct-00213', *(G + n for n in (
        '20000605-3', '20040704-1', '20071029-1', '950714-1', 'loop-8', 'pr123625', 'pr43220', 'pr68911', 'pr77766',
        'pr85529-1', 'pr85582-1'))),
    **known(TOP, 'an array of variable length at the top', 'p1', *(G + n for n in (
        '20040811-1', '20221006-1', 'vla-dealloc-1'))),
    **known(TOP, 'a variable of main has the name of a global one', *(G + n for n in ('980612-1', 'pr80153', 'pure-1'))),
    **known(TOP, 'a variable of main has the name of a function of libc or of a builtin',
            *(G + n for n in ('pr114396', 'pr42614', 'pr56051'))),
    **known(TOP, 'a register variable at the top', G + '931110-2', G + 'pr93494'),
    **known(TOP, 'a compound literal at the top has static storage, and C wants it constant', G + 'zero-struct-2'),
    **known(TOP, 'two variables _ are only for the block of a function', 'cxx-c18_cxx23'),
    **known(TOP, 'a lambda does not capture a global variable', 'cxx-c4_templates'),
    **known(TOP, 'it reads a member without a value, which is 0 in a global variable', 'cxx-c9_warn'),
    **known(('block',), 'a static outside a function', 'ct-00208', *(G + n for n in (
        '20000910-1', '20020615-1', '20021024-1', '20031204-1', '20040707-1', '930126-1', '931110-2', '950809-1',
        '960312-1', 'pr49768', 'pr53084', 'va-arg-4'))),
    **known(SHAPES, '__FUNCTION__ outside a function is empty', G + '20001011-1'),
    **known(SHAPES, 'an alias names a definition of an earlier cell', G + 'alias-2', G + 'alias-4'),
    **known(SHAPES, "div, with another signature than libc's", G + '20090711-1'),
    **known(SHAPES, '#line in one cell does not reach the next: each cell is a file', 'ct-00152'),
    **known(SHAPES, 'cut() does not see a return inside an #if or before a macro for `;`',
            'ct-00066', *(G + n for n in ('20050121-1', 'bitfld-6', 'bitfld-7'))),
    **known(SHAPES, 'split() cuts a declaration that has a directive inside', G + '20050215-1'),
    **known(('stmts',), 'cut() ends a statement inside an #if', G + 'pr35163'),
    **known(('stmts',), 'main is empty, and there is no cell to run', 'ct-00001', 'ct-00060'),
    **known(('stmts',), 'a longjmp to the setjmp of an earlier cell', G + '20210505-1'),
    **known(('stmts',), 'the big local variable that overflows the stack is global', G + 'pr23135'),
}

TOKEN = re.compile(r'''(?P<space>\s+|//[^\n]*|/\*.*?\*/)
  | (?P<directive>\#(?:[^\n\\]|\\.)*)
  | (?:u8|[uUL])?R"(?P<d>[^(\s]*)\(.*?\)(?P=d)"
  | (?:u8|[uUL])?"(?:[^"\\]|\\.)*"
  | (?:u8|[uUL])?'(?:[^'\\]|\\.)*'
  | \.?\d(?:[eEpP][+-]|'?[\w.])*
  | (?P<word>\w+)
  | ::|.''', re.S | re.X)


class Unknown(Exception):
    """a main that cut() does not understand"""


def tokens(src):
    return [m for m in TOKEN.finditer(src) if m.lastgroup != 'space']


class Statements:
    """The statements of a body, as (start, end) in `found`, and its returns,
    as (start, end, value) in `returns`"""

    def __init__(self, src):
        self.src, self.toks, self.i = src, tokens(src), 0
        self.found, self.returns = [], []
        while self.i < len(self.toks):
            start = self.toks[self.i].start()
            self.statement()
            self.found.append((start, self.toks[self.i - 1].end()))

    def text(self, k=0):
        if self.i + k >= len(self.toks):
            return None
        return self.toks[self.i + k][0]

    def next(self):
        if self.i >= len(self.toks):
            raise Unknown('the end of main inside a statement')
        self.i += 1
        return self.toks[self.i - 1]

    def group(self):
        """from an opening bracket to the one that closes it"""
        depth = 0
        while True:
            t = self.next()[0]
            depth += (t in '([{') - (t in ')]}')
            if depth == 0:
                return

    def until(self, end):
        """up to the first `end` outside brackets"""
        while (t := self.text()) not in end:
            if t is None or t == '}':
                raise Unknown('a statement without its end')
            self.group() if t in '([{' else self.next()

    def semicolon(self):
        self.until(';')
        self.next()

    def directive(self):
        """a directive, or everything from an #if to its #endif"""
        depth = 0
        while True:
            t = self.next()
            if t.lastgroup == 'directive':
                depth += bool(re.match(r'#\s*if', t[0])) - bool(re.match(r'#\s*endif', t[0]))
                if depth == 0:
                    return

    def statement(self):
        t = self.text()
        if t is None:
            raise Unknown('the end of main inside a statement')
        if self.toks[self.i].lastgroup == 'directive':
            return self.directive()
        if t == '{':
            self.next()
            while self.text() != '}':
                self.statement()
            self.next()
        elif t in ('if', 'while', 'for', 'switch') or t == 'template' and self.text(1) == 'for':
            self.until('({')
            if self.text() == '(':
                self.group()
            self.statement()
            if t == 'if' and self.text() == 'else':
                self.next()
                self.statement()
        elif t == 'do':
            self.next()
            self.statement()
            self.semicolon()
        elif t == 'try':
            self.next()
            self.statement()
            while self.text() == 'catch':
                self.next()
                self.group()
                self.statement()
        elif t in ('case', 'default') or self.toks[self.i].lastgroup == 'word' and self.text(1) == ':':
            self.until(':')
            self.next()
            if self.text() != '}':
                self.statement()
        elif t == 'return':
            t = self.next()
            self.semicolon()
            end = self.toks[self.i - 1]
            self.returns.append((t.start(), end.end(), self.src[t.end():end.start()].strip()))
        else:
            self.semicolon()


def find_main(cells):
    """(the cells before and after main, its parameters, its body)"""
    for k, c in enumerate(cells):
        ts = tokens(c)
        for j in range(len(ts) - 1):
            if ts[j][0] in ('(', '{', '='):
                break
            if ts[j][0] == 'main' and ts[j + 1][0] == '(':
                s = Statements.__new__(Statements)
                s.src, s.toks, s.i = c, ts, j + 1
                s.group()
                params = c[ts[j + 1].end():ts[s.i - 1].start()].strip()
                if any(t.lastgroup == 'directive' for t in ts[:j]):
                    raise Unknown('a directive in the head of main')
                head = s.i
                while s.text() not in ('{', None):
                    s.next()
                if s.text() is None:
                    break  # a declaration
                if any(t[0] == 'try' for t in ts[head:s.i]):
                    raise Unknown('main is a function try block')
                end = max(i for i, t in enumerate(ts) if t[0] == '}')
                return cells[:k] + cells[k + 1:], params, c[ts[s.i].end():ts[end].start()]
    raise Unknown('no main')


def cut(src):
    """the cells of each shape"""
    others, params, body = find_main(split(src))
    ss = Statements(body)
    exits = False

    def text(start, end):
        """the statements there, with exit in place of return"""
        nonlocal exits
        out, pos = '', start
        for a, b, value in ss.returns:
            if a < start or b > end:
                continue
            out += body[pos:a]
            if b == ss.toks[-1].end() and value in ('0', '(0)', 'EXIT_SUCCESS', ''):
                out += ';' if a != start else ''
            else:
                exits = True
                out += f'exit({value or 0});'
            pos = b
        return out + body[pos:end]

    stmts = [t for a, b in ss.found if (t := text(a, b)).strip()]
    whole = text(0, len(body))
    if params not in ('', 'void'):
        names = re.findall(r'(\w+)\s*(?:\[\s*\])?\s*(?:,|$)', params)
        if not names:
            raise Unknown('the parameters of main')
        args = f'int {names[0]} = 1;'
        if len(names) > 1:
            args += f' char *{names[1]}_[] = {{(char *)"p", 0}}; char **{names[1]} = {names[1]}_;'
        others.append(args)
    if exits:
        others.insert(0, '#include <stdlib.h>\n')
    return {'stmts': others + stmts, 'one': others + [whole], 'block': others + ['{' + whole + '\n}']}


def replay(p, name, shape, cells):
    """whether the cells give the output of the whole program"""
    cxx, mod = p.endswith('.cpp'), '/test/mod/' in p
    gnu17 = p.startswith((f'{B}/c-testsuite/', f'{B}/gcc-ts/'))
    d = f'{OUT}/{shape}-{name}'
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    files = []
    for i, c in enumerate(cells):
        files.append(f'{d}/c{i + 1:03}{os.path.splitext(p)[1]}')
        open(files[-1], 'w', errors='surrogateescape').write(c)
    try:
        r = run_all([ENG, '--replay', d] + files + ['--', '-I', os.path.dirname(p)]
                    + session(cxx, B if mod else PACK, gnu17, mod, f'{OUT}/std.pcm'), 300)
        txt = r.stdout.decode(errors='replace') + r.stderr.decode(errors='replace') + f'repl exit={r.returncode}\n'
        ok = r.returncode == 0 and not re.search(r'^== \S+ (error|lost)$', txt, re.M)
    except subprocess.TimeoutExpired:
        txt, ok = 'repl TIMEOUT\n', False
    out = run(sorted(glob.glob(f'{d}/*.so'))) if ok else None
    open(f'{d}.txt', 'w').write(txt.replace(OUT + '/', 'OUT/') + (out or ''))
    shutil.rmtree(d)
    return ok and same(out, expected(name))


def one(prog):
    """{result: whether it is the whole program's}, None for a program left out"""
    p, name = prog
    if expected(name) is None:
        return None
    try:
        shapes = cut(open(p, errors='surrogateescape').read())
    except Unknown:
        return None
    return {f'{s}-{name}': replay(p, name, s, cells) for s, cells in shapes.items()}


def main():
    os.makedirs(OUT, exist_ok=True)
    progs = [(p, source_name(p, R, B)) for p, runs in sources(R, B) if runs]
    if only := only_names():
        progs = [x for x in progs if x[1] in only]
    if any('/test/mod/' in p for p, _ in progs):
        std_pcm(OUT)
    with ThreadPoolExecutor(int(os.environ.get('JOBS', '48'))) as ex:
        rs = [r for r in ex.map(one, progs) if r]
    results = {k: ok for r in rs for k, ok in r.items()}
    bad = [k for k, ok in results.items() if not ok and k not in KNOWN]
    for k in bad:
        print('DIFF', k)
    for s in SHAPES:
        print(f'{s}: {sum(ok for k, ok in results.items() if k.startswith(s + "-"))} of {len(rs)} as the whole program')
    print(f'{len(progs)} programs, {len(progs) - len(rs)} left out, {len(bad)} results differ from pic-'
          f' ({sum(not ok and k in KNOWN for k, ok in results.items())} known)')
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
