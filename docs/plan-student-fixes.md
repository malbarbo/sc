# Plan: eight fixes to what the student sees

Status: reviewed on 2026-12-13 by three reviewers, who put their corrections
in the text. It waits for the user's approval.

Findings 11, 12, 13, 14, 16, 19, 20 and 21 of the review of 2026-11-07. They
are one batch because a student can meet most of them, and because two of
them change `rt/` and one changes `engine/`, so one round of the batteries
covers them all. All but finding 11 were reproduced on `e9338f6` with
`build/cargo/release/sc`. Finding 11 is in the code, but no input shows it
(section 5). Each one becomes one commit.

Out of the batch: the other findings from 10 to 38, and the encoding of the
files that a program opens or includes.

## 1. A file that is not UTF-8 (finding 12)

Today `source` (`src/repl.rs`) uses `read_to_string`. A file with `// função`
saved in Windows-1252 gives `sc: l1.c: stream did not contain valid UTF-8`
and exit 1, in `sc FILE`, `sc check` and `sc repl FILE`. gcc compiles it
without a word, and clang warns only about string and character literals.

Two ways to accept it:

- **A. Give the bytes to clang.** This is what the review proposes. The
  output of `printf("ação")` is then in Windows-1252. A UTF-8 terminal shows
  a wrong character. On a Windows console whose code page is not UTF-8, the
  standard library of Rust refuses a write that is not UTF-8
  (`library/std/src/sys/stdio/windows.rs`), so the text would be lost.
  wasmtime-wasi writes the program's output through that library, and `sc`
  never sets the code page. A small Rust program on Wine's console got that
  error at code page 850 and replacement characters at 65001. No run on a
  real Windows was made. Each literal also gets a warning, and `'ç'`
  compiles with one.
- **B. Convert the file to UTF-8.** The program then behaves as if the
  student had saved the file in UTF-8, the encoding that sc and the page
  already use. `sizeof "ação"` is 7, where gcc gives 5 for the same file, and
  `'ç'` is an error, as in any UTF-8 file.

The plan takes B. `source` reads bytes and drops the three bytes of a UTF-8
BOM first. The BOM of a file that also has invalid bytes would otherwise
become `ï»¿`, which clang refuses. If the rest is valid UTF-8, nothing
changes. If not, `source` decodes the invalid bytes as Windows-1252, which is
Latin-1 except for 0x80 to 0x9F, and writes one line on stderr:

    sc: prog.c: not in UTF-8, read as Windows-1252

Only the invalid bytes go through the table (`utf8_chunks` of the standard
library finds them). A file that mixes the two encodings, or a UTF-8 file cut
in the middle of a character, keeps its good accents. If the whole file went
through the table, the `ação` of such a file would print as `aÃ§Ã£o`. The
cost is a pair of Windows-1252 characters that is also valid UTF-8, such as
`É` before a closing curly quote, which becomes one wrong character.

`source` writes the note, so `run`, `check`, `repl FILE` and `sc` inside
`sc.wasm` all show it, before any diagnostic. The exit code does not change.
`repl_new` gets its text from the page and does not call `source`. The column
of a diagnostic counts bytes of the converted text, as in any UTF-8 file, and
the caret stays in the right place. A file in code page 850 is read as
Windows-1252 too, so its accents come out wrong, because nothing in the bytes
tells the two apart.

The decoding is a table of 32 characters and needs no dependency. The five
bytes that Windows-1252 does not define become the control character of the
same number, as browsers do.

A file in UTF-16, which Windows tools can write, must not go through that
table. `source` knows it by the BOM (`FF FE` or `FE FF`) or, without a BOM, by
a zero in one of the first two bytes. It makes this check before the one of
UTF-8, because UTF-16 text in plain ASCII is also valid UTF-8, and today it
gives 90 lines of diagnostics. The file is refused, with a message that says
what to do:

    sc: prog.c: the file is in UTF-16, save it in UTF-8

