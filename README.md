# sc

sc is the C and C++ engine for students, in the family of
[sgleam](https://github.com/malbarbo/sgleam) and spython. The engine is clang
and wasm-ld built for `wasm32-wasip1` as one module, cut down to what C (gnu23)
and C++ (gnu++26, with exceptions) at `-O0` need: 19.4 MB, 7.1 MB gzip, 5.5 MB
zstd. Exceptions and `setjmp`/`longjmp` use wasm's exception handling, in the
standard form (exnref), with libc++, libc++abi and libunwind built from the
LLVM pin into `build/sysroot` (`make sysroot`). Warnings come from the `-W` flags, as in clang (`-Wall`, `-Wshadow`,
`-Weverything`...); none is on beyond clang's defaults.

```sh
sc.wasm -cc1 <cc1 flags> -o out.o file.c    # compile one file (.cpp, .cc, .cxx: C++)
sc.wasm ld out.o crt1-command.o -lsetjmp -lc ...  # link with wasm-ld (C++: -lc++ -lc++abi)
sc.wasm -cc1 <cc1 flags> -emit-module-interface -o std.pcm std.cppm
sc.wasm -cc1 <cc1 flags> -fmodule-file=std=std.pcm -o out.o file.cpp  # import std;
```

`sc.wasm` is also a library: a reactor that exports the REPL's session
(`engine/sc.h`) besides `_start`. As a command it runs as above. A host of the session:
- calls `_initialize` once per instance (a second call traps), and never
  `_start`;
- calls the exported `chdir` with the directory where a cell's
  `#include "..."` files are: the guest starts in `/`;
- puts the arguments and the cells in the guest's memory with the exported
  `malloc` and `free`, and reads a result at `sc_result_ptr`;
- calls the exported `sc_pack("/sc")`: the session reads the headers and
  libraries from the pack in the module (`engine/sc_pack.cpp`), under
  `/sc`. Without the call it reads the disk. It links its cells in memory,
  with no temporary files. The pack is the bytes `sc_pack_image` gives,
  which the session only reads: a host that snapshots the memory may leave
  them out.

`node:wasi` refuses a module with both `_initialize` and `_start`, so pass
it an object in place of the instance (`e` its exports):
`wasi.start({exports: {memory: e.memory, _start() { e._initialize(); e._start(); }}})`
for the command, `wasi.initialize({exports: {memory: e.memory, _initialize: e._initialize}})`
for the library (`bench/cc.mjs`).

`build/sc` is what ships: the REPL (`sc`, `sc FILE`, `sc help`), with
`sc.wasm` in it, compiled for wasmtime and compressed (20 MB). Its compiler
is `sc.wasm`'s session in the same process, as in the browser: a cell that
fails is undone by the copy of the memory the session takes, and Ctrl-C,
the timeout and the memory limit are wasmtime's (`NOTES.md` §68). Until
then the engine was also built natively, and the compiler was a child
process that forked before each cell.

`import std;` takes a hello from 2.8 s to 0.14 s in V8. The engine builds
`std.pcm` once (6.8 s) from libc++'s `std.cppm`, without `<csignal>`, which
WASI's libc rejects.

`scload` (`src/bin/scload.rs`) runs each input with the REPL's loader as a
wasm shared object on top of the ones before:

```sh
sc.wasm -cc1 <cc1 flags for -fPIC> -o in1.o in1.c
sc.wasm ld -shared --experimental-pic --unresolved-symbols=import-dynamic in1.o -lc \
  libclang_rt.builtins.a -o in1.so
scload -L build/sysroot/lib/wasm32-wasip1 in1.so in2.so ...   # then main, if any
```

`NOTES.md` (Portuguese) records how the build was chosen and measured.

## Layout

- `engine/` is the code of the engine. `sc.h` is its C API (`docs/plan-repl.md`
  §2). `sc_main.cpp` dispatches `-cc1` and `ld` (`sc_main`), and
  `sc_entry.cpp` is the executables' `main`. `sc_inv.cpp` builds clang's invocation in code rather than through the
  cc1 option parser. `sc_backend.cpp` replaces clang's `BackendUtil` with the
  O0 pipeline (the always-inliner, the coroutine lowering and codegen), so
  the optimization passes stay out. `sc_cuts.cpp`
  replaces a few LLVM functions sc does not need. `sc_session.cpp` is the
  REPL's session (one clang instance, each cell parsed on top of the ones
  before), `sc_api.cpp` the session part of `sc.h` over it (each cell linked
  into a shared object, in memory), `sc_files.cpp` the files a session reads
  in place of the disk (`sc_set_files`: `sc`'s pack, for clang and, through
  `llvm/lld-files.patch`, wasm-ld, which also reads and writes each cell
  there). `sc_start.cpp` is `sc.wasm`'s `_start`, and `sc_pack.cpp`
  its `sc_files`: the pack in the module, a squashfs without compression
  (`scripts/pack.py`) that squashfuse's library reads.
