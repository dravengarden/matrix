{ pkgs }:
let
  script = pkgs.util-linux;
  closure = pkgs.closureInfo { rootPaths = [ pkgs.bash pkgs.coreutils script ]; };
in pkgs.runCommand "terminal-supervisor" { nativeBuildInputs = [ pkgs.rustc pkgs.stdenv.cc ]; } ''
  substitute ${./terminal-unit.rs} unit.rs \
    --replace-fail '@closure@' '${closure}/store-paths' \
    --replace-fail '@bwrap@' '${pkgs.bubblewrap}/bin/bwrap' \
    --replace-fail '@script@' '${script}/bin/script' \
    --replace-fail '@bash@' '${pkgs.bash}' \
    --replace-fail '@tools@' '${pkgs.coreutils}'
  rustc --edition 2024 -D warnings unit.rs -o "$out"
''
