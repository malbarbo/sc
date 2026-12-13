# The LLVM pin built twice, as in the Makefile: the native tools, then the
# wasm libraries. The commit, the options and the rules are the Makefile's
# own text, so that they are written once. Only that text and llvm/ are
# inputs, and a change elsewhere in the Makefile does not rebuild LLVM.
{
  lib,
  llvmPackages_19,
  autoPatchelfHook,
  cmake,
  gitMinimal,
  fetchgit,
  fetchurl,
  ninja,
  python3,
  stdenvNoCC,
}:
let
  llvmPackages = llvmPackages_19;
  inherit (llvmPackages) stdenv;
  lld = llvmPackages.bintools;

  makefile = builtins.readFile ../Makefile;
  # the text after the first mark, which the Makefile must have
  after =
    mark: text:
    let
      parts = lib.splitString mark text;
    in
    if lib.length parts > 1 then
      lib.concatStringsSep mark (lib.tail parts)
    else
      throw "nix/llvm.nix: the Makefile has no `${mark}`";
  # the Makefile's text from one mark up to the next
  between =
    from: to:
    let
      rest = after from makefile;
    in
    builtins.seq (after to rest) (from + lib.head (lib.splitString to rest));
  # NAME := value, with its continuation lines
  variable =
    name:
    lib.head (
      lib.splitString "\n" (
        lib.replaceStrings [ "\\\n" ] [ " " ] (after "\n${name} := " makefile)
      )
    );
  words = s: lib.filter (w: w != "") (lib.splitString " " s);

  rules = builtins.toFile "llvm.mk" (
    "SHELL := bash\n"
    + between "B := build\n" "WASI_SDK_URL"
    + between "LLVM_OPTS := " "# the Rust crate"
    + between "$(B)/native/bin/wasm-ld:" "# what the LLVM build comes from"
  );
  patches = map (p: ../llvm + "/${p}") (
    map (w: baseNameOf w) (
      lib.filter (lib.hasSuffix ".patch") (
        words (
          lib.replaceStrings [ "\\\n" "\n" "\t" ] [ " " " " " " ] (
            between "&& git apply " "\n\n"
          )
        )
      )
    )
  );

  # the place of the repository in the sandbox, which scripts/nix-llvm.sh
  # replaces in build.ninja. Without the sandbox, the build stops
  root = "/build/sc";

  wasi-sdk = stdenvNoCC.mkDerivation {
    name = "wasi-sdk-29.0";
    src = fetchurl {
      url = variable "WASI_SDK_URL";
      hash = "sha256-h9HRooedE5zcYkuWjvrT1Kl7gHjN/5XmOsiOyv0aAXE=";
    };
    nativeBuildInputs = [ autoPatchelfHook ];
    buildInputs = [ stdenv.cc.cc.lib ];
    dontConfigure = true;
    dontBuild = true;
    dontStrip = true;
    installPhase = "cp -a . $out";
  };

  # Nix finds a fixed output by its name and its hash alone. With the commit
  # and the paths in the name, a new pin with the old hash is an error, and
  # not the old sources
  llvm-src = fetchgit {
    name = "llvm-src-${builtins.substring 0 12 (builtins.hashString "sha256" (variable "LLVM_COMMIT" + variable "LLVM_PATHS"))}";
    url = variable "LLVM_REPO";
    rev = variable "LLVM_COMMIT";
    sparseCheckout = words (variable "LLVM_PATHS");
    # most of the tree, which the build does not read
    postFetch = "rm -rf $out/{llvm,clang,lld}/test";
    hash = "sha256-/6c9ZkWALY4brPS3bgMPUbx6JJ7Xo7essHGNyokuzQs=";
  };

  build =
    args:
    stdenv.mkDerivation (
      {
        dontUnpack = true;
        nativeBuildInputs = [
          cmake
          gitMinimal
          lld
          ninja
          python3
        ];
        requiredSystemFeatures = [ "big-parallel" ];
        hardeningDisable = [ "all" ];
        dontUseCmakeConfigure = true;
        dontUseNinjaBuild = true;
        dontUseNinjaInstall = true;
        dontFixup = true;
        inherit patches;
        configurePhase = ''
          if [ "$NIX_BUILD_TOP" != ${dirOf root} ]; then
            echo "sc: the LLVM build needs Nix's sandbox (sandbox = true)" >&2
            exit 1
          fi
          mkdir -p ${root}/build ${root}/llvm
          cd ${root}
          cp -r --no-preserve=mode ${llvm-src} build/src
          (cd build/src && git apply $patches)
          cp ${rules} Makefile
          cp ${../llvm/toolchain.cmake.in} llvm/toolchain.cmake.in
          # ninja takes its jobs from make's jobserver
          export MAKEFLAGS=-j$NIX_BUILD_CORES NINJA_STATUS='[%f/%t %es] '
        '';
        patchPhase = "true";
      }
      // args
    );

  llvm-native = build {
    name = "sc-llvm-native";
    buildPhase = "make build/native/bin/wasm-ld";
    # the tools that the Makefile uses, and what test/checkinv.cpp links
    installPhase = ''
      mkdir -p $out/bin $out/lib $out/tools/clang
      cd build/native
      cp -a bin/{clang,clang++,clang-[0-9]*,lld,wasm-ld,ld.lld,llvm-tblgen,clang-tblgen,llvm-min-tblgen} $out/bin/
      cp -a lib/clang lib/*.a $out/lib/
      cp -a include $out/
      cp -a tools/clang/include $out/tools/clang/
    '';
  };

  llvm-wasm = build {
    name = "sc-llvm-wasm";
    buildPhase = ''
      ln -s ${wasi-sdk} build/wasi-sdk-29.0-x86_64-linux
      ln -s ${llvm-native} build/native
      make llvm
    '';
    # without the precompiled headers, which hold absolute paths, and the
    # logs, which hold times; and without the programs of CMake's checks of
    # the compiler, which hold the name of a temporary directory
    installPhase = ''
      find build/wasm \( -name '*.pch' -o -name '.ninja_*' -o -name CMakeConfigureLog.yaml \
        -o -name 'CMakeDetermineCompilerABI_*.bin' \) -delete
      cp -a build/wasm $out
    '';
  };
in
{
  inherit
    stdenv
    lld
    wasi-sdk
    llvm-src
    llvm-native
    llvm-wasm
    ;
  inherit (llvmPackages) llvm;
}
