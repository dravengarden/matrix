# Assemble an already checked program, page and staged session Pack.
# No registration export or operator configuration enters the store.
# A package with the opened gate is refused unless `claudeOpen` names it.
{ claudeOpen ? false, callPackage, lib, runCommand, python3, writeShellScript, systemd, package, page, session, pinnedUpload ? null, retained ? null }:
let
  full = page != null;
  # A separately activated uploader stays pinned through a service release.
  uploadUnits = if pinnedUpload == null then callPackage ./upload.nix { inherit package; }
                else pinnedUpload;
  machineUnits = callPackage ./machine.nix { inherit package; };
  rollback = writeShellScript "matrix-next-rollback" ''
    set -eu
    state=$(${systemd}/bin/systemctl show -p ActiveState --value matrix-next.service)
    if [[ "$state" != inactive ]]; then
      echo "Rollback refused. Stop matrix-next.service first." >&2
      exit 1
    fi
    exec ${python3}/bin/python3 -I ${./rollback.py} ${package}/bin/service "$@"
  '';
  request = writeShellScript "matrix-next-backup-request" ''
    exec ${python3}/bin/python3 -I ${./backup-request.py} ${systemd}/bin/systemctl
  '';
in runCommand "matrix-next-install" {
  inherit package systemd request;
  claudeOpen = if claudeOpen then "yes" else "no";
} ''
  opened=no
  if grep -rqF matrix-provider-gate-opened "$package/bin/"; then opened=yes; fi
  if [ "$opened" != "$claudeOpen" ]; then
    echo "Provider gate of the package: $opened, asked for: $claudeOpen" >&2
    exit 1
  fi
  units=$out/lib/systemd/system
  share=$out/share/matrix-next
  mkdir -p "$units" "$share"/{provider,provider-antigravity,session} "$out/lib/sysusers.d"
  ln -s ${rollback} "$share/rollback"
  ln -s "$package/bin" "$out/bin"
  echo 'u matrix-next - "Matrix session service" /var/lib/matrix-next' > "$out/lib/sysusers.d/matrix-next.conf"
  substituteAll ${./matrix-next.service} "$units/matrix-next.service"
  substituteAll ${./matrix-next-backup.service} "$units/matrix-next-backup.service"
  cp ${./matrixnext.slice} "$units/matrixnext.slice"
  cp ${./matrix-next-backup.timer} "$units/matrix-next-backup.timer"
  cp ${uploadUnits}/lib/systemd/system/matrix-next-upload.{service,timer} "$units/"
  ln -s ${uploadUnits}/upload "$share/upload"
  substituteAll ${./init.conf} "$share/init.conf"
  echo project-ledger-v2 > "$share/project-reader"
  cp ${./Caddyfile} "$share/Caddyfile"
  cp ${./README.md} "$share/README.md"
  ${lib.optionalString full ''
    ln -s ${machineUnits}/lib/systemd/user "$out/lib/systemd/user"
    ln -s ${machineUnits} "$share/machine"
    substitute ${./service.example.json} "$share/service.example.json" --replace-fail '@out@' "$out"
    test -s "${page}/index.html"
    ${python3}/bin/python3 ${./check-pages.py} "${page}"
    mkdir "$share/page"
    cp -R "${page}/." "$share/page/"
  ''}
  cp ${session}/{index.js,manifest.json,*.wasm} "$share/session/"
  ${if retained != null then ''
    # A program-only release must not change a provider or the replay sample.
    test "$opened" = yes || test ! -e ${retained}/provider-claude
    cp -R ${retained}/provider ${retained}/provider-* ${retained}/replay.jsonl "$share/"
  '' else ''
  mkdir -p "$share/provider-matrix-pi-openai"
  cp ${../plugins/matrix-pi-openai/manifest.json} "$share/provider-matrix-pi-openai/manifest.json"
  mkdir -p "$share/provider-matrix-pi-deepseek"
  cp ${../plugins/matrix-pi-deepseek/manifest.json} "$share/provider-matrix-pi-deepseek/manifest.json"
  mkdir -p "$share/provider-matrix-pi-anthropic"
  cp ${../plugins/matrix-pi-anthropic/manifest.json} "$share/provider-matrix-pi-anthropic/manifest.json"
  cp ${../plugins/codex/manifest.json} "$share/provider/manifest.json"
  mkdir "$share/provider-codex-deepseek"
  cp ${../plugins/codex-deepseek/manifest.json} "$share/provider-codex-deepseek/manifest.json"
  mkdir "$share/provider-claude-deepseek"
  cp ${../plugins/claude-deepseek/manifest.json} "$share/provider-claude-deepseek/manifest.json"
  mkdir "$share/provider-deepseek-harness"
  cp ${../plugins/deepseek-harness/manifest.json} "$share/provider-deepseek-harness/manifest.json"
  mkdir "$share/provider-grok"
  cp ${../plugins/grok/manifest.json} "$share/provider-grok/manifest.json"
  cp ${../plugins/antigravity/manifest.json} "$share/provider-antigravity/manifest.json"
  cp ${../crates/service/tests/join/replay.jsonl} "$share/replay.jsonl"
  ''}
  if [ "$claudeOpen" = yes ]; then
    # The first opened release brings it. Later ones keep the approved one.
    if [ ! -e "$share/provider-claude" ]; then
      mkdir "$share/provider-claude"
      cp ${../plugins/claude-code/manifest.json} "$share/provider-claude/manifest.json"
    fi
    # Inputs of the private configuration, no plugin of their own.
    mkdir "$share/claude"
    cp ${../plugins/claude-code/program.json} "$share/claude/program.json"
    cp ${../plugins/claude-code/account-own.json} "$share/claude/account.json"
    cp ${../host/accounts/claude-own.json} "$share/claude/policy.json"
  fi
  ${python3}/bin/python3 ${./digests.py} "$share" > "$share/digests"
''
