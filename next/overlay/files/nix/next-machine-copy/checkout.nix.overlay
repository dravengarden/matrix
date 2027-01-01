# Shared by the resident and its checkout reader. Retain non-origin remotes
# so a missing origin still fails closed.
{ pkgs, reader ? false }:
let
  git = pkgs.gitMinimal.overrideAttrs (old: {
    postPatch = (old.postPatch or "") + ''
      substituteInPlace config.c --replace-fail 'ret = fn(name->buf, value, &ctx, data);' '
        const char *key = name->buf;
        if (!strcmp(key, "core.repositoryformatversion") ||
            !strcmp(key, "core.bare") || !strcmp(key, "core.filemode") ||
            !strcmp(key, "user.name") || !strcmp(key, "user.email") ||
            starts_with(key, "extensions.") ||
            (starts_with(key, "remote.") && ends_with(key, ".url")))
            ret = fn(key, value, &ctx, data);
        else
            ret = 0;'
    '';
    # This intentionally lacks general-purpose configuration support.
    installCheckPhase = ''
      test "$("$out/bin/git" --version)" != ""
      printf "[core]\n fsmonitor = ignored\n[user]\n name = Fixture\n" >fixture.config
      test "$("$out/bin/git" config --file fixture.config --list)" = "user.name=Fixture"
    '';
  });
in if reader then pkgs.writeShellScript "checkout-reader-git" ''
  # Callers clear the environment and supply their own private index,
  # object directory and author. Never enable transport for these reads.
  export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_ATTR_NOSYSTEM=1
  export GIT_ALLOW_PROTOCOL="" GIT_NO_LAZY_FETCH=1 GIT_NO_REPLACE_OBJECTS=1
  exec ${git}/bin/git --no-pager -c core.hooksPath=/dev/null -c core.fsmonitor=false \
    -c maintenance.auto=false -c gc.auto=0 "$@"
'' else pkgs.writeShellScript "checkout-git" ''
  # git_transport puts -C and the repository before the subcommand.
  op=$1
  if [[ $op == -C ]]; then op=$3; fi
  case "$op" in
    fetch|ls-remote) limit=45s ;;
    *) limit=24s ;;
  esac
  status=0
  ${pkgs.coreutils}/bin/timeout --kill-after=1s "$limit" \
    ${pkgs.coreutils}/bin/env -i PATH=${pkgs.lib.makeBinPath [ git pkgs.openssh ]} \
      HOME="$HOME" SSH_AUTH_SOCK="''${SSH_AUTH_SOCK-}" \
      ''${GIT_INDEX_FILE:+GIT_INDEX_FILE="$GIT_INDEX_FILE"} \
      LC_ALL=C GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_ATTR_NOSYSTEM=1 \
      GIT_ALLOW_PROTOCOL=ssh:https GIT_TERMINAL_PROMPT=0 GIT_NO_LAZY_FETCH=1 \
      GIT_NO_REPLACE_OBJECTS=1 \
      ${git}/bin/git --no-pager -c core.hooksPath=/dev/null -c core.fsmonitor=false \
        -c maintenance.auto=false -c gc.auto=0 "$@" || status=$?
  if [[ $status == 124 || $status == 137 ]]; then
    # The transport recognises this prefix and retries within its 60s budget.
    echo "git timed out in $op after $limit" >&2
  fi
  exit "$status"
''