Any other file that is not valid UTF-8 and has a zero byte is a binary, such
as an executable. Today `sc` refuses it in one line. After the conversion,
`/bin/true` gave 457 lines, 1 MB, of diagnostics. It stays refused:

    sc: prog.c: not a text file

Tests: unit tests in `src/repl.rs` of a function that takes the bytes, so that
they need no files. They cover pure Windows-1252, 0x80 to 0x9F, a BOM with
invalid bytes, a mixed file, a cut character, UTF-16 with and without a BOM,
and a binary. `latin1.c` in `test/checks` has an accent in a comment and one
in a literal that it prints.

## 2. The exit code of a trap while the file loads (finding 14)

Today a global constructor that traps ends `sc FILE` with 1, the code of a
compile error. The same code in `main` ends with 134. It happens in C too,
with `__attribute__((constructor))`.

`Repl::cell` answers `Outcome::Error` both when the compiler refuses the cell
and when its code stops. `Outcome` gets a fourth variant, `Refused`, for the
cell that did not compile, and `Error` stays for the code's. The two early
returns of `cell` answer `Refused`. `run` maps `Refused` to 1 and `Error` to
134, for the load as for `main`. Three more places match on `Outcome` and
need the new arm: `Shell::run` (`src/shell.rs`), `repl` (`src/bin/sc/main.rs`)
and `repl_new` (`wasm/lib.rs`). They treat the two failures alike, so
`sc repl FILE`, the cells and the page do not change.

What each failure gives:

- 1, as today: an error of the compiler, a compiler that crashes or takes too
  much memory, and an undefined symbol, which wasm-ld refuses before the load.
- 134, where it was 1: any trap in a constructor, an uncaught exception, a
  stack overflow and a report of ASan or UBSan. A load that fails without a
  trap (`Error::Fail`, such as no memory for the module) also gives 134, as
  it does in `main` and in `scload`. So does a Stop of the host in
  `sc.wasm`, which already gives 134 in `main`.
- No change: an `exit` in a constructor keeps its code, and a leak at
  `strict` still makes a 0 a 1. A trap in a destructor already gives 134.

After a trap in the load, neither `main` nor the destructors run, as today.

Tests, in `test/checks`: `load-trap.cpp`, with `std::vector<int> v(3);` and
`int x = v.at(5);` outside the functions, which stops at the three levels. A
null store does not stop at `off`. And `compile-error.c`, because no program
of the batteries checks the 1 of `sc FILE` for a compile error.

## 3. A read error of the REPL's input (finding 13)

Today `printf 'int x = 1;\n\351\n' | sc -q` prints `Error: stream did not
contain valid UTF-8` and exits 0. `sc` inside `sc.wasm` exits 1 for the same
input.

`ReplReader` remembers that it ended on an error, and `shell::run` returns 1
in that case. The code of an `exit` still wins, because an input that the
error cut off still runs.

The bytes of the REPL's input are not converted as those of a file are. The
REPL still ends at the first invalid line, and the lines after it do not run.

Test: `not-utf8.c.repl` in `test/checks`, with the two lines above. Without
the fix it exits 0 at the three levels. On `test/node/sc-rs` the exit code is
the same, but the message starts with `sc:` and not with `Error:`, so that
difference from `expected.txt` is expected there.

## 4. The colour of `::name` (finding 16)

`highlight` (`src/bin/sc/repl_reader.rs`) takes any input that starts with
`:` for a command. It will ask `sc::repl::split`, which already knows that
`::name` is code. `split` decides only whether the input is a command. The
positions stay those of `highlight`, because `split` trims the input and the
output must keep every space and line. While the student types, a lone `:`
has the colour of a command and loses it at the second `:`.

Test: a unit test of `highlight`, which `make test-proto` runs (`--bins`).
`repl_reader.rs` has no test module yet. The test covers `::f(1)`, the same
with spaces or a blank line before it, `:`, `:quit` and `:type ::x`. Only the
inputs that start with `::` change.

