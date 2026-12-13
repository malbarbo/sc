# Plan: the batteries in the CI

Status: draft.

The CI runs none of the batteries that need the engine. `ci.yaml` runs clippy
and the tests of the loader, and `release.yaml` builds its own `sc.wasm` and
runs two small programs on it. So a push that passes says nothing about the
compiler, and the `sc.wasm` that a student gets is not the one that the
developer tested (finding 39 of the review of 2026-11-07). This plan runs on
GitHub's runners what `AGENTS.md` asks before a change is done, and lets a
release out only after the batteries pass on the `sc.wasm` that it ships.

Out of the plan: `make checkinv`, whose clang libraries are not in the cache,
`test-warn`, `test-session-warn`, `learn` and `learn-session`, which belong to
a change of the cuts, and `test-dist`. They stay on the developer's machine.

## 1. What there is

- `llvm.yaml` builds the LLVM and keeps it in two caches, 323 MB together, by
  a key of what it comes from. A build took 53 minutes on 2026-12-13. A run
  with the caches took 36 seconds. It runs when the pin changes, and every
  week, because GitHub drops a cache that nobody used for 7 days.
- The job `engine` of `release.yaml` made `sc.wasm` from those caches in 5
  minutes and 23 seconds (run 42280578981).
- The repository is public, so the standard runners cost nothing. A Linux one
  has 4 processors and 16 GB of memory, and a job may take 6 hours.

## 2. How long the batteries take

Samples on the developer's machine, held to 4 processors (`taskset -c 0-3`,
`JOBS=4`) while other work ran on it, and multiplied up to the whole battery.
A runner may be slower. The first run in the CI gives the real numbers.

| Battery | Sample | Sample's time | Whole, estimated |
|---|---|---|---|
| `test` | 442 of 17,715 results | 25 s | 16 min |
| `test-session` | 298 of 11,928 results | 83 s | 55 min, and `mem-` |
| `test-split` | 97 of 1,947 programs | 15 s | 5 min |

`test` and `test-session` compare with a base, which the uncut engine makes
with the same script. A base costs about as much as its battery.

## 3. The workflow

A new `engine.yaml` holds the jobs. `release.yaml` calls it in place of its
own `llvm` and `engine` jobs, as it calls `llvm.yaml` today.

1. `llvm` calls `llvm.yaml`.
2. `engine` restores the LLVM and builds `sc.wasm`, `sc-full.wasm`, `sc`,
   `scload`, `sc-full.cwasm` and the sysroot. It uploads `sc-deps`, as today,
   and a tar file with what the batteries read. The tar keeps the executable
   bit, which `upload-artifact` drops.
3. `quick` runs `test-proto`, `test-checks`, `test-student`,
   `test-student-node-rs` and `test-stop-node-rs`.
4. `corpus` makes the base and runs `test` against it. It uploads the base.
5. `cells` needs the base. It runs `test-split`, `test-stmts` and
   `test-split-node-rs`.
6. `session` needs the base. It is a matrix of 4 parts. Each part runs
   `session.py` on the uncut engine and then on `sc`, over a quarter of the
   names, and compares the two.

The jobs from 3 on run the scripts of `test/` with the arguments that the
Makefile gives them. `make` would build everything again there, because the
objects and the LLVM of its rules are not in those jobs.

Each job installs the versions of the developer's machine: wasmtime 48.0.0,
Node 24, binaryen 132 and wasm-tools 1.220.0. `JOBS` is the number of
processors, because the scripts run 48 jobs by default and a program of
`test-split` has a limit of 20 seconds.

With the estimates above a run takes about 1 hour and 20 minutes: 10 minutes
for `engine`, 35 for `corpus` and 30 for `session`.

## 4. `SHARD` in `session.py`

`SHARD=1/4` keeps one of every four names, after `ONLY` and `SLICES`. The
base of a part has only the names of the part, and the comparison does too. A
part also writes its `summary.json`, which `ONLY` does not. The check of
`seq-` against `expected.txt` needs all of `seq-`, so it goes whole to the
first part.

## 5. When it runs

On a push to `main` that changes `engine/`, `rt/`, `cuts/`, `llvm/`, `src/`,
`wasm/`, `tests/`, `test/`, `scripts/`, the `Makefile`, the `Cargo` files,
`build.rs`, `rust-toolchain.toml` or the workflow, by hand, and in a release. A
new push cancels the run of the one before, except in a release.

A failure shows up after the commit is on `main`, because the project has no
pull requests. The fix is another commit.

## 6. The release

`build` needs `engine.yaml`, so nothing is published if a battery fails. The
targets embed the `sc.wasm` of that same run, which closes finding 39. A
release takes about 1 hour more than today.

## 7. What a run uploads when it fails

Each job prints the names that differ, as the scripts do, and uploads the
results of those names from both sides.

## 8. Steps

Each step is a commit.

1. `SHARD` in `session.py`.
2. `engine.yaml`, with the run by hand and on a push.
3. `release.yaml` calls `engine.yaml`.
4. `AGENTS.md`, `README.md` and `NOTES.md`: what the CI runs, with the
   measured times.

Step 2 is tested on a branch that the user lets me push, until every job
passes. Step 3 is tested by a run by hand of `release.yaml`, which publishes
nothing.

## 9. Open decisions

1. Run on every push to `main` that touches the paths of section 5, or only
   once a day and before a release. The plan proposes every push.
2. Whether a change is done, in the terms of `AGENTS.md`, when the quick tests
   pass on the developer's machine and the long ones in the CI. The plan
   proposes so.
