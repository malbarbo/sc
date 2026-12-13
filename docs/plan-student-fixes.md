# Plan: eight fixes to what the student sees

Status: draft, not reviewed.

Findings 11, 12, 13, 14, 16, 19, 20 and 21 of the review of 2026-11-07. They
are one batch because a student can meet each of them, and because two of
them change `rt/` and one changes `engine/`, so one round of the batteries
covers them all. Each one was reproduced on `e9338f6` with
`build/cargo/release/sc`. Each one becomes one commit.

Out of the batch: the other findings from 10 to 38, and the encoding of the
files that a program opens or includes.

## 1. A file that is not UTF-8 (finding 12)

Today `source` (`src/repl.rs`) uses `read_to_string`. A file with `// função`
saved in Windows-1252 gives `sc: l1.c: stream did not contain valid UTF-8`
and exit 1, in `sc FILE`, `sc check` and `sc repl FILE`. gcc compiles it
without a word, and clang warns only about string literals.

Two ways to accept it:

- **A. Give the bytes to clang.** This is what the review proposes. The
  output of `printf("ação")` is then in Windows-1252. A UTF-8 terminal shows
  a wrong character. On a Windows console whose code page is not UTF-8, the
  standard library of Rust refuses a write that is not UTF-8
  (`library/std/src/sys/stdio/windows.rs`), so the text would be lost. That
  comes from reading the library, not from a run. Each literal also gets a
  warning.
- **B. Convert the file to UTF-8.** The program then behaves as if the
  student had saved the file in UTF-8, the encoding that sc and the page
  already use. `sizeof "ação"` is 7, where gcc gives 5 for the same file, and
  `'ç'` is an error, as in any UTF-8 file.

The plan takes B. `source` reads bytes. If they are valid UTF-8, nothing
changes. If not, it decodes them as Windows-1252, which is Latin-1 except for
0x80 to 0x9F, and writes one line on stderr:

    sc: prog.c is not in UTF-8: sc reads it as Windows-1252

The decoding is a table of 32 characters and needs no dependency. The five
bytes that Windows-1252 does not define become the control character of the
same number, as browsers do.

A file that starts with the BOM of UTF-16 (`FF FE` or `FE FF`), which Windows
tools can write, must not go through that table. It stays refused, with a
message that says what to do:

    sc: prog.c: the file is in UTF-16, save it in UTF-8

Tests: unit tests of the decoding in `src/repl.rs`, and `latin1.c` in
`test/checks`, with an accent in a comment and one in a literal that it
prints.

## 2. The exit code of a trap while the file loads (finding 14)

Today a global constructor that traps ends `sc FILE` with 1, the code of a
compile error. The same code in `main` ends with 134. It happens in C too,
with `__attribute__((constructor))`.

`Repl::cell` answers `Outcome::Error` both when the compiler refuses the cell
and when its code stops. `Outcome` gets a third failure, `Refused`, for the
compiler's, and `Error` stays for the code's. `run` maps `Refused` to 1 and
`Error` to 134, for the load as for `main`. The shell, `sc repl FILE` and
`repl_new` treat the two alike, so nothing else changes. An undefined symbol
stays 1, because wasm-ld refuses it before the load.

Test: `load-trap.cpp` in `test/checks`.

## 3. A read error of the REPL's input (finding 13)

Today `printf 'int x = 1;\n\351\n' | sc -q` prints `Error: stream did not
contain valid UTF-8` and exits 0. `sc` inside `sc.wasm` exits 1 for the same
input.

`ReplReader` remembers that it ended on an error, and `shell::run` returns 1
in that case. The code of an `exit` still wins, because an input that the
error cut off still runs.

Test: `not-utf8.c.repl` in `test/checks`.

## 4. The colour of `::name` (finding 16)

`highlight` (`src/bin/sc/repl_reader.rs`) takes any input that starts with
`:` for a command. It will ask `sc::repl::split`, which already knows that
`::name` is code.

Test: a unit test of `highlight`, which `make test-proto` runs (`--bins`).

## 5. CRLF in `sc.wasm`'s REPL (finding 11)

`wasm/lib.rs` strips `\n` twice, where the second was meant to be `\r`. A
line that ends in CRLF keeps its `\r`, which shows in the diagnostics. The
native `sc` strips it. The fix changes one character.

Test: `crlf.c.repl` in `test/checks`. The native `sc` already passes it, so
the check of the fix is a run of it on `test/node/sc-rs`.

## 6. A shown `nullptr_t` is not evaluated (finding 19)

Today the cell `(printf("hi\n"), nullptr)` in C, or `f()` with a
`std::nullptr_t f()` in C++, shows `nullptr` and runs nothing. `show`
(`engine/sc_session.cpp`) puts a literal 0 in the place of the expression.

`show` will cast the expression to `void *` first and then to `long long`, as
it does for any pointer. C and C++ both allow the first cast, and clang
evaluates a `nullptr_t` operand that is not a literal. The special case goes
away. Typing `(long long)(void *)E` by hand in today's `sc` confirmed it for
a comma expression, a call, a variable, a volatile variable, an assignment
and a member of a temporary, whose destructor also ran.

Test: `nullptr.c.repl` and `nullptr.cpp.repl` in `test/checks`.

## 7. The name of an overflow at the end of a vector (finding 20)

Today, a read of `*v.end()` in a `vector<int>` with 3 elements and room for 4
says `heap-buffer-overflow: read of 4 bytes, 12 bytes into a block of 16
bytes`. With 5 elements and room for 8 it says `container-overflow`. The
shadow of the last granule holds only how many of its bytes are valid, and
`kind` (`rt/sc_asan.c`) reads the reason from the next granule, which is the
redzone of the block.

In `access_error`, after `block_near` finds the block, an address inside the
size of a block with the kind `HEAP_RIGHT` is in the room of a container. The
report becomes `container-overflow`. An address at or past the end of the
block keeps its report.

Test: `vector-end.cpp` in `test/checks`.

## 8. `__asan_unpoison_memory_region` can shrink a granule (finding 21)

Unpoisoning 3 bytes of a block of 6 makes the bytes 3 to 5 invalid. The
function must keep the larger count, as compiler-rt does. The pack does not
have `sanitizer/asan_interface.h`, so only a program that declares the
function by hand can meet this. It is in the batch because it is one line
in a file that the batch already changes.

Test: `unpoison.c` in `test/checks`, whose call is under
`__has_feature(address_sanitizer)`, since `off` does not have the function.

## Order and checks

The commits go in this order: the four of `src/` (1 to 4), `wasm/` (5),
`engine/` (6), `rt/` (7, 8), and one for `NOTES.md`, with the encoding and
the exit codes. Each commit brings its tests and the lines of
`test/checks/expected.txt`.

After 1 to 4: `make check` and `make test-proto`. After all of them, once:
`make test`, `make test-session`, `make test-split`, `make test-student`,
`make test-checks`, `make test-student-node-rs`, and the new programs of
`test/checks` on `test/node/sc-rs`. `make test` compares with a base that
does not depend on `rt/` (finding 25). The change of `engine/` relinks
`sc-full.wasm`, which rebuilds the base, so 6, 7 and 8 must be in the tree
before the first `make test`.

No LLVM is compiled, and `llvm/` and `cuts/` do not change. If
`test-session` finds a cut function that the new cast calls, the plan stops
there.

## Decisions for the user

1. The encoding: B (convert, with a note) or A (the bytes, as gcc).
2. The exit code 134 for a trap in the load, which changes what a script
   that reads the code sees.