## 5. CRLF in `sc.wasm`'s REPL (finding 11)

`wasm/lib.rs` strips `\n` twice, where the second was meant to be `\r`. A
line that ends in CRLF keeps its `\r`, which goes to the compiler. The native
`sc` strips it at the end of the input. The fix changes one character.

No visible effect is known. About 35 inputs with CRLF gave the same output and
exit code on `test/node/sc-rs`, which has the bug, and on the native `sc`.
They include errors at the end of the input, open strings and comments, `\` at
the end of a line and a raw string over two lines. clang takes the `\r` as
part of the line's end.

No new test: a `crlf.c.repl` would pass without the fix, on both. The check of
the fix is `make test-student-node-rs` and a run of CRLF input on
`test/node/sc-rs`, whose output must stay the same.

## 6. A shown `nullptr_t` is not evaluated (finding 19)

Today the cell `(printf("hi\n"), nullptr)` in C, or `f()` with a
`std::nullptr_t f()` in C++, shows `nullptr` and runs nothing. `show`
(`engine/sc_session.cpp`) puts a literal 0 in the place of the expression.

`show` will cast a `nullptr_t` expression to `void *` first and then to
`long long`. C refuses the direct cast to `long long`, which `show` uses for
the other pointers. C and C++ both allow the cast to `void *`, and clang
evaluates its `nullptr_t` operand for the side effects. The literal 0 goes
away. The kind stays `SC_SHOW_NULLPTR`, and the cell still shows `nullptr`
with the type that it shows today.

Typing `(long long)(void *)E` by hand in today's `sc` confirmed it at the
three levels for a comma expression, a call, a variable, a volatile variable,
an assignment, a reference and a member of a temporary, whose destructor also
ran. The only new warning was `-Wold-style-cast` at `strict`, which clang
gives only to a cast that the student writes.

One case gets worse. A call of a `consteval` function that returns
`nullptr_t` shows `nullptr` today, and will say `undefined symbol: g()`. A
`consteval` function that returns `int` or `int *` already says that in a
cell of its own. That is a separate bug, and this plan does not fix it.

Test: `nullptr.c.repl` and `nullptr.cpp.repl` in `test/checks`. Each one
calls a function that prints a line and returns `nullptr_t`. The C++ one also
shows a member of a temporary whose destructor prints. Without the fix those
lines are missing at the three levels.

## 7. The name of an overflow at the end of a vector (finding 20)

Today, a read of `*v.end()` in a `vector<int>` with 3 elements and room for 4
says `heap-buffer-overflow: read of 4 bytes, 12 bytes into a block of 16
bytes`. With 5 elements and room for 8 it says `container-overflow`. The
shadow of the last granule holds only how many of its bytes are valid, and
`kind` (`rt/sc_asan.c`) reads the reason from the next granule, which is the
redzone of the block.

In `access_error`, after `block_near` finds the block, the kind `HEAP_RIGHT`
becomes `CONTAINER` if the first bad byte is before the end of the block
(`bad < user + blk->size`). A first bad byte at or past the end of the block
keeps its report, and so does a freed block. The change also covers the last
granule of a `std::deque` and the functions of libc that the runtime checks,
such as `memcpy`, `strlen` and `fgets`. A read that starts in the elements
and crosses the end of the block becomes `container-overflow` when the vector
has spare room, because its first bad byte is in that room.

Only the heap changes. A vector whose storage is in an array on the stack or
in a global, through `std::pmr` or an allocator of the student, keeps today's
reports. They are `stack-buffer-overflow`, `global-buffer-overflow` or
`invalid memory access`. libc++ does not annotate `std::string` in this
sysroot, so a string does not change either.

Test: `vector-end.cpp` in `test/checks`, with a loop up to `it <= v.end()`
over 3 elements that `push_back` added. At `off` the loop reads a value that
nothing set, so the program must not print that value or a sum with it. No
program that is in `test/checks` today changes its output.

## 8. `__asan_unpoison_memory_region` can shrink a granule (finding 21)

Unpoisoning 3 bytes of a block of 6 makes the bytes 3 to 5 invalid. The
function must keep the larger count, as compiler-rt does. The comparison has
to be signed (`int8_t`). A granule with no valid byte holds a value from 0x80
up, and an unsigned maximum would keep it poisoned. A granule of 0 stays 0.

The function must also return when the size is 0, as compiler-rt does. Today
an address in the middle of a granule and a size of 0 make the bytes before
that address valid, and a write past the end of a block of 14 bytes then goes
without a report.

`exec` (`src/repl.rs`) calls the function after a trap with an end that is
the stack pointer. The stack pointer is a multiple of 16, so that call only
clears whole granules and does not change.

The pack does not have `sanitizer/asan_interface.h`, so only a program that
declares the function by hand can meet this. It is in the batch because it is
a small change in a file that the batch already changes.

Test: `unpoison.c` in `test/checks`, whose call is under
`__has_feature(address_sanitizer)`, since `off` does not have the function.
It unpoisons 3 bytes of a block of 6 and writes the byte 5, which must work.
Then it calls the function with the size 0 and the address 7 bytes into the
block, and writes the byte 6, which must give `heap-buffer-overflow`. The
second write is also under the `#if`, because at `off` nothing catches it.