- `Cargo.toml`, `build.rs` and `src/` are the Rust crate `sc`
  (`NOTES.md` §51). `cargo build --release` makes
  `build/cargo/release/sc` and `scload`: `build.rs` runs `make sc-deps`
  (what `sc` embeds). `sc` embeds `build/sc.wasm`, compiled by wasmtime
  and compressed with zstd, and a squashfs `build.rs` writes
  (`docs/plan-repl.md` §5.4) with the session's arguments and the libraries
  the loader loads, each with its `.cwasm`, which the loader takes in
  place of compiling it (`src/bin/sc/pack.rs`). The session's headers
  and libraries are in `sc.wasm`'s own pack. Installing `sc` is copying
  it: it runs anywhere, and writes only the REPL's history and theme.
  From a clean checkout that is the LLVM pin built twice (native tools,
  then wasm) and the sysroot, without `make learn`: the cuts are in
  `cuts/`.
  - `src/engine/` is bindgen over `engine/sc.h`, `Log` (the accepted
    cells, which it replays when the session is lost) over a `Compiler`,
    and, with the `engine` feature (the default), `Guest`: `sc.wasm`'s
    session on wasmtime, the compiler of `sc` (`NOTES.md` §68). Inside
    `sc.wasm` (`wasm/`), `Session` is a safe Rust API over the engine
    linked in (§23, §24). `make test-proto` runs the tests of `Log` over
    `Guest` (`tests/session.rs`).
  - `src/loader.rs` loads wasm shared objects the way the REPL does:
    `libc.so` and `libc++.so` from wasi-sdk, then each input, sharing one
    memory and one function table. A definition in an input hides an
    older one for the inputs after it, and an input may use what a later
    one defines. `NOTES.md` §18 has the design. It asks the wasm
    runtime for a few primitives (`src/loader/runtime.rs`, §63):
    `src/loader/native.rs` gives them on wasmtime (the `native` feature),
    `src/loader/host.rs` inside `sc.wasm`, as `env.wasm_*` imports of the
    host (§64). `src/loader/config.rs` is its wasmtime `Config`, which
    `build.rs` compiles the `.cwasm` with. `wasm/` is the staticlib of
    the crate that `sc.wasm` links: the loader, and its export
    `sc_scload`.
  - `src/bin/sc/` is the REPL, `src/bin/scload.rs` the loader alone, for
    the batteries. `sc --replay` is the test of the REPL's side
    (`test/split.py`, `test/session.py`); with `SC_CWASM` naming the uncut
    `sc.wasm` compiled by `sc --precompile` (`build/sc-full.cwasm`), it
    makes their base.
- `llvm/` has the patches over the LLVM pin (`Makefile` has the commit) and the
  CMake toolchain file for wasi-sdk. `wasi-host.patch` makes LLVM build for
  WASI, from YoWASP's patch. `no-veclibs.patch` lets `scripts/trim.py` build
  `TargetLibraryInfo` without the vector library tables. `dylink-weak.patch`
  makes wasm-ld list the weak exports of a shared object, so the loader keeps
  the first copy of an inline function, a vtable or a typeinfo.
  `libcxx-locale.patch` keeps libc++'s z/OS locale shims off WASI.
  `incremental-c-scopes.patch` keeps a REPL cell's block scopes in C from
  leaking names into the cells after it (`NOTES.md` §24).
  `incremental-stmts.patch` lets a REPL cell start with `-` or `+`, and
  keeps the value of an expression without its `;` at the end of a cell,
  which the REPL shows, from being discarded (`NOTES.md` §26).
  `asan-cleanupret.patch` keeps ASan from clearing a frame's shadow at
  every exception cleanup inside the function, which made `main` of a C++
  program many times bigger (`NOTES.md` §34). `pattern-init.patch`
  gives an uninitialized integer 0xAA… on wasm32 too, where clang gives
  it -1, which looks initialized; a pointer keeps 0xFFFFFFFF (§42).
  `repl-outside-function.patch` is for what a REPL cell has outside a
  function: an error for a `return` there, which clang dropped without
  one, crashing CodeGen (§43), and for a `static` local there, which has
  no function to be named after; a lambda or a class local to a statement
  there is mangled as one in a function `__stmts_N` (§45).
  `incremental-anon-namespace.patch` makes the anonymous namespace of
  every cell the one of the first, as in one file: each cell has a
  `TranslationUnitDecl` of its own, and its anonymous namespace was
  another, so a name redefined there was ambiguous. It is in the
  `TranslationUnitDecl`'s accessors, as `NamespaceDecl` does it (§46).
  `incremental-input-end.patch` ends the loops that stop at the end of the
  file at the end of a cell too: a cell that ends inside a bracket (`int
  f() {`) or inside a `_Pragma(` hung the engine. In the parser, the end of
  the cell inside a bracket is the end of the file, and the counts of
  brackets are 0 again at the end of each cell. In the preprocessor, the
  loops of `_Pragma(`, of a macro's arguments and of `__has_*(` stop there
  too; the end of the cell lexed 65536 times is the end of the file, a
  safety net (§46).
  `incremental-access.patch` keeps the guess between a statement and a
  declaration at the top of a cell from checking access early: it
  rejected `B::C::C() {}` for a private class `C` of `B` (§46).
  `incremental-remove-decl.patch` lets `DeclContext::removeDecl`, which
  takes the decls of a cell that failed back out, skip a name with no
  lookup entry: the variable of a tuple-like binding is added hidden, and
  a decl added to a namespace from a module is not in its lazy table; the
  release build read past the table there (§48).
  `lld-undef-index.patch` keeps wasm-ld from taking the function index
  of an undefined function that only a custom section names, as an
  annotation on a declared function does: in a `-shared` link it has
  none, and wasm-ld crashed (§55).
  `incremental-stmt-location.patch` gives a statement of a cell its place
  before the parser reads it, for the names of what is local to it.
  `incremental-c-init.patch` lets a cell in C initialize a variable with
  a value that is not constant. `incremental-stmt-attrs.patch` gives the
  function that holds the statements of a cell the attributes of the
  target, which `setjmp` needs (§78).
  `runtimes.cmake.in` is the toolchain file for libc++ with exceptions.
