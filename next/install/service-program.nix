# Reuse the verified service exactly. The generated shell wrapper is the
# only file that needs its reference to the full workspace retargeted.
{ runCommand, workspace }:
runCommand "matrix-next-service" {
  disallowedReferences = [ workspace ];
} ''
  mkdir -p "$out/bin"
  cp -R ${workspace}/share "$out/share"
  cp ${workspace}/bin/.service-wrapped "$out/bin/"
  substitute ${workspace}/bin/service "$out/bin/service" \
    --replace-fail "${workspace}/bin/.service-wrapped" "$out/bin/.service-wrapped"
  chmod +x "$out/bin/service"
''
