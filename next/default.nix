# Supply the pinned Rust platform from the build environment.
{ rustPlatform, lib, stdenv, fetchurl, autoPatchelfHook, esbuild }:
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
in
rustPlatform.buildRustPackage {
  pname = "next-workspace";
  version = "0.1.0";
  src = lib.cleanSourceWith {
    src = ./.;
    filter = path: _: !(builtins.elem (baseNameOf path) [ "target" "node_modules" ]);
  };
  passthru = { inherit workerd; };
  nativeCheckInputs = [ workerd esbuild ];
  cargoLock.lockFile = ./Cargo.lock;
  postInstall = ''
    install -Dm644 contract/descriptor.json "$out/share/actor-contract/descriptor.json"
  '';
  cargoBuildFlags = [ "--workspace" ];
  cargoTestFlags = [ "--workspace" ];
}
