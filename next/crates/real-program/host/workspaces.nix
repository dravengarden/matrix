suite:
builtins.toJSON {
  version = 1;
  revision = "fixture-1";
  workspaces =
    if suite == "codex-empty" then [ ]
    else if builtins.elem suite [ "codex-workspace" "codex-projects" "codex-adapter" ] then
      [ "demo=/home/fixture/projects/demo" ]
    else [ "fixture=/run/user/1000/story/workspace" ];
}
