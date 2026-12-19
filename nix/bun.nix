{ pkgs }:

# Keep Cowboy's JavaScript toolchain hermetic without importing another
# repository. nixpkgs trails the upstream release, so pin the official binary
# through nixpkgs' own packaging. Delete this override once nixpkgs supplies
# the exact supported Bun release.
pkgs.bun.overrideAttrs (_: rec {
  version = "1.5.0";
  src = pkgs.fetchurl {
    url = "https://github.com/oven-sh/bun/releases/download/bun-v${version}/bun-linux-x64-baseline.zip";
    hash = "sha256-leV+7L4V1FcLA1O60Onu4zZWyKTlM67oZ3ga2+LacB0=";
  };
})
