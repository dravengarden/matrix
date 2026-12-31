# Independent of the service closure and the separately pinned resident.
{ pkgs, runCommand, writeShellScript, python3, package, bubblewrap }:
let
  programs = pkgs.callPackage ./programs.nix { };
  readerGit = import ../../nix/next-machine-copy/checkout.nix { inherit pkgs; reader = true; };
  exportRoots = writeShellScript "matrix-next-workspaces" ''
    exec ${python3}/bin/python3 -I ${./workspaces.py} "$@"
  '';
in runCommand "matrix-next-machine-units" {
  inherit python3;
  launcher = ./machine.py;
} ''
  mkdir -p "$out/lib/systemd/user" "$out/bin"
  substituteAll ${./matrix-next-machine.service} "$out/lib/systemd/user/matrix-next-machine.service"
  substituteAll ${./matrix-next-code.service} "$out/lib/systemd/user/matrix-next-code.service"
  ln -s ${exportRoots} "$out/bin/matrix-next-workspaces"
  # A copy, so that the second Machine does not receive the service.
  cp ${package}/bin/matrix-next-files "$out/bin/matrix-next-files"
  ln -s ${readerGit} "$out/bin/matrix-checkout-git"
  ln -s ${bubblewrap}/bin/bwrap "$out/bin/matrix-check-sandbox"
  ln -s ${programs}/bin/* "$out/bin/"
''
