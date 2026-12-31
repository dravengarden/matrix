# The sandbox for the read programs of agents, as in flake.nix at 530e337180:
# bubblewrap, workerd, esbuild and the static supervisor. The resident's file
# program finds them beside itself.
{ pkgs, runCommand, bubblewrap, esbuild }:
let
  inherit (pkgs) lib;
  next = pkgs.callPackage ../. { rustPlatform = pkgs.rustPlatform; };
  # The service wraps workerd to set a trust bundle. A program has no network.
  workerd = next.workerd.overrideAttrs { postFixup = ""; };
  # A caller with plain nixpkgs gets the overlay of the root lock file.
  overlay = (builtins.fromJSON (builtins.readFile ../../flake.lock)).nodes.rust-overlay.locked;
  rustPkgs = if pkgs ? rust-bin then pkgs else pkgs.extend (import (builtins.fetchTree overlay));
  rust = (rustPkgs.rust-bin.fromRustupToolchainFile ../../rust-toolchain.toml).override {
    targets = [ "x86_64-unknown-linux-musl" ];
  };
  supervisor = (pkgs.makeRustPlatform { cargo = rust; rustc = rust; }).buildRustPackage {
    pname = "matrix-program-supervisor";
    version = "0.1.0";
    # As in next/default.nix: the configuration framework is shared with the old system.
    src = lib.cleanSourceWith {
      name = "source";
      src = ../..;
      filter = path: _:
        let
          inside = lib.removePrefix "${toString ../..}/" path;
          parts = lib.splitString "/" inside;
        in (builtins.elem inside [ "next" "components" "components/config" ]
            || lib.hasPrefix "components/config/" inside
            || (builtins.head parts == "next"
              && builtins.elem (builtins.elemAt parts 1) [ "Cargo.toml" "Cargo.lock" "contract" "crates" ]))
          && !(builtins.elem (baseNameOf path) [ "target" "node_modules" ]);
    };
    sourceRoot = "source/next";
    cargoLock = { lockFile = ../Cargo.lock; allowBuiltinFetchGit = true; };
    # Build scripts run against the native toolchain; only this program is
    # a self-contained ELF.
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS = "-C linker=rust-lld -C link-self-contained=yes";
    buildPhase = ''
      runHook preBuild
      cargo build --locked --offline --release --target x86_64-unknown-linux-musl \
        -p program-runner --bin matrix-sandbox-supervisor
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      bin=target/x86_64-unknown-linux-musl/release/matrix-sandbox-supervisor
      if readelf -l "$bin" | grep -q INTERP; then
        echo "The sandbox supervisor must be self-contained" >&2
        exit 1
      fi
      install -Dm755 "$bin" "$out/bin/matrix-sandbox-supervisor"
      runHook postInstall
    '';
    doCheck = false;
  };
in runCommand "matrix-program-sandbox" { } ''
  mkdir -p "$out/bin"
  ln -s ${workerd}/bin/workerd "$out/bin/matrix-program-workerd"
  ln -s ${esbuild}/bin/esbuild "$out/bin/matrix-program-esbuild"
  ln -s ${bubblewrap}/bin/bwrap "$out/bin/matrix-program-bwrap"
  ln -s ${supervisor}/bin/matrix-sandbox-supervisor "$out/bin/matrix-program-supervisor"
''