## Order and checks

The commits go in this order: the four of `src/` (1 to 4, where 2 also
changes one match in `wasm/lib.rs`), `wasm/` (5), `engine/` (6), `rt/` (7, 8),
and one for `NOTES.md`, with the encoding and the exit codes. Each commit brings its tests and the lines of
`test/checks/expected.txt`. In `docs/review-2026-11-07.md`, each fixed
finding then names its commit, as the ones before it do.

Before each commit that changes `expected.txt` (1 to 3 and 6 to 8):
`make test-checks`. Before each commit from 1 to 5, also `make check`, which runs clippy on `wasm/` too, and `make test-proto`.
After 3 and 4, which change the reader: `make test-ctrl-c`.

After all of them, once: `make test`, `make test-session`, `make test-split`,
`make test-stmts`, `make test-student` and `make test-student-node-rs`.
`test-split` and `test-stmts` are there because 6 changes the session.

Any change in `src/`, `wasm/`, `engine/` or `rt/` relinks `sc-full.wasm`, so
the next `make test` runs the base again, and the next `make test-session`
its own base. `rt/` is in that list because `libsc_rt.so` is in the pack that
`sc-full.wasm` embeds. Finding 25 does not see this path, and a change to
`rt/` does not leave an old base. These batteries run once, at the end,
because of their cost.

The base and the run then use the same new runtime, so `make test` cannot
show what 7 and 8 change. Before the first build, copy
`build/res/base/summary.json` out of `build/`. After `make test`, compare the
copy with the new base, with `diff` of `test/corpuslib.py`. Each result that
differs needs a reason.

`test/checks.py test/node/sc-rs` runs the new programs inside `sc.wasm`. It
has no option to choose programs, and 110 of its 171 runs differ from
`expected.txt` today, most of them because Node's frames have no source line
and the stacks of a block are missing. So run it before and after the batch,
compare the two outputs, and read the results of the new programs. Those of
`not-utf8.c.repl` start with `sc:` where the native ones start with `Error:`.

No LLVM is compiled, and `llvm/` and `cuts/` do not change. If the
new cast calls a cut function, the plan stops there. `test-checks` is the
battery that finds it, with the two `nullptr` files of 6. No cell of
`test/seq` shows a `nullptr_t`.

## Decisions for the user

1. The encoding: B (convert, with a note) or A (the bytes, as gcc). In B, the
   plan converts only the invalid bytes, which keeps the good accents of a
   mixed file. The other choice is to convert the whole file.
2. The exit code 134 for a trap in the load, which changes what a script
   that reads the code sees. Nothing in the repository reads the 1.
