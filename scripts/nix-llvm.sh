#!/usr/bin/env bash
# The LLVM of build/ from the flake's packages (nix/llvm.nix), in place of
# make's own build of it. It needs only Nix on x86_64 Linux. The arguments go
# to nix build: with --max-jobs 0 --builders 'ssh-ng://HOST x86_64-linux - 1
# 1 big-parallel', HOST compiles.
set -euo pipefail
cd "$(dirname "$0")/.."

nix() { command nix --extra-experimental-features 'nix-command flakes' "$@"; }
sdk=build/wasi-sdk-29.0-x86_64-linux
for d in $sdk build/native build/wasm; do
  if [ -e $d ] && [ ! -e build/nix ]; then
    echo "$d is not from nix: move it, and what make built from it, out of build/ first" >&2
    exit 1
  fi
done

old=$(readlink build/nix/wasm || true)
nix build --no-link "$@" .#wasi-sdk .#llvm-native .#llvm-wasm
mkdir -p build/nix
nix build --out-link build/nix/wasi-sdk "$@" .#wasi-sdk
nix build --out-link build/nix/wasm "$@" .#llvm-wasm
nix build --out-link build/native "$@" .#llvm-native

# make does not see that these come from another LLVM
if [ "$old" != "$(readlink build/nix/wasm)" ]; then
  rm -rf build/src build/runtimes build/sysroot build/engine build/trim
fi

rm -rf $sdk build/wasm
# a copy, not a link: the tests' sc.wasm reads clang's headers through a
# preopened /, where WASI follows no absolute link
cp -r "$(realpath build/nix/wasi-sdk)" $sdk
chmod -R u+w $sdk
cp -r --no-preserve=mode "$(realpath build/nix/wasm)" build/wasm
# the sandbox's paths become this repository's
grep -rlI /build/sc build/wasm --include='*.ninja' --include='cmake_pch.hxx*' \
  | xargs sed -i "s#/build/sc/#$PWD/#g"

# the one precompiled header that scripts/trim.py's commands use
nix develop -c make build/src/llvm/CMakeLists.txt
pch=lib/IR/CMakeFiles/LLVMCore.dir/cmake_pch.hxx.pch
nix develop -c bash -c "cd build/wasm && ninja -t commands $pch | tail -1 | bash"
