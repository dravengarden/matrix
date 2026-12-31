# Service releases with an external page

For a service-only release use this installation expression in the release
builder. Keep the existing workspace build and its tests.

```nix
installation = pkgs.callPackage (flake.outPath + "/next/install/service-only.nix") {
  workspace = builtins.storePath service;
  session = share + "/session";
};
```

This replaces the installation expression including its check-pages filter.
Keep the complete installer for first installs. A service-only artifact has
no bootstrap page, example settings, CLI or Machine units. The gate must keep
the existing Machine, launchers and public directory pinned independently.
If the configured page is inside an older installation, keep that installation
pinned until the page is independently staged. Never carry the page by linking
the previous installation into the new closure.

Keep the private page setting unchanged. Check the selected page and current
settings with the exact new service, rehearse both programs against the copy,
and check the previous reader and page before return as usual. The session
Pack is copied, not linked, and the automation reader marker travels with
the actual executable. For an offline check run test-service-only.py with
the verified workspace store path and the resulting pack directory.
