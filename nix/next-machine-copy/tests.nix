# The Machine's own tests, on the source that ships with all its patches.
# Nothing is installed: the output only says that they passed.
{ project ? builtins.getFlake ("git+file://" + toString ../..) }:
let
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  bun = import ../bun.nix { inherit pkgs; };
  checkout = import ./checkout.nix { inherit pkgs; };
  # Nix gives a build neither /var/tmp nor a cgroup tree.
  outside = [
    "background_commands::tests::state_mask_resolves_before_private_tmp_hides_the_cli_alias"
    "background_commands::verify::tests::symlinked_state_dir_requires_canonical_mask_and_exact_passthroughs"
    "machine_plugins::native_profile::processes::tests::auth_reservation_persists_systemd_unit_and_recovers_only_when_exited"
    "machine_plugins::native_profile::processes::tests::bind_and_spawn_native_login_settles_unstarted_on_fence_or_spawn_failure"
  ];
in
(import ./default.nix { inherit project; }).overrideAttrs (old: {
  pname = "next-machine-tests";
  # The Machine's own source leaves out what only tests read.
  src = project.packages.x86_64-linux.cowboy.src;
  # Calls of the tests that the patches give another argument.
  patches = old.patches ++ [ ./tests.patch ];
  # Their remotes are directories, which the shipped Git refuses. They name the
  # browser profiles of the old Machine and tools of a NixOS host.
  postPatch = builtins.replaceStrings [ "${checkout}" ] [ "git" ] old.postPatch + ''
    sed -i 's/cowboy-browser-\(bootstrap\|sealed\)/matrix-next-browser-\1/g' \
      components/machine/src/machine_browser/host.rs components/machine/src/machine_browser/manager/tests/network.rs
    substituteInPlace components/machine/src/machine_plugins/mcp_servers/tests/process.rs \
      --replace-fail /run/current-system/sw/bin ${pkgs.coreutils}/bin
  '';
  nativeBuildInputs = old.nativeBuildInputs ++ [
    pkgs.cargo-nextest pkgs.cacert pkgs.gitMinimal pkgs.openssh pkgs.python3 pkgs.procps bun
  ];
  # Release builds of the dependencies do not serve tests.
  cargoArtifacts = null;
  CARGO_PROFILE_DEV_DEBUG = "0";
  CARGO_INCREMENTAL = "0";
  buildPhase = ''
    runHook preBuild
    export HOME=$(mktemp -d) SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
    # Each test in a process group of its own: some end whole groups.
    # retire.rs, which removes checkouts, goes into the store crate.
    cargo nextest run --locked --no-fail-fast --show-progress none \
      --status-level fail --final-status-level fail --no-default-features \
      --features machine-host -p matrix-machine -p matrix-store --lib \
      -E '(package(matrix-machine) - (${builtins.concatStringsSep " + " (map (name: "test(=${name})") outside)})) + (package(matrix-store) & test(/^session_workspace::reclaim::/))'
    runHook postBuild
  '';
  doNotPostBuildInstallCargoBinaries = true;
  doInstallCargoArtifacts = false;
  installPhase = "touch $out";
  postInstall = "";
  dontFixup = true;
})
