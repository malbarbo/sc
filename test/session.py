#!/usr/bin/env python3
"""Phase 3 of docs/plan-repl.md (§6): the REPL's session on sc (build/sc), whose
compiler is sc.wasm's session on wasmtime (NOTES.md §68), as the REPL
drives it, `<engine> --replay` (src/bin/sc/main.rs). split- is test/split.py.
SC_CWASM puts another sc.wasm in place of the one sc embeds: the uncut one
makes the base (Makefile).

usage: session.py [--update] [<engine> [<outdir> [<base summary.json>]]]
       (build/sc, build/res/session)
SLICES=ses,seq,crash,mem picks the slices (all); ONLY=<name>,... (or a
file of names) the results; JOBS sets the parallelism (48); WFLAGS adds warning flags to the
session's (e.g. -Weverything; then seq- is not checked against expected.txt)
SHARD=<k>/<n> runs the part k, from 1, of the n parts of the results, and
compares only its names with the base. seq- is whole in the first part

ses-    each source of the corpus (test/corpuslib.py) as the one cell of a
        session: accepted if and only if it compiles whole (the one-shot
        sc.wasm's base, build/res/base: pic- for a program), and a program
        gives the output of pic-. A source the corpus only compiles may fail
        to link. With WFLAGS, the base is build/res/wev-base.
        The session runs in the source's directory. KNOWN lists where a
        session cannot be the whole compile, with the reason.
seq-    test/seq/NAME.c or NAME.cpp, cells separated by a line `//%%`; a
        cell `//%undo` or `//%restart` (a new instance that replays the log)
        is that step. What the cells and the run give must be
        test/seq/expected.txt (--update writes it).
crash-  each source on which the one-shot engine crashes or stops with a
        fatal error (the base), as a cell between two good ones, then
        a %restart and a good cell with main: the session goes on, the
        replay exports the same names and the program runs. In the session
        the cell may only fail: `#pragma clang __debug parser_crash` is an
        error where a cell is parsed.
mem-    1000 small cells, C and C++, each in one session: after the first
        100, the module's memory.size grows by less than 50 KB a cell, and by
        less than 5 MB over any 100 cells, each a link (§4).

Writes <outdir>/<name>.txt and <outdir>/summary.json (ses-, seq- and crash-,
normalized as the corpus's); with a base summary, lists the results that
differ from it or that it does not have. Fails if a slice's own check
fails. A function the cuts removed that the engine calls (scripts/link.py) is
a line `sc: cut function called: <name>` of the result.
"""
import difflib, glob, json, os, re, shutil, statistics, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from corpuslib import IGNORE, diff, norm_hash, only_names, run_all, sources, source_name
from cells import JS, expected, run, same, std_pcm

R = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
sys.path.insert(0, f'{R}/scripts')
from flags import PACK, session  # the engine's flags
B = f'{R}/build'
SEQ = f'{R}/test/seq'
W_EXTRA = os.environ.get('WFLAGS', '').split()
# the one-shot engine's results, with the same warnings: -Weverything turns
# some errors into warnings
UPDATE = '--update' in sys.argv[1:]
ARGS = [a for a in sys.argv[1:] if a != '--update']
ENG = os.path.realpath(ARGS[0] if ARGS else f'{B}/sc')
BASE = f'{B}/res/{"wev-" if W_EXTRA else ""}base'
OUT = os.path.realpath(ARGS[1] if len(ARGS) > 1 else f'{B}/res/session')
# where a session is not the whole compile (NOTES.md §46)
FILE = '__FILE__ (#include, #embed, __has_embed) names the cell, which is no file'
MODULE = 'a module declaration cannot be in a cell'
STMT = 'an expression at the top is a statement in a cell'
DIR = 'the session runs in the source\'s directory, which has what "../" names; the corpus maps only the source'
TMP = 'the corpus runs the engine without /tmp, which #pragma clang module build writes to; sc gives sc.wasm the host\'s files'
TU = 'a check at the end of the translation unit, which a session does not reach'
INIT = 'a cell runs the initializer of a variable in C, which a whole source takes only if it is constant'
LD = 'wasm-ld fails on the shared object, outside the session too'
G = 'gcc-ts_gcc_testsuite_gcc.c-torture_'
C = 'src_clang_test_'
KNOWN = {f'ses-{k}': v for k, v in {
    G + 'execute_pr98304-2': DIR, G + 'compile_pr88423': DIR, C + 'SemaCXX_attr-callback': DIR,
    C + 'CodeGenCXX_alloc-token-pointer': DIR, C + 'CodeGenCXX_alloc-token': DIR,
    C + 'Preprocessor_cl-pathmap': STMT, C + 'Preprocessor_dumptokens_phyloc': STMT,
    C + 'Preprocessor_macro_rparen_scan': STMT, C + 'Misc_diag-macro-backtrace': STMT, C + 'Frontend_rewrite-macros': STMT,
    C + 'CXX_basic_basic.def_p4': TU, C + 'CXX_basic_basic.link_p8': TU,
    C + 'Sema_embed_compound_literal': FILE, C + 'Sema_excess-embed-data': FILE, C + 'CodeGen_excess-embed-data': FILE,
    C + 'Preprocessor_embed___has_embed_supported': FILE, C + 'SemaCXX_embed-init-list': FILE,
    C + 'SemaCXX_uninitialized': FILE, C + 'SemaCXX_warn-deprecated-specializations-in-system-headers': FILE,
    C + 'SemaCXX_warn-sysheader-macro': FILE, C + 'SemaCXX_warn-using-namespace-in-header': FILE,
    C + 'Misc_warn-sysheader': FILE,
    C + 'SemaCXX_P2615': MODULE, C + 'SemaCXX_lookup-through-export': MODULE,
    C + 'CodeGenCXX_cxx20-module-decomp-1': MODULE, C + 'CodeGenCXX_cxx20-module-initializer-pacbti': MODULE,
    C + 'CodeGenCXX_cxx20-module-part-1a': MODULE, C + 'CodeGenCXX_cxx20-module-part-1b': MODULE,
    C + 'CodeGenCXX_module-extern-C': MODULE, C + 'CodeGenCXX_module-intializer-pmf': MODULE,
    **{C + f'CXX_module_module.unit_p7_t{i}': MODULE for i in range(1, 6)},
    G + 'compile_20001116-1': INIT, C + 'Sema_static-init': INIT, C + 'Sema_switch-1': INIT,
    C + 'Sema_warn-unreachable-file-scope': INIT, C + 'Frontend_highlight-text': INIT,
    C + 'AST_cc-modifier': LD + ': "duplicate symbol name" for an asm operand "X"(f); in the session a fatal error, which exits',
    C + 'CodeGenCXX_wasm-reftypes-mangle': 'the guess between a statement and a declaration at the top takes'
                                          ' `void (*__funcref f)();` for a statement',
}.items()}
KNOWN[f'ses-{C}CodeGenCXX_microsoft-abi-emit-dependent'] = TMP
BIG = ('an object of hundreds of MB: the corpus\'s sc.wasm fails to write it under wasmtime ("IO failure on output'
       ' stream: Out of memory"); a session links it in memory')
KNOWN.update({f'ses-{k}': BIG for k in (G + 'compile_20080625-1', G + 'compile_pr103813', C + 'SemaCXX_large-array-init')})
STACK = ('a recursion that overflows the 512 KiB of wasm stack the corpus gives sc.wasm; sc gives the compiler'
         ' 8 MiB (COMPILER_STACK)')
KNOWN.update({f'ses-{k}': STACK for k in (G + 'compile_limits-pointer', C + 'Sema_deep_recursion', C + 'Sema_many-logical-ops',
                                          C + 'CodeGenCXX_castexpr-basepathsize-threshold', C + 'CodeGenCXX_cxx2b-deducing-this')})
KNOWN.update({f'ses-{k}': v for k, v in JS.items()})
# not run: names whose demangling grows exponentially, which wasm-ld does
# for each cell's link (the corpus only compiles them); and one that takes
# 49 s alone, which under 48 jobs passes the 120 s of a replay or not
SKIP = {C + 'CodeGenCXX_mangle-ms-back-references-pr13207', C + 'CodeGenCXX_pr29160',
        G + 'compile_limits-externdecl'}


