# Supply the pinned Rust platform from the build environment.
{ rustPlatform, lib, workerd, esbuild }:
rustPlatform.buildRustPackage {
  pname = "next-workspace";
  version = "0.1.0";
  src = lib.cleanSourceWith {
    src = ./.;
    filter = path: _: !(builtins.elem (baseNameOf path) [ "target" "node_modules" ]);
  };
  nativeCheckInputs = [ workerd esbuild ];
  cargoLock.lockFile = ./Cargo.lock;
  postInstall = ''
    install -Dm644 contract/descriptor.json "$out/share/actor-contract/descriptor.json"
  '';
  cargoBuildFlags = [ "--workspace" ];
  cargoTestFlags = [ "--workspace" ];
}
