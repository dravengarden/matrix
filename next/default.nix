# Supply the pinned Rust platform from the build environment.
{ rustPlatform, lib, stdenv, fetchurl, autoPatchelfHook, makeWrapper, util-linux, bash, openssh, procps }:
let
  # Copied from flake.nix at 68e580ad7ad79c634f211474a3e522253b27a265.
  workerd = stdenv.mkDerivation rec {
    pname = "workerd";
    version = "1.20261217.1";
    src = fetchurl {
      url = "https://registry.npmjs.org/@cloudflare/workerd-linux-64/-/workerd-linux-64-${version}.tgz";
      hash = "sha256-3BQeGwVIF41+T90Bg517URRlADPcYGRsq7FFk7ZEUh8=";
    };
    nativeBuildInputs = [ autoPatchelfHook ];
    buildInputs = [ stdenv.cc.cc.lib ];
    sourceRoot = "package";
    installPhase = "install -Dm755 bin/workerd $out/bin/workerd";
  };
  serviceTools = [ workerd util-linux bash openssh ];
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
  # One dependency is a pinned private repository, fetched as the caller.
  cargoLock = { lockFile = ./Cargo.lock; allowBuiltinFetchGit = true; };
  postInstall = ''
    install -Dm644 contract/descriptor.json "$out/share/actor-contract/descriptor.json"
    wrapProgram "$out/bin/service" --prefix PATH : "${lib.makeBinPath serviceTools}"
  '';
  cargoBuildFlags = [ "--workspace" ];
  cargoTestFlags = [ "--workspace" ];
}
