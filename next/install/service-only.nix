# For an already installed system with an independently pinned public
# directory. The release gate checks its page against this exact program.
{ callPackage, workspace, session }:
callPackage ./default.nix {
  package = callPackage ./service-program.nix { inherit workspace; };
  inherit session;
  page = null;
}
