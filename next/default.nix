# Supply the pinned Rust platform from the build environment.
# `claudeOpen` builds the reviewed release for the end of the handover.
{ claudeOpen ? false, rustPlatform, lib, stdenv, fetchurl, autoPatchelfHook, makeWrapper, makeBinaryWrapper, cacert, util-linux, bash, openssh, procps, gitMinimal }:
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
in
rustPlatform.buildRustPackage {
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
  nativeCheckInputs = serviceTools ++ [ procps gitMinimal ];
  # Use the same bundled SQLite and zstd as workspace tests. The Cargo
  # setup hook requests system libraries after the initial environment.
  preBuild = "unset LIBSQLITE3_SYS_USE_PKG_CONFIG ZSTD_SYS_USE_PKG_CONFIG";
  preCheck = ''export SSL_CERT_FILE="${caFile}"'';
  # One dependency is a pinned private repository, fetched as the caller.
  cargoLock = { lockFile = ./Cargo.lock; allowBuiltinFetchGit = true; };
  postInstall = ''
    install -Dm644 contract/descriptor.json "$out/share/actor-contract/descriptor.json"
    mkdir -p "$out/share/matrix-next"
    echo automation-owner-v1 > "$out/share/matrix-next/automation-reader"
    wrapProgram "$out/bin/service" --prefix PATH : "${lib.makeBinPath serviceTools}"
  '';
  cargoBuildFlags = [ "--workspace" ] ++ gate;
  cargoTestFlags = [ "--workspace" ] ++ gate;
}