def shard():
    """the part of SHARD, from 0, and how many there are"""
    s = os.environ.get('SHARD') or '1/1'
    m = re.fullmatch(r'(\d+)/(\d+)', s)
    if not m or not 1 <= int(m[1]) <= int(m[2]):
        sys.exit(f'session.py: SHARD={s} is not <k>/<n>, with k from 1 to n')
    return int(m[1]) - 1, int(m[2])


def root(mod=False):
    """where the session's headers and libraries are: the pack sc embeds
    (docs/plan-repl.md §5.4), but with std.pcm, which sc --cc1 builds from the
    disk"""
    return B if mod else PACK


def flags(p):
    """the session's flags for the source p"""
    cxx = p.endswith(('.cpp', '.cc', '.cxx'))
    c17 = p.startswith((f'{B}/c-testsuite/', f'{B}/gcc-ts/'))
    mod = '/test/mod/' in p or 'import std;' in open(p, errors='replace').read()
    fl = session(cxx, root(mod), c17, mod, f'{OUT}/std.pcm')
    return fl[:fl.index('--')] + W_EXTRA + fl[fl.index('--'):]


def status(txt):
    """the status of each cell"""
    return re.findall(r'^== \S+ (\w+)$', txt, re.M)


def repl(name, p, cells, runs):
    """the cells (bytes: a source's \\r\\n as it is; or the steps %undo and
    %restart) through `<engine> repl`, in the source's directory, where a
    cell's "..." includes are. When runs(txt, ok) (ok: the session went on
    to the end), the shared objects run. The output, ok and what the run
    printed (None if not run); the output is <OUT>/<name>.txt"""
    d = f'{OUT}/{name}'
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    files = []
    for i, c in enumerate(cells):
        if c in ('%undo', '%restart'):
            files.append(c)
            continue
        files.append(f'{d}/c{i + 1:03}{os.path.splitext(p)[1]}')
        open(files[-1], 'wb').write(c)
    try:
        r = run_all([ENG, '--replay', d] + files + ['--'] + flags(p), 120, cwd=os.path.dirname(p))
        # what the engine writes on a crash (a backtrace) is not the
        # session's, but for the cut function it called
        cut = ''.join(re.findall(r'^sc: cut function called: \S+\n', r.stderr.decode(errors='replace'), re.M))
        txt, ok = r.stdout.decode(errors='replace') + cut + f'repl exit={r.returncode}\n', r.returncode == 0
    except subprocess.TimeoutExpired:
        txt, ok = 'repl TIMEOUT\n', False
    out = run(sorted(glob.glob(f'{d}/*.so'))) if runs(txt, ok) else None
    txt = (txt + (out or '')).replace(d + '/', '').replace(OUT + '/', 'OUT/')
    open(f'{OUT}/{name}.txt', 'w').write(txt)
    shutil.rmtree(d)
    return txt, ok, out


# --- ses-

def whole(name, runs):
    """whether the source compiles whole: its pic- for a program"""
    t = open(f'{BASE}/{"pic-" * runs}{name}.txt').read()
    return 'cc1 exit=0\n' in t and (not runs or 'ld exit=0\n' in t)


def ses(name, src):
    p, runs, n = src
    txt, ok, out = repl(name, p, [open(p, 'rb').read()], lambda txt, ok: runs and status(txt) == ['ok'])
    acc = status(txt) == ['ok']
    # the corpus only compiles what it does not run: a cell that fails to link compiled
    linked = re.search(r'^wasm-ld: error:', txt, re.M) and not re.search(r'^\S+:\d+:\d+: (fatal )?error:', txt, re.M)
    good = ok and (acc or not runs and bool(linked)) == whole(n, runs)
    return txt, good and (out is None or same(out, expected(n)))


# --- seq-

def seq(name, p):
    cells = [c if c.strip() not in (b'//%undo', b'//%restart') else c.strip()[2:].decode()
             for c in re.split(rb'^//%%\n', open(p, 'rb').read(), flags=re.M)]
    return repl(name, p, cells, lambda txt, ok: ok)[0], None


