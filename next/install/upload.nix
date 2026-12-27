{ runCommand, writeShellScript, lib, age, curl, python3, cacert }:
let
  upload = writeShellScript "matrix-next-upload" ''
    export PATH=${lib.makeBinPath [ age curl ]}
    exec ${python3}/bin/python3 -I ${./upload.py}
  '';
in runCommand "matrix-next-upload-units" { inherit upload cacert; } ''
  units=$out/lib/systemd/system
  mkdir -p "$units"
  substituteAll ${./matrix-next-upload.service} "$units/matrix-next-upload.service"
  cp ${./matrix-next-upload.timer} "$units/matrix-next-upload.timer"
''
