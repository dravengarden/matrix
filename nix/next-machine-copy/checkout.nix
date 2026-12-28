# Only for the resident workspace preparer. Retain non-origin remotes
# so a missing origin still fails closed.
{ pkgs }:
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
in pkgs.writeShellScript "checkout-git" ''
  exec ${pkgs.coreutils}/bin/timeout --kill-after=1s 24s \
    ${pkgs.coreutils}/bin/env -i PATH=${pkgs.lib.makeBinPath [ git pkgs.openssh ]} \
      HOME="$HOME" SSH_AUTH_SOCK="''${SSH_AUTH_SOCK-}" \
      ''${GIT_INDEX_FILE:+GIT_INDEX_FILE="$GIT_INDEX_FILE"} \
      LC_ALL=C GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_ATTR_NOSYSTEM=1 \
      GIT_ALLOW_PROTOCOL=ssh:https GIT_TERMINAL_PROMPT=0 GIT_NO_LAZY_FETCH=1 \
      GIT_NO_REPLACE_OBJECTS=1 \
      ${git}/bin/git --no-pager -c core.hooksPath=/dev/null -c core.fsmonitor=false \
        -c maintenance.auto=false -c gc.auto=0 "$@"
''
