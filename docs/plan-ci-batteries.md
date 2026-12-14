# Plan: the batteries in the CI

Status: reviewed on 2026-12-13 by four reviewers, who put their corrections in
the text. Approved by the user on the same day, and implemented on 2026-12-14
in the commits after `195c8da`. `NOTES.md` §83 has the measured times, which are
longer than the estimates below.

The CI runs none of the batteries that need the engine. `ci.yaml` runs clippy
and the tests of the loader, and `release.yaml` builds its own `sc.wasm` and
runs two small programs on it. So a push that passes says nothing about the
compiler, and the `sc.wasm` that a student gets is not the one that the
developer tested (finding 39 of the review of 2026-11-07). This plan runs on
GitHub's runners what `AGENTS.md` asks before a change is done, and lets a
release out only after the batteries pass on the `sc.wasm` that it ships.

Out of the plan: `learn` and `learn-session`, which rewrite the lists of the
cuts and are not tests, and `dist-windows`, because the release builds the
Windows binaries. `ci.yaml` already runs `check` and `test-loader`.

## 1. What there is

- `llvm.yaml` builds the LLVM and keeps it in two caches, 323 MB together, by
  a key of what it comes from. A build took 53 minutes on 2026-12-13. A run
  with the caches took 36 seconds. It runs when the pin changes, and every
  week, because GitHub drops a cache that nobody used for 7 days.
- The job `engine` of `release.yaml` made `sc.wasm` from those caches in 5
  minutes and 23 seconds (run 42280578981).
- The repository is public, so the standard runners cost nothing. A Linux one
  has 4 processors, 16 GB of memory and 14 GB of disk, and a job may take 6
  hours. The folders that `corpus` needs take about 9 GB on the developer's
  machine.

## 2. How long the batteries take

Samples on the developer's machine, held to 4 processors (`taskset -c 0-3`,
`JOBS=4`) while other work ran on it, and multiplied up to the whole battery.
A runner may be slower. The first run in the CI gives the real numbers.

| Battery | Sample | Sample's time | Whole, estimated |
|---|---|---|---|
| `test` | 442 of 17,715 results | 25 s | 16 min |
| `test-session` | 298 of 11,928 results | 83 s | 55 min, and `mem-` |
| `test-split` | 97 of 1,947 programs | 15 s | 5 min |
| `test-stmts` | 98 of 1,947 programs | 63 s | 21 min |
| `test-split-node` | 49 of 1,947 programs | 5 s | 3 min |
| `test-split-node-rs` | 49 of 1,947 programs | 7 s | 5 min |

`test` and `test-session` compare with a base, which the uncut engine makes
with the same script. The base of `test` costs about as much as its battery,
and the one of `test-session` about half. A cache of the bases would save
little, because `sc-full.wasm` links the Rust of `src/` and `wasm/`, and almost
every push changes it.

## 3. The workflow

A new `engine.yaml` holds the jobs. `release.yaml` calls it in place of its
own `llvm` and `engine` jobs, as it calls `llvm.yaml` today. The first job
calls `llvm.yaml`. The others run in parallel after it, and each one restores
the LLVM, installs the tools and calls `make`, as the developer does:

| Job | What it calls |
|---|---|
| `engine` | `make sc-deps`, uploaded as today, and `make checkinv` |
| `quick` | `test-proto`, `test-checks`, `test-student`, `test-student-node-rs`, `test-stop-node-rs`, `test-ctrl-c` |
| `corpus` | `test` |
| `stmts` | `test-stmts` |
| `split` | `test-split`, `test-split-node`, `test-split-node-rs` |
| `session`, 4 parts | `test-session` with `SHARD` |

No job takes a file from another one, so each builds its own `sc.wasm`, and its
own base where the battery needs one. This repeats about 10 minutes of build
and 16 of the base, which costs nothing on a public repository and does not
make the run longer, because a shared build would come before the batteries
anyway.

A last job, `same`, checks that every job tested the `sc.wasm` that `engine`
uploaded. Each job gives the sha256 of its own as an output. Each part of a
matrix needs an output with its own name, because the last part would replace
a shared one. GitHub skips a job when it skipped one that the job needs, so
`same` has the condition `!cancelled() && !failure()`, and runs without the
jobs of `warn` too. It fails when a job that ran gave no sha256.

The sums should be equal, because the LLVM comes from one cache, and the
folder, the home and the umask are the same. All three change the bytes. On the
developer's machine `pack.py` and the last `wasm-ld` gave the same bytes with 1,
4 and 20 processors, and `wasm-opt` gave the bytes of `build/sc.wasm` again.
Nobody has built the objects of `engine/`, the sysroot and the Rust of `wasm/`
twice to compare them, nor compared two runners. `cmake`, `ninja` and the
libclang of `bindgen` come from the runner's image, which GitHub may update in
the middle of a run.
If the sums differ for another reason, the plan comes back to the user, and the
alternative is that the jobs take `sc.wasm` from `engine`.

The input `warn` adds `test-warn` and `test-session-warn`, this one in 4 parts
too, as more jobs of the same shape. A release turns it on, and so does a run
by hand after a change to `cuts/` or to the pin.

`checkinv` links the clang libraries of `build/native/lib`, which the cache
leaves out. The cache gets `build/native/lib/*.a`, `build/native/include` and
`build/native/tools/clang/include`, and not the whole folders, which have the
objects too. It grows by about 60 MB, and the change of its paths costs one new
build of the native tools.