# --- crash-

BEFORE = b'int sc_before(void) { return 41; }\n'
AFTER = b'int sc_after(void) { return sc_before() + 1; }\n'
MAIN = b'#include <stdio.h>\nint main(void) { printf("%d\\n", sc_after()); }\n'


def crashes(name):
    """whether the one-shot engine crashes on the source or stops with a fatal error"""
    m = re.search(r'^cc1 exit=(\d+)$', open(f'{BASE}/{name}.txt').read(), re.M)
    return m is not None and m[1] not in ('0', '1')


def crash(name, src):
    p = src[0]
    cells = [BEFORE, open(p, 'rb').read(), AFTER, '%restart', MAIN]
    # all but the source's cell accepted
    txt, _, out = repl(name, p, cells, lambda txt, ok: ok and (st := status(txt))[:1] + st[2:] == ['ok'] * 4)
    return txt, out == '42\nrun exit=0\n'


# --- mem-

def mem_cells(cxx, n):
    """n small cells: functions, globals and statements; in C++ with
    templates and std::string"""
    cs = ['#include <string>\n#include <vector>\n' if cxx else '#include <stdio.h>\n']
    for i in range(1, n):
        k = i % 4
        if k == 1:
            cs.append(f'int f{i}(int x) {{ return x * {i % 7} + {i}; }}\n')
        elif k == 2:
            cs.append(f'int g{i} = {i};\n')
        elif k == 3:
            cs.append(f'g{i - 1} += f{i - 2}(g{i - 1});\n')
        elif cxx:
            cs.append(f'template <class T> struct S{i} {{ T v; T get() const {{ return v; }} }};\n'
                      f'std::string s{i} = std::to_string(S{i}<int>{{{i}}}.get());\n')
        else:
            cs.append(f'struct S{i} {{ int a, b; }};\nint h{i}(struct S{i} s) {{ return s.a + s.b; }}\n')
    return cs


