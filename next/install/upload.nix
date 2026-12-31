{ runCommand, writeShellScript, lib, age, curl, python3, cacert, package, standalone ? false }:
let
  upload = writeShellScript "matrix-next-upload" ''
    export PATH=${lib.makeBinPath [ age curl package ]}
    export CURL_CA_BUNDLE="''${CURL_CA_BUNDLE:-${cacert}/etc/ssl/certs/ca-bundle.crt}"
    exec ${python3}/bin/python3 -I ${./upload.py} "$@"
  '';
in runCommand "matrix-next-upload-units" { inherit upload cacert; } ''
  units=$out/lib/systemd/system
  mkdir -p "$units"
  ln -s "$upload" "$out/upload"
  substituteAll ${./matrix-next-upload.service} "$units/matrix-next-upload.service"
  ${lib.optionalString standalone ''
    substituteInPlace "$units/matrix-next-upload.service" \
      --replace-fail 'ExecStart=/opt/matrix-next/current/service/share/matrix-next/upload' "ExecStart=/opt/matrix-next/upload-active/upload"
  ''}
  cp ${./matrix-next-upload.timer} "$units/matrix-next-upload.timer"
''
