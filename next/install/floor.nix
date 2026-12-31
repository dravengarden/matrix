# Network rule for one enrolled Machine. The address and the public key hash
# belong to the operator and never enter this repository. The build of a wrong
# value fails instead of producing a floor that only closes at run time.
{ lib, writeText, key, address }:
let
  octets = lib.splitString "." address;
  octet = text: builtins.match "0|[1-9][0-9]{0,2}" text != null && lib.toInt text <= 255;
in
assert lib.assertMsg (builtins.match "[0-9a-f]{64}" key != null) "key must be a SHA-256 in hex";
assert lib.assertMsg (lib.length octets == 4 && lib.all octet octets) "address must be IPv4";
writeText "matrix-next-machine-floor.toml" ''
  version = 1
  enrollment_key_sha256 = "${key}"
  deny_vendors = ["anthropic"]

  [vendor.google]
  ipv4_egress = "${address}"
  require_network = "ipv4_only_v1"
''
