# Network rule for one enrolled Machine. The address and the public key hash
# belong to the operator and never enter this repository. The build of a wrong
# value fails instead of producing a floor that only closes at run time.
# `exit` is for a host whose Google traffic has an exit of its own, as on
# ovh-us: { launcher, proxy_socket, health_file, max_health_age_secs }. The
# Machine starts every Google program through it and closes Google without it.
{ lib, writeText, key, address, exit ? null }:
let
  octets = lib.splitString "." address;
  absolute = path: builtins.match "/[A-Za-z0-9/._-]+" path != null;
  octet = text: builtins.match "0|[1-9][0-9]{0,2}" text != null && lib.toInt text <= 255;
in
assert lib.assertMsg (builtins.match "[0-9a-f]{64}" key != null) "key must be a SHA-256 in hex";
assert lib.assertMsg (lib.length octets == 4 && lib.all octet octets) "address must be IPv4";
assert lib.assertMsg (exit == null || (
  lib.all absolute [ exit.launcher exit.proxy_socket exit.health_file ]
  && lib.isInt exit.max_health_age_secs && exit.max_health_age_secs > 0
)) "exit needs absolute paths and an age";
writeText "matrix-next-machine-floor.toml" (''
  version = 1
  enrollment_key_sha256 = "${key}"
  deny_vendors = ["anthropic"]

  [vendor.google]
  ipv4_egress = "${address}"
  require_network = "ipv4_only_v1"
'' + lib.optionalString (exit != null) ''
  egress_profile = "google"

  [egress_profiles.google]
  kind = "unix_http_netns_v1"
  launcher = "${exit.launcher}"
  proxy_socket = "${exit.proxy_socket}"
  health_file = "${exit.health_file}"
  max_health_age_secs = ${toString exit.max_health_age_secs}
'')
