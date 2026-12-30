# nix build --impure -f next/tests/claude/official/build.nix, from the repository root.
let
  repository = builtins.toPath (builtins.getEnv "PWD");
  inputs = (builtins.getFlake ("git+file://" + toString repository)).inputs;
in import ./image.nix {
  pkgs = inputs.nixpkgs.legacyPackages.x86_64-linux;
  # Only what the reviewed settings are made of.
  repository = inputs.nixpkgs.lib.fileset.toSource {
    root = ../../../..;
    fileset = inputs.nixpkgs.lib.fileset.unions [ ../../../plugins/claude-code ../../../../plugins/claude-code ];
  };
}
