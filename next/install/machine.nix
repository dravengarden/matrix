# Independent of the service closure and the separately pinned resident.
{ runCommand, writeShellScript, python3 }:
let
  exportRoots = writeShellScript "matrix-next-workspaces" ''
    exec ${python3}/bin/python3 -I ${./workspaces.py} "$@"
  '';
in runCommand "matrix-next-machine-units" {
  inherit python3;
  launcher = ./machine.py;
} ''
  mkdir -p "$out/lib/systemd/user" "$out/bin"
  substituteAll ${./matrix-next-machine.service} "$out/lib/systemd/user/matrix-next-machine.service"
  ln -s ${exportRoots} "$out/bin/matrix-next-workspaces"
''