- `cuts/` lists what the link leaves out. See [Cuts](#cuts).
- `scripts/link.py` links the engine from the LLVM libraries and applies the
  cuts. `scripts/trim.py` builds the trimmed intrinsics table and
  `TargetLibraryInfo`. `attrib.py`, `cat2.py` and `o0passes.py` are for
  measuring (see `NOTES.md` §10). `scripts/flags.py` has the engine's flags:
  `[c++|gnu17] [pic] [pcm|mod]` prints the cc1 flags, `--session c|c++
  <build>` a REPL session's arguments.
- `test/corpus.py` runs the corpus through an engine (`WFLAGS=-Weverything`
  adds warnings).
  `test/checkinv.cpp` checks `sc_inv.cpp` against clang's option parser.
  `test/samples/` (C), `test/cxx/` (C++) and `test/mod/` (C++ with
  `import std;`) have small student-style programs. `test/split.py` cuts
  every program of the corpus into REPL cells (`test/cells.py`) and runs
  them through `build/sc --replay`. `test/session.py` has the other slices of
  the session: every source of the corpus as one cell (`ses-`), the
  sequences of cells, undos and restarts in `test/seq/` (`seq-`), the
  sources that crash the engine between good cells (`crash-`) and the
  memory over 1000 cells (`mem-`). `test/node/loader.mjs` is
  `src/loader.rs` in JS, and `test/node/scload` the `scload` over it
  (`make test-split-node`, `NOTES.md` §57). `test/node/wasm.mjs` is
  the host's primitives over the JS API, and `test/node/scload-rs` the
  `scload` of `sc.wasm` on them (`make test-split-node-rs`, §64). `test/repl/` has
  sequences of REPL inputs (`c1.c`, `c2.c`...).
- `rt/sc_rt.c` is `libsc_rt`, in the sysroot: the handlers of UBSan's
  checks and of libc++'s hardening for the levels `on` and `strict` of
  `--safety`, which say the error and trap (`NOTES.md` §32).
  `rt/sc_asan.c`, in the same library, is ASan's runtime: the shadow, the
  allocator with its redzones and quarantine, and the checked libc
  functions, those that write (`scanf` among them, §39) and those that read
  the program's strings (§41), named as wasm-ld's `--wrap` names them
  (`NOTES.md` §34).
  It asks the loader for the stacks where each block was allocated and
  freed, which the reports show (§36), and finds the blocks nothing
  reaches, the leaks of `strict` and of `:leaks` (§37). `rt/c_longjmp.s` is the tag of
  `setjmp`/`longjmp`, defined strong in the sysroot's `libsetjmp.so`
  (§35). `rt/ignorelist.txt` keeps the checks of `strict` alone (U-strict)
  out of the sysroot's headers (§40).
- `bench/` times the engine in V8 (`cc.mjs`) and compares O0/O1/O2 code.
- `build/` holds everything generated and is not tracked.

## Build

Needs cmake, ninja, a native clang and lld, `wasm-opt` (binaryen),
`wasm-tools`, `wasmtime`, `llvm-cxxfilt`, `mksquashfs` (squashfs-tools,
for the pack in `sc.wasm`) and, for `sc` and the loader,
cargo and libclang (bindgen). `rust-toolchain.toml` has the version of
Rust, which rustup installs.

```sh
make             # build/sc.wasm; the first run builds LLVM twice (~1 h)
make test        # the corpus on build/sc.wasm against the uncut engine
make test-small  # only the ~240 programs that are linked and run
make test-warn   # the corpus with -Weverything against the uncut engine
make checkinv    # the invocation of sc_inv.cpp against clang's parser
make size        # raw, gzip and zstd sizes
make loader      # build/cargo/release/scload
make learn       # rebuild what the cuts keep, from the corpus
make repl        # build/cargo/release/sc, the REPL
make test-proto  # Log over sc.wasm's session (tests/session.rs)
make learn-session # after make learn: what only the REPL's session calls
make test-split  # the corpus's programs as REPL cells (build/sc)
make test-stmts  # the statements of their main functions as REPL cells
make test-session # the session's other slices (test/session.py) against the uncut sc.wasm
make test-session-warn # ses-, seq- and crash- with -Weverything
make test-split-node # test-split with the JS loader (test/node/scload)
make test-split-node-rs # and with sc.wasm's loader on Node (test/node/scload-rs)
```

The CI runs these batteries after a push to `main` that changes the code or the
tests (`.github/workflows/engine.yaml`), and a release runs all of them before
it publishes. `NOTES.md` §83 has the times.

The first `make` fetches wasi-sdk 29, the LLVM pin with the patches, and the
corpus (c-testsuite and gcc's torture tests). It then builds LLVM natively for
tablegen and wasm-ld, and cross-builds it for wasm.

On x86_64 Linux, Nix can give the tools and the LLVM in the versions that
`flake.lock` pins. It needs flakes enabled and the sandbox on. Rust still comes
from rustup, which the shell has:

```sh
scripts/nix-llvm.sh  # wasi-sdk and the two LLVMs, in build/
nix develop          # a shell with the tools
make repl
```

`scripts/nix-llvm.sh` stops if `build/` already has an LLVM that `make` built.
It passes its arguments to `nix build`, so another machine can compile the LLVM
(`--max-jobs 0 --builders ...`). Run it again after a change to the pin or to
`llvm/`. `NOTES.md` §79 says what is reproducible.

## Cuts

The link keeps only what the corpus uses. There are two kinds of cut:

- **Objects** (`cuts/objects.txt`): regexes over archive member paths. The
  archives are rebuilt without the matching objects, and each function left
  undefined gets a stub that traps. Lines starting with `!` keep an object.
- **Functions** (`cuts/symbols.txt`): every global function selected is
  redirected with `wasm-ld --wrap` to a stub that traps, so `--gc-sections`
  drops its body. `cuts/symbols.used` lists the ones the corpus calls, which
  stay. Pass initializers that O0 does not use become empty functions instead
  (`noop:` rules). `cuts/o0init.txt` lists the ones O0 does use.

`make learn` rebuilds `cuts/symbols.used` and appends to `cuts/objects.txt`,
running the corpus with `-Weverything` so the code of every warning stays.
First it links with every wrapper recording its first call and forwarding to
the original function, and runs the corpus once. Then it checks the cut engine
against the uncut one and puts back anything that traps. Run it after changing
a cut rule or bumping LLVM, then `make test`.

A C or C++ feature the corpus does not cover can reach a stub. The engine then
traps with `unreachable`.

What only the REPL's session calls is in `cuts/symbols.session.used`, by
demangled name. `make learn-session` (`scripts/learn_session.py`) learns it
on `sc` with the cut `sc.wasm` being learned as its compiler (`SC_CWASM`),
from the cut functions that trap in the session's slices (`ses-` and
`seq-` and `crash-` with `-Weverything`, and `split-`), and puts back the
objects they are in. Until `NOTES.md` §68 the engine was also built
natively, and the list has what that one called too, matched by demangled
names where `int64_t` was `long` and `std::` libstdc++'s.

The corpus has 11,736 files: c-testsuite, gcc's torture tests (`execute/` is
linked and run, `compile/` only compiled), clang's own C and C++ tests
(compiled only) and the programs in `test/samples`, `test/cxx`, `test/mod`
and `test/repl`.
The engine first builds the `std` module, which `test/mod` imports. The engine
itself writes each object to a file and links the programs with `sc.wasm ld`,
so the cuts keep what the linker needs. The programs are also compiled with
`-fPIC`, linked as shared objects and run by the loader (`pic-` results), as
the REPL will do with each input, and the sequences in `test/repl` run as
REPL sessions (`repl-`). The
compile-only files compare the diagnostics and the md5 of the object. The
reference is `build/sc-full.wasm`, the same engine without cuts.