def mem(name, cxx):
    """the module's memory.size after each cell, which sc writes with
    SC_MEMORY_SIZE (src/engine/guest.rs)"""
    d = f'{OUT}/{name}'
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    files = []
    for i, src in enumerate(mem_cells(cxx, 1000)):
        files.append(f'{d}/c{i + 1:04}.{"cpp" if cxx else "c"}')
        open(files[-1], 'w').write(src)
    t0 = time.time()
    try:
        r = subprocess.run([ENG, '--replay', d] + files + ['--'] + session(cxx, root()), capture_output=True, text=True,
                           timeout=600, env=dict(os.environ, SC_MEMORY_SIZE='1'))
        sizes = [int(m) // 1024 for m in re.findall(r'^sc: memory.size (\d+)$', r.stderr, re.M)]
        st = re.findall(r'^== \S+ (\w+)$', r.stdout, re.M)
        bad = [f'cell {i + 1}: {s}\n' for i, s in enumerate(st) if s != 'ok']
        if r.returncode or len(sizes) != len(files):
            bad.append(f'exit {r.returncode}, {len(sizes)} memory sizes: {r.stderr[-2000:]}\n')
    except subprocess.TimeoutExpired:
        sizes, bad = [], ['TIMEOUT\n']
    shutil.rmtree(d)
    rows = list(enumerate(sizes, 1))
    if bad or len(rows) < 300:
        txt = ''.join(bad) + f'after {len(rows)} cells\n'
        open(f'{OUT}/{name}.txt', 'w').write(txt)
        return txt, False
    secs = time.time() - t0
    slope = statistics.linear_regression(*zip(*rows[100:])).slope
    step = max(rows[i + 100][1] - rows[i][1] for i in range(100, len(rows) - 100))
    good = slope < 50 and step < 5 * 1024
    txt = (f'{len(rows)} cells, {secs / len(rows) * 1000:.1f} ms a cell; memory {rows[99][1] // 1024} MB after 100,'
           f' {rows[-1][1] // 1024} MB after {len(rows)}; slope {slope:.1f} KB a cell, at most {step} KB over 100 cells\n')
    open(f'{OUT}/{name}.txt', 'w').write(txt + ''.join(f'{x} {y}\n' for x, y in rows))
    return txt, good


def main():
    os.makedirs(OUT, exist_ok=True)
    slices = os.environ.get('SLICES', 'ses,seq,crash,mem').split(',')
    only = only_names()
    part, parts = shard()
    srcs = {}
    for p, runs in sources(R, B):
        srcs[source_name(p, R, B)] = (p, runs)  # the last of a name, as the corpus's results
    srcs = [(p, runs, n) for n, (p, runs) in srcs.items() if n not in SKIP]
    # the part of a name comes from the sources, because the list of crash-
    # depends on the base
    part_of = {n: i % parts for i, n in enumerate(['c', 'cxx'] + [n for _, _, n in srcs])}

    def mine(name):
        s, n = name.split('-', 1)
        return (0 if s == 'seq' else part_of.get(n, 0)) == part

    srcs = [s for s in srcs if part_of[s[2]] == part]
    # (name, slice, its argument), the longest first: mem- is 1000 cells in a row
    jobs = []
    if 'mem' in slices:
        jobs += [(f'mem-{"cxx" if x else "c"}', mem, x) for x in (False, True)]
    if 'crash' in slices:
        jobs += [(f'crash-{s[2]}', crash, s) for s in srcs if crashes(s[2])]
    if 'ses' in slices:
        jobs += [(f'ses-{s[2]}', ses, s) for s in srcs]
    if 'seq' in slices:
        jobs += [('seq-' + os.path.splitext(os.path.basename(p))[0], seq, p)
                 for p in sorted(glob.glob(f'{SEQ}/*.c') + glob.glob(f'{SEQ}/*.cpp'))]
    if only:
        jobs = [j for j in jobs if j[0] in only]
    jobs = [j for j in jobs if mine(j[0])]
    std_pcm(OUT)
    with ThreadPoolExecutor(int(os.environ.get('JOBS', '48'))) as ex:
        rs = list(ex.map(lambda j: (j[0], *j[1](j[0], j[2])), jobs))
    bad = [n for n, _, good in rs if good is False and n not in KNOWN]
    known = [n for n, _, good in rs if good is False and n in KNOWN]
    for n in (n for n, _, good in rs if good and n in KNOWN):
        print('KNOWN, now good (take it out of KNOWN):', n)
    for n, txt, _ in rs:
        if n.startswith('mem-'):
            print(n, txt.splitlines()[-1])
    # seq-: the expected output, all of them in one file
    got = ''.join(f'== {n}\n{txt}' for n, txt, _ in rs if n.startswith('seq-'))
    if 'seq' in slices and not W_EXTRA and part == 0:
        if UPDATE and not only:
            open(f'{SEQ}/expected.txt', 'w').write(got)
        exp = open(f'{SEQ}/expected.txt').read() if os.path.exists(f'{SEQ}/expected.txt') else ''
        if only:
            exp = ''.join(x for x in re.split(r'^(?=== seq-)', exp, flags=re.M) if x[3:].split('\n')[0] in only)
        d = list(difflib.unified_diff(exp.splitlines(), got.splitlines(), 'expected.txt', 'got', lineterm=''))
        print('\n'.join(d))
        bad += ['seq- (expected.txt)'] * bool(d)
    summary = {n: norm_hash(txt) for n, txt, _ in rs if not n.startswith('mem-')}
    if not only:
        json.dump(summary, open(f'{OUT}/summary.json', 'w'), indent=0, sort_keys=True)
    for n in bad:
        print('BAD', n)
    if len(ARGS) > 2:
        # the corpus's IGNORE, in each slice, and JS: the base runs on wasmtime
        def compared(k):
            s, n = k.split('-', 1)
            return n not in {*IGNORE, *JS} and (k in only if only else s in slices) and mine(k)

        base = {k: v for k, v in json.load(open(ARGS[2])).items() if compared(k)}
        for k in summary:
            if k not in base and compared(k):
                print('NOT IN THE BASE', k)
                bad.append(k)
        for k in diff(base, summary):
            print('DIFF', k)
            bad.append(k)
    print(f'{len(rs)} results, {len(bad)} bad ({len(known)} known)')
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
