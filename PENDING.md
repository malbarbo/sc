# Open items

## Shorten the run of the batteries in the CI

A run of `engine.yaml` takes about an hour (`NOTES.md` §83). A review of the log
of run 49169350762 estimated that these changes bring it down to 25 or 30
minutes. None of them was tried.

- Each job builds the whole base of the corpus, which takes from 16 to 28
  minutes. `split.py` and `stmts.py` read only the `pic-` results, 11% of it,
  and a part of `test-session` reads about 20%. A part of
  `test-session-warn` builds `wev-base` too. The partial base needs a folder of
  its own, so that `make test` does not take it for the whole one.
- `sc` and `scload` come from two calls of cargo with different features, so
  wasmtime compiles twice. One call with `--bins` saves 2 to 3 minutes a job.
- A cache of the crates, by `Cargo.lock`, saves about 5 minutes a job.
- After these, `stmts` and `split` are the longest jobs. `stmts.py` can take
  `SHARD`, and the Node batteries of `split` can have a job of their own.

## `ONLY` with `make test` leaves a partial base

`ONLY=<name> make test` with an old base writes `build/res/base` with only those
names, and `make` then takes it as complete. The next `make test` compares only
those names and can pass. `CORPUS=small` does the same. `corpus.py` has to fail
on a result that the base does not have, as `session.py` does, and the rules of
the bases have to clear `ONLY`, `CORPUS` and `SLICES`. Until then, call
`test/corpus.py` directly to run a part.

## `learn-session` does not put back a cut object

Finding 23 of the review of 2026-11-07. `src/engine/guest.rs` prints `sc: cut
function called` only for the names that start with `__wrap_`. A call into an
object that `cuts/objects.txt` removes prints nothing, so
`scripts/learn_session.py` stops with `differ without a cut function`, and
someone has to find the object by hand. Only the developer's tools are affected.

## A fatal error leaves a temporary file

Finding 41 of the review of 2026-11-07. `llvm/wasi-host.patch` makes
`RemoveFileOnSignal` and `RunInterruptHandlers` do nothing, so `sc.wasm -cc1 -o
x.o` leaves `x-XXXXXXXX.o.tmp` after a fatal error of the backend. The session
writes to memory and is not affected. The fix changes the patch, which costs a
new build of the LLVM in the CI.
