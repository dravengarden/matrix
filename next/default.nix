# Supply the pinned Rust platform from the build environment.
# `claudeOpen` builds the reviewed release for the end of the handover.
{ claudeOpen ? false, rustPlatform, lib, stdenv, fetchurl, autoPatchelfHook, makeWrapper, makeBinaryWrapper, cacert, util-linux, bash, openssh, procps }:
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
    src = ./.;
    filter = path: _: !(builtins.elem (baseNameOf path) [ "target" "node_modules" ]);
  };
  passthru = { inherit workerd; };
  nativeBuildInputs = [ makeWrapper ];
  nativeCheckInputs = serviceTools ++ [ procps ];
  # The Cargo setup hook sets this after the initial build environment.
  preBuild = "unset LIBSQLITE3_SYS_USE_PKG_CONFIG";
  preCheck = ''export SSL_CERT_FILE="${caFile}"'';
  # One dependency is a pinned private repository, fetched as the caller.
  cargoLock = { lockFile = ./Cargo.lock; allowBuiltinFetchGit = true; };
  postInstall = ''
    install -Dm644 contract/descriptor.json "$out/share/actor-contract/descriptor.json"
    wrapProgram "$out/bin/service" --prefix PATH : "${lib.makeBinPath serviceTools}"
  '';
  cargoBuildFlags = [ "--workspace" ] ++ gate;
  cargoTestFlags = [ "--workspace" ] ++ gate;
}
