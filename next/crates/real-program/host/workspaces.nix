suite:
builtins.toJSON {
  version = 1;
  revision = "fixture-1";
  workspaces =
    if builtins.elem suite [ "codex-empty" "codex-empty-hold" ] then [ ]
    else if builtins.elem suite [ "codex-workspace" "codex-projects" "codex-adapter" "codex-use" "codex-fresh" "codex-roots-refusal" ] then
      [ "demo=/home/fixture/projects/demo" ]
    else [ "fixture=/run/user/1000/story/workspace" ];
}