Each job installs Rust 1.100.1 with the target wasm32-wasip1, apt's
`squashfs-tools`, and the versions of the developer's machine: wasmtime 48.0.0,
Node 24, binaryen 132 and wasm-tools 1.220.0. It also installs apt's `llvm` for
`llvm-strip`, which the x64 image lacks. `JOBS` is the number of processors,
because the scripts run 48 jobs by default and a program of `test-split` has a
limit of 20 seconds. The matrix has `fail-fast: false`, because a part that
fails would cancel the others. The batteries have a `timeout-minutes` of 150,
and the longest one took 88. `engine.yaml` asks only for `contents: read`, because `release.yaml`
gives its jobs the right to write.

With the estimates above a run takes about 50 minutes: 10 for the build, a
guess from the 5 that `sc-deps` takes, 16 for the base and about 21 for
`test-stmts` or a part of `test-session`.

The jobs share one composite action, `.github/actions/battery`, which restores
the LLVM, installs the tools, calls `make -k`, gives the sha256 and uploads the
results that differ. All the batteries are one matrix.

## 4. `SHARD` in `session.py`

`SHARD=1/4` keeps one of every four names, after `ONLY` and `SLICES`. The
base of a part has only the names of the part, and the comparison does too. A
part also writes its `summary.json`, which `ONLY` does not. The check of
`seq-` against `expected.txt` needs all of `seq-`, so it goes whole to the
first part, and the other parts skip the check. `mem-c` and `mem-cxx` are the
first two names of the list, so they go to different parts. The count goes
over the sources, because the list of `crash-` comes from the base, and each
part has its own.

`make` passes `SHARD` from the environment to the rule of the base and to the
battery. The base of a part has a folder of its own in `build/res`, because a
whole run over it would compare only a quarter of the names. `session.py` also
fails on a result that the base does not have.

## 5. When it runs

On a push to `main` that changes `engine/`, `rt/`, `cuts/`, `llvm/`, `src/`,
`wasm/`, `tests/`, `test/`, `scripts/`, `.cargo/`, the `Makefile`, the `Cargo`
files, `build.rs`, `rust-toolchain.toml` or the workflow, by hand, and in a
release. A new push cancels the run of the one before. A run by hand and a
release go in a `concurrency` group of their own, named by `github.run_id`,
because in a called workflow `github.workflow` and `github.event_name` are the
caller's, and the push of a tag is a push too.

A change of the pin also starts `llvm.yaml`, as today, and then the two runs
build the LLVM at the same time. This costs nothing, and the run of `llvm.yaml`
fills the cache even when a new push cancels the other one.

A push that changes only `docs/` runs nothing, and it does not cancel a run. A
failure shows up after the commit is on `main`, because the project has no
pull requests. The fix is another commit. When a failure comes from a slow
runner, "Re-run failed jobs" repeats the jobs that failed and those that need
them. No script tries again by itself, because that would hide a real failure
that comes and goes.

## 6. The release

`build` needs `engine.yaml`, so nothing is published if a battery fails. The
targets embed the `sc.wasm` of that same run, which closes finding 39.

The batteries of `engine.yaml` run on the `sc` of the `release` profile for
linux-gnu. A student gets the `dist` profile, with LTO and `panic=abort`, on
musl, Windows or macOS. So a new job `dist` runs the batteries of `test-dist`
on the binary of the x86_64 musl archive, and `publish` needs it. For this, a
variable gives `test-dist` a binary that is already built, and takes `dist` out
of what the rule needs. The job restores the LLVM and installs the tools as the
others do, because it makes its own bases. It is again a matrix of 4 parts.
`SHARD` divides only `session.py`, so each part runs `split.py`, `student.py`
and `checks.py` whole. The other five targets have the same
`sc.wasm`, and only the two small programs run on them.

`publish` takes every artifact whose name matches `*-*-*`. It has to name the
archives by their targets, so that nothing of `engine.yaml` goes to the
release.

A release took 30 minutes (run 42280578981). It takes about 1 hour and 40
minutes more, by the same estimates: 45 for the batteries and 55 for `dist`,
which starts after the slowest target. The time of `student.py` and `checks.py`
was not measured.

## 7. What a run uploads when it fails

Each job prints the names that differ, as the scripts do, and uploads the
results of those names from both sides.

## 8. Steps

Each step is a commit.

1. `SHARD` in `session.py`.
2. `engine.yaml`, with the run by hand and on a push, and the comment of
   `ci.yaml` that says where the batteries run.
3. `release.yaml` calls `engine.yaml`.
4. The clang libraries in the cache of `llvm.yaml`, and `checkinv`. It comes
   after step 3, because every job that restores the cache has to name the same
   paths.
5. The input `warn`.
6. The variable of `test-dist` in the Makefile, with `SHARD`.
7. The job `dist` of `release.yaml`.
8. `AGENTS.md`, `README.md` and `NOTES.md`: what the CI runs, with the
   measured times.

GitHub runs a workflow by hand only when its file is on the default branch, and
a workflow is tested only by running it. The user chose to push the steps to
`main` as they are ready, with no test branch. `engine.yaml` goes first, and
its push tests the paths of section 5. A fix of a step is another commit. The
steps of the release are tested with runs of `release.yaml` by hand, which
publish nothing.

## 9. Decisions

1. Decided on 2026-12-13: it runs on every push to `main` that touches the paths
   of section 5.
2. Decided on 2026-12-13: a change to the engine or the cuts is done, in the
   terms of `AGENTS.md`, when the quick tests and those that cover the change
   pass on the developer's machine. The long batteries run in the CI after the
   push, and a failure there is fixed in another commit. `main` can be red for
   about an hour. The rule changes in step 8, when the CI runs the batteries.
3. Decided on 2026-12-13: the steps go straight to `main`, and not through a
   test branch. `main` can be red while the workflows are being fixed.
