# Supply the pinned Rust platform from the build environment.
# `claudeOpen` builds the reviewed release for the end of the handover.
{ claudeOpen ? false, releaseLayer ? false, rustPlatform, lib, stdenv, fetchurl, autoPatchelfHook, makeWrapper, makeBinaryWrapper, cacert, util-linux, bash, openssh, procps, gitMinimal, nodejs, openssl }:
let
  caFile = "${cacert}/etc/ssl/certs/ca-bundle.crt";
  # Copied from flake.nix at 68e580ad7ad79c634f211474a3e522253b27a265.
  workerd = stdenv.mkDerivation rec {
    pname = "workerd";
    version = "1.20261217.1";
    src = fetchurl {
      url = "https://registry.npmjs.org/@cloudflare/workerd-linux-64/-/workerd-linux-64-${version}.tgz";
      hash = "sha256-3BQeGwVIF41+T90Bg517URRlADPcYGRsq7FFk7ZEUh8=";
    };
    nativeBuildInputs = [ autoPatchelfHook makeBinaryWrapper ];
    # The launcher clears its environment before exec. Set the trust bundle
    # at the executable, for both package checks and installed workers.
    postFixup = ''
      wrapProgram "$out/bin/workerd" --set SSL_CERT_FILE "${caFile}"
    '';
    buildInputs = [ stdenv.cc.cc.lib ];
    sourceRoot = "package";
    installPhase = "install -Dm755 bin/workerd $out/bin/workerd";
  };
  serviceTools = [ workerd util-linux bash openssh ];
  gate = lib.optionals claudeOpen [ "--features" "service/claude-open,machine-fake/claude-open" ];

  # Keep the release graph (including features and the shared config crate)
  # without making any Rust source text an input to the dependency build.
  roots = [ ./contract ./crates ../components/config ];
  manifests = lib.fileset.unions ([ ./Cargo.toml ./Cargo.lock ] ++
    map (lib.fileset.fileFilter (f: f.name == "Cargo.toml")) roots);
  targets = builtins.filter (path: builtins.elem (baseNameOf path) [ "lib.rs" "main.rs" ]
    || baseNameOf (dirOf path) == "bin")
    (lib.concatMap (root: lib.fileset.toList (lib.fileset.fileFilter (f: f.hasExt "rs") root)) roots);
  localPackages = builtins.filter (p: !(p ? source)) (builtins.fromTOML (builtins.readFile ./Cargo.lock)).package;
  build = args:
    let
      workspace = rustPlatform.buildRustPackage args;
      layer = workspace.overrideAttrs (old: {
        pname = "next-release-dependencies";
        src = lib.fileset.toSource { root = ../.; fileset = manifests; };
        doCheck = false;
        preBuild = old.preBuild + "\nchmod u+w ../components/config\n" + lib.concatMapStrings (path:
          let file = lib.escapeShellArg ("../" + lib.path.removePrefix ../. path); in ''
          mkdir -p "$(dirname ${file})"
          # Not public: a crate of macros may export nothing else.
          echo '#![allow(dead_code)] fn main() {}' > ${file}
        '') targets;
        installPhase = ''
          # No path package, including one outside the workspace, may survive.
          cargo clean --offline --locked --profile release --target ${stdenv.hostPlatform.rust.rustcTarget} \
            ${lib.concatMapStringsSep " " (p: "-p " + lib.escapeShellArg p.name) localPackages}
          mv target "$out"
        '';
        postInstall = "";
        dontFixup = true;
      });
    in
    if releaseLayer then workspace.overrideAttrs (old: {
      preBuild = old.preBuild + "\n" + ''
        cp -R ${layer} target
        chmod -R u+w target
        # Nix normalizes store mtimes. Only immutable external artifacts are here.
        touch "$TMPDIR/stamp"
        find target -exec touch -h -r "$TMPDIR/stamp" {} +
      '';
    }) else workspace;
in
build {
  pname = "next-workspace";
  version = "0.1.0";
  src = lib.cleanSourceWith {
    name = "source";
    # The configuration framework is the one crate shared with the old system.
    src = ../.;
    # The installer consumes the staged Pack and page separately. Keep
    # fixtures and both host and plugin policies here because native tests read them.
    filter = path: _:
      let
        inside = lib.removePrefix "${toString ../.}/" path;
        parts = lib.splitString "/" inside;
      in (builtins.elem inside [ "next" "components" "components/config" ]
          || lib.hasPrefix "components/config/" inside
          || (builtins.head parts == "next" && builtins.elem (builtins.elemAt parts 1)
            [ "Cargo.toml" "Cargo.lock" "contract" "crates" "fixtures" "host" "plugins" ]))
        && !(builtins.elem (baseNameOf path) [ "target" "node_modules" ]);
  };
  sourceRoot = "source/next";
  passthru = { inherit workerd; };
  nativeBuildInputs = [ makeWrapper ];
  # The file program is tested against real repositories.
  nativeCheckInputs = serviceTools ++ [ procps gitMinimal nodejs openssl ];
  # Use the same bundled SQLite and zstd as workspace tests. The Cargo
  # setup hook requests system libraries after the initial environment.
  preBuild = "unset LIBSQLITE3_SYS_USE_PKG_CONFIG ZSTD_SYS_USE_PKG_CONFIG";
  preCheck = ''export SSL_CERT_FILE="${caFile}"'';
  # The same as every build in this workspace: the source above has no `.cargo`.
  env = { inherit ((fromTOML (builtins.readFile ./.cargo/config.toml)).env) LIBSQLITE3_FLAGS; };
  # One dependency is a pinned private repository, fetched as the caller.
  cargoLock = { lockFile = ./Cargo.lock; allowBuiltinFetchGit = true; };
  postInstall = ''
    install -Dm644 contract/descriptor.json "$out/share/actor-contract/descriptor.json"
    mkdir -p "$out/share/matrix-next"
    echo automation-owner-v1 > "$out/share/matrix-next/automation-reader"
    wrapProgram "$out/bin/service" --prefix PATH : "${lib.makeBinPath serviceTools}"
  '';
  cargoBuildFlags = [ "--workspace" "--locked" ] ++ gate;
  cargoTestFlags = [ "--workspace" ] ++ gate;
}
