{
  description = "sc: the tools of the build, and the LLVM pin as packages";

  # The stable release, locked by flake.lock. Its binaryen must know exnref
  # (132 or newer).
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { self, nixpkgs }:
    let
      # wasi-sdk's archive in the Makefile is this system's
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      llvm = pkgs.callPackage ./nix/llvm.nix { };
    in
    {
      packages.${system} = {
        inherit (llvm) wasi-sdk llvm-src llvm-native llvm-wasm;
      };

      # What make and the batteries call, but Rust, which is rustup's: the
      # crates need the std of wasm32-wasip1, which nixpkgs does not have
      devShells.${system}.default = pkgs.mkShell.override { stdenv = llvm.stdenv; } {
        packages = [
          llvm.lld
          llvm.llvm
          (pkgs.rustPlatform.bindgenHook.override { clang = llvm.stdenv.cc; })
        ]
        ++ (with pkgs; [
          binaryen
          cmake
          curl
          git
          ninja
          nodejs_24
          python3
          rustup
          squashfsTools
          wasm-tools
          wasmtime
        ]);
        hardeningDisable = [ "all" ];
        # mksquashfs refuses it beside scripts/pack.py's own times
        shellHook = "unset SOURCE_DATE_EPOCH";
      };
    };
}
