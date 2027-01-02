{
  description = "Matrix — drive coding-agent CLIs from anywhere over ACP, with one shared live progress";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  # Keep the dev shell and every release build on the exact rustc/cargo pair
  # declared in rust-toolchain.toml. SDK minimum compiler versions are separate
  # compatibility floors and need not rise with the project's build toolchain.
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  # Release Rust builds cache their dependency graph apart from the workspace.
  inputs.crane.url = "github:ipetkov/crane";

  # Machine host fixes retain the separately accepted detached-worker bundle.
  # Advance this exact source only with worker/adapter maintenance acceptance.
  inputs.cowboy-workers.url = "git+ssh://git@github.com/dravengarden/matrix.git?rev=95d9ccf1c847142c5616447b022423c16c12ae63";
  # Prevent recursive nesting of older matrix revisions in flake.lock. Safe
  # because the consumed outputs of this pin (machine release, CLI, execution
  # runtime, rev, outPath) never evaluate its nested worker input; keep this
  # line so future worker pin advances do not re-introduce recursive lock growth.
  inputs.cowboy-workers.inputs.cowboy-workers.follows = "";

  # Pinned Blitz MCP v2 protocol libraries, also used for Cargo vendoring.
  inputs.blitz-mcp = {
    url = "github:dravengarden/blitz-mcp/09a6b08d5f2859eabc66e355703757f11b1cfe04";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  # Pinned Vasco SDD & workspace CLI (discover capabilities by feature name).
  inputs.vasco = {
    url = "github:dravengarden/vasco/129eac87a1706a0c7189388fd18c7e76581b6dfa";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  # Public Zion source for offline native conformance; no transitive flake inputs.
  inputs.zion = {
    url = "github:dravengarden/zion/cc9c961e2e96202ff3adacff73a22e2d2e39fd92";
    flake = false;
  };

  outputs = { self, nixpkgs, rust-overlay, crane, cowboy-workers, blitz-mcp, vasco, zion }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      rustPlatform = pkgs.makeRustPlatform {
        cargo = rustToolchain;
        rustc = rustToolchain;
      };
      # Development only. No package takes this, so LLVM builds what goes live.
      # next/.cargo/config.toml chooses the code generator.
      developmentRust = rustToolchain.override {
        extensions = [ "clippy" "rustfmt" "rustc-codegen-cranelift-preview" ];
      };
      bun = import ./nix/bun.nix { inherit pkgs; };
      vascoPkg = vasco.packages.${system}.default;
      cowboy-nodejs = import ./nix/nodejs.nix { inherit pkgs; };
      # `just visual-test` renders in these pinned browsers and fonts only, so
      # its baselines do not depend on the host. The test runner comes from the
      # same nixpkgs release, so runner and browsers can never disagree and the
      # web release's node_modules (depsHash) stay free of it.
      visualBrowsers = pkgs.playwright-driver.browsers.override {
        withFirefox = false;
        withFfmpeg = false;
      };
      visualFonts = pkgs.makeFontsConf {
        fontDirectories = [ pkgs.inter pkgs.jetbrains-mono ];
        impureFontDirectories = [ ];
        includes = [
          (pkgs.writeText "60-matrix-visual.conf" ''
            <?xml version="1.0"?>
            <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
            <fontconfig>
              <alias binding="strong"><family>system-ui</family><prefer><family>Inter</family></prefer></alias>
              <alias binding="strong"><family>sans-serif</family><prefer><family>Inter</family></prefer></alias>
              <alias binding="strong"><family>monospace</family><prefer><family>JetBrains Mono</family></prefer></alias>
            </fontconfig>
          '')
        ];
      };
      # A prebuilt jemalloc for the development shell's Cargo builds,
      # configured like tikv-jemalloc-sys's own build of the same release
      # (prefixed, static, no C++, docs or statistics). Otherwise every fresh
      # build directory, each gate lane included, ran jemalloc's configure and
      # make before the cowboy crate could start: 52s on Hawk even with every
      # object already in sccache. Release packages still build it from source:
      # they compile their malloc_conf in (JEMALLOC_SYS_WITH_MALLOC_CONF).
      cowboy-dev-jemalloc = pkgs.rust-jemalloc-sys.overrideAttrs (old: {
        pname = "cowboy-dev-jemalloc";
        dontDisableStatic = true;
        doCheck = false;
        configureFlags = (old.configureFlags or [ ]) ++ [
          "--disable-cxx"
          "--enable-doc=no"
          "--disable-stats"
        ];
      });
      execution-runtime = import ./nix/execution-runtime.nix { inherit pkgs; };
      buildBunViteApp = import ./nix/bun-vite-app.nix {
        inherit pkgs bun;
        lib = pkgs.lib;
      };

      # Every Rust release source carries the generic Plugin SDK plus the Agent
      # Provider capability SDK. The Controller and Machine also compile the
      # first-party manifests into their typed fallback Catalog, so keep those exact inputs
      # in the narrow Rust closure without pulling release tooling or npm locks
      # into component identities.
      provider-sdk-files = [
        ./components/provider-sdk/Cargo.toml
        ./components/provider-sdk/src
      ];
      wire-files = [
        ./components/wire/Cargo.toml
        ./components/wire/src
      ];
      # The Machine and code-adapter slices load the workspace manifest but
      # never compile the Controller's Evals statistics.
      evals-stats-stub-files = [
        ./components/evals-stats/Cargo.toml
        ./components/evals-stats/src/lib.rs
      ];
      # The store crate and the base modules below it. Its build script
      # discovers the first-party Plugin trees for every crate.
      store-files = [
        ./components/sqlite-observe
        ./components/store/Cargo.toml
        ./components/store/build.rs
        ./components/store/src
      ];
      # Slices that never compile the store modules still need the crate's
      # manifest, build script and module list for Cargo to load the workspace.
      store-stub-files = [
        ./components/sqlite-observe/Cargo.toml
        ./components/sqlite-observe/src/lib.rs
        ./components/store/Cargo.toml
        ./components/store/build.rs
        ./components/store/src/lib.rs
      ];
      # The code-adapter slice compiles no store module and runs no build script.
      store-lib-stub-files = [
        ./components/sqlite-observe/Cargo.toml
        ./components/sqlite-observe/src/lib.rs
        ./components/store/Cargo.toml
        ./components/store/src/lib.rs
      ];
      machine-files = [
        ./components/machine/Cargo.toml
        ./components/machine/src
        ./components/machine/tests
      ];
      machine-stub-files = [
        ./components/machine/Cargo.toml
        ./components/machine/src/lib.rs
        ./components/machine/src/bin/matrix-machine.rs
        ./components/machine/src/bin/matrix-machine-install.rs
        ./components/machine/src/bin/matrix-execution-host.rs
      ];
      cli-files = [
        ./components/cli/Cargo.toml
        ./components/cli/src
      ];
      cli-machine-files = [
        ./components/cli/Cargo.toml
        ./components/cli/src/lib.rs
        ./components/cli/src/main.rs
        ./components/cli/src/cli.rs
        ./components/cli/src/machine_components.rs
        ./components/cli/src/machine_components
        ./components/cli/src/machine_install.rs
        ./components/cli/src/machine_install
      ];
      cli-stub-files = [
        ./components/cli/Cargo.toml
        ./components/cli/src/lib.rs
        ./components/cli/src/main.rs
      ];
      codeact-runtime-files = [
        ./components/codeact-runtime
      ];
      server-subcrate-files = [
        ./components/server-accounts/Cargo.toml
        ./components/server-accounts/src
        ./components/server-auth/Cargo.toml
        ./components/server-auth/src
        ./components/server-code/Cargo.toml
        ./components/server-code/src
        ./components/server-code-buffers/Cargo.toml
        ./components/server-code-buffers/src
        ./components/server-plugins/Cargo.toml
        ./components/server-plugins/src
        ./components/server-agent-api/Cargo.toml
        ./components/server-agent-api/src
        ./components/server-routes/Cargo.toml
        ./components/server-routes/src
        ./components/server-runtime/Cargo.toml
        ./components/server-runtime/src
        ./components/server-telemetry/Cargo.toml
        ./components/server-telemetry/src
      ];
      server-subcrate-stub-files = [
        ./components/server-accounts/Cargo.toml
        ./components/server-accounts/src/lib.rs
        ./components/server-auth/Cargo.toml
        ./components/server-auth/src/lib.rs
        ./components/server-code/Cargo.toml
        ./components/server-code/src/lib.rs
        ./components/server-code-buffers/Cargo.toml
        ./components/server-code-buffers/src/lib.rs
        ./components/server-plugins/Cargo.toml
        ./components/server-plugins/src/lib.rs
        ./components/server-agent-api/Cargo.toml
        ./components/server-agent-api/src/lib.rs
        ./components/server-routes/Cargo.toml
        ./components/server-routes/src/lib.rs
        ./components/server-runtime/Cargo.toml
        ./components/server-runtime/src/lib.rs
        ./components/server-telemetry/Cargo.toml
        ./components/server-telemetry/src/lib.rs
      ];
      server-files = [
        ./components/server/Cargo.toml
        ./components/server/src
        ./components/server/tests
        # Served by the Controller as the on-demand `models` help topic.
        ./models/summary.md
        ./models/routing.json
        # Embedded by the Controller model catalogue and agent cards.
        ./models/models.json
        ./models/prices.toml
        ./models/agents
      ] ++ codeact-runtime-files ++ server-subcrate-files;
      # Cargo loads every workspace member manifest and checks its targets, so
      # slices that never build the Controller server carry only its entry files.
      server-stub-files = [
        ./components/server/Cargo.toml
        ./components/server/src/lib.rs
        ./components/server/src/main.rs
      ] ++ codeact-runtime-files ++ server-subcrate-stub-files;
      integration-tests-stub-files = [
        ./components/integration-tests/Cargo.toml
        ./components/integration-tests/src/lib.rs
      ];
      plugin-sdk-files = [
        ./components/plugin-sdk/Cargo.toml
        ./components/plugin-sdk/src
      ];
      # Unit tests embed signed historical packages. Keep their whole fixture
      # directory in the test-capable source slices, not the worker generation
      # or retained-worker interface inputs; fixture-only changes are not
      # runtime changes.
      plugin-sdk-test-files = [
        ./components/plugin-sdk/testdata
      ];
      # First-party plugin manifests are discovered by name so adding a
      # Provider does not edit this closure list.
      provider-manifest-files = [
        (pkgs.lib.fileset.fileFilter (file:
          file.name == "plugin.json" || file.name == "provider.json" ||
          file.name == "contract.json" || file.name == "pack.json"
        ) ./plugins)
        ./plugins/machine-browser/policy.json
        ./plugins/machine-browser/policy-guarded.json
        ./components/registry.json
        ./components/registry-archive.json
        ./components/plugin-contract/schema.json
        ./components/code-intelligence/contract.json
      ];
      plugin-contract-files = plugin-sdk-files ++ provider-sdk-files ++ provider-manifest-files;
      # Bootstrap hosts and signed authentication fixtures are discovered by
      # components/store/build.rs and the Controller tests. Keep package payloads in the filtered
      # source so the hermetic check phase exercises the same Catalog cutover.
      plugin-host-files = [
        (pkgs.lib.fileset.fileFilter (file:
          file.name == "host.json" || file.name == "plugin.json" ||
          file.name == "authentication.json"
        ) ./examples/authentication)
        (pkgs.lib.fileset.fileFilter (file:
          file.name == "host.json" || file.hasExt "js" || file.hasExt "css"
        ) ./plugins)
        # components/store/build.rs bundles collector JSON (for example
        # portable-account.json) with the host, so the Nix source must too.
        (pkgs.lib.fileset.unions (map
          (id: pkgs.lib.fileset.fileFilter (file: file.hasExt "json") (./plugins + "/${id}/collector"))
          (builtins.filter (id: builtins.pathExists (./plugins + "/${id}/collector"))
            (builtins.attrNames (builtins.readDir ./plugins)))))
      ];

      # Backend and frontend are independent deployment artifacts. Keep this
      # closure explicit: docs, Web, native-shell, and operational edits must
      # not change the Rust package's store path and restart the API unit.
      # protocol.ts is the sole frontend input because Rust contract tests
      # deliberately compile-check its wire tags.
      cowboy-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions ([
          ./Cargo.toml
          ./Cargo.lock
          ./components/signal-codes
          ./components/evals-stats
          # The Controller compiles these sources by path.
          ./components/session-rules/src
          ./components/config/src
          ./src
          # Generated configuration templates; a unit test proves they match
          # the schema in components/config/src/schema.rs.
          ./config
          ./migrations
          ./web/src/protocol.ts
          ./contracts/agent-api-coverage.json
          ./contracts/frontend-performance-budgets.json
          ./contracts/frontend-performance-report.fixture.json
          ./contracts/cowboy-ws-compaction-vectors.json
          ./contracts/actor-sdk-v1/provider-packs/quota-hold-vectors.json
          ./contracts/actor-sdk-v1/provider-packs/quota-hold.pack.json
          ./contracts/actor-sdk-v1/automation/automation.pack.json
          ./contracts/actor-sdk-v1/session-supervisor-pack/session-supervisor.pack.json
          ./contracts/actor-sdk-v1/swarm/swarm.pack.json
          ./contracts/code-buffer-client.fixture.json
          ./contracts/code-buffer-sync.fixture.json
          ./contracts/code-buffer-sync-budget.fixture.json
          ./contracts/code-buffer-navigation.fixture.json
          ./contracts/code-buffer-destination.fixture.json
          # src/protocol_contract.rs compares its serialization with these.
          ./contracts/protocol
          ./plugins/zed/adapter/fixtures/content.json
          ./plugins/zed/adapter/fixtures/text.json
          ./tests/fixtures/otel-client.json
          # machine_install.rs tests the packaged unit's restart policy.
          ./packaging/cowboy-machine.service
          ./tests/fixtures/composition-v1.json
          ./tests/fixtures/telemetry-resolution-surface.json
          ./tests/fixtures/telemetry-recovery-surface.json
          ./tests/fixtures/telemetry-binding-surface.json
          ./tests/fixtures/plugin-lifecycle-history.json
        ] ++ plugin-contract-files ++ plugin-sdk-test-files ++ wire-files ++ store-files ++ server-files ++ cli-files ++ machine-files ++ integration-tests-stub-files ++ plugin-host-files);
      };

      # Machine has a deliberately tiny source closure and is packaged
      # separately. Ordinary API, SPA, ACP, or worker edits therefore leave
      # its ExecStart path unchanged.
      machine-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions ([
          ./Cargo.toml
          ./Cargo.lock
          ./components/signal-codes
          ./src/lib.rs
          ./src/config.rs
          ./src/config
          ./components/config/src
          ./src/logs.rs
          ./src/logs
          ./src/composition
          ./tests/fixtures/composition-v1.json
          ./src/execution_relay.rs
          ./src/claude_shell.rs
          ./src/cgroup.rs
          ./src/cgroup
          ./src/policy_floor/mod.rs
          ./src/policy_floor/permit.rs
          ./components/store/src/execution_target_environment.rs
          ./src/durable_state.rs
          ./src/code_buffer_read.rs
          ./src/code_buffer_read
          ./plugins/zed/adapter/fixtures/content.json
          ./plugins/zed/adapter/fixtures/text.json
          ./components/store/src/first_party_sources.rs
          ./components/store/src/supply_descriptor
          ./components/store/src/plugin_auth_probe.rs
          ./components/store/src/plugin_host.rs
          ./components/store/src/plugin_host_bundle.rs
          ./src/plugin_process.rs
          ./src/plugin_process
          ./components/store/src/plugin_runtime_args.rs
          ./src/legacy_provider_release.rs
          ./src/agent_mcp.rs
          ./src/agent_mcp
          ./src/cowboy_skills_catalog.rs
          ./src/cowboy_skills_catalog
          ./components/store/src/managed_calls.rs
          ./components/store/src/managed_calls
          ./src/component_proof.rs
          ./packaging/cowboy-machine.service
          ./src/session_deletion_admission.rs
          ./src/session_deletion_admission
          ./src/machine_auth.rs
          ./src/supply.rs
          ./src/supply
          ./src/machine_lanes.rs
          ./src/machine_transport.rs
          ./src/native_mcp_launch.rs
          ./src/machine_transport
          ./src/mcp_source_policy.rs
          ./src/generation_retention.rs
          ./components/store/src/operation_budget.rs
          ./src/owned_json.rs
          ./src/telemetry_plugin.rs
          ./src/telemetry_plugin/writer_admission.rs
          ./src/telemetry_plugin/writer_admission
          ./src/otlp.rs
          ./src/metrics_egress.rs
          ./src/metrics_egress
          ./src/provider/deepseek_cache.rs
          ./src/provider/deepseek_context.rs
          ./components/store/src/account_controls/claude_refusal.rs
          ./components/store/src/provider_behavior.rs
          ./src/provider_catalog.rs
          ./src/runtime_trace.rs
          ./components/store/src/session_workspace.rs
          ./components/store/src/session_workspace
          ./src/workspace_extensions.rs
          ./src/workspace_extensions
          ./src/workspace_roots.rs
        ] ++ plugin-contract-files ++ plugin-sdk-test-files ++ wire-files ++ evals-stats-stub-files ++ store-stub-files ++ cli-machine-files ++ machine-files ++ server-stub-files ++ integration-tests-stub-files ++ [
          (pkgs.lib.fileset.fileFilter (file: file.name == "host.json") ./plugins)
        ]);
      };

      code-adapter-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions ([
          ./Cargo.toml
          ./Cargo.lock
          ./components/signal-codes
          ./src/lib.rs
          ./src/code_adapter.rs
          ./src/logs.rs
          ./src/logs
          ./src/code_review.rs
          ./src/code_review/git.rs
          ./src/code_review/git/blob.rs
          ./src/code_review/checks.rs
          ./src/code_review/content_search.rs
          ./src/code_review/structure.rs
          ./src/code_review/git_parse.rs
          ./src/files.rs
          ./src/workspace_roots.rs
          ./src/bin/matrix-code-adapter.rs
        ] ++ plugin-sdk-files ++ provider-sdk-files ++ [
          # Cargo loads every workspace member manifest, but this slice never
          # compiles the wire modules.
          ./components/wire/Cargo.toml
          ./components/wire/src/lib.rs
        ] ++ evals-stats-stub-files ++ store-lib-stub-files ++ cli-stub-files ++ server-stub-files ++ machine-stub-files ++ integration-tests-stub-files);
      };


      # Only behavior that runs inside a detached session contributes to the
      # pool generation. A control-plane-only change updates Cowboy without
      # draining live ACP sessions.
      # The registry archive is part of the history that worker-registry-digest
      # already covers, so it is not hashed again file by file: archiving a
      # release must not change the worker generation.
      worker-generation-files = builtins.filter
        (path: path != ./components/registry-archive.json)
        (pkgs.lib.fileset.toList (pkgs.lib.fileset.unions ([
        ./Cargo.toml
        ./Cargo.lock
        ./components/signal-codes
        ./components/store/Cargo.toml
        ./components/store/build.rs
        ./components/store/src/lib.rs
        ./worker-generation.txt
        ./src/acp.rs
        ./src/acp_background_pins.rs
        ./src/acp_background_tasks.rs
        ./src/acp_client_requests.rs
        ./src/acp_direct_native.rs
        ./src/acp_model_usage.rs
        ./src/acp_prompt_finish.rs
        ./src/acp_session_setup.rs
        ./src/acp_subagent_routing.rs
        ./src/acp_process.rs
        ./src/acp_subagents.rs
        ./src/acp_v1_connection.rs
        ./src/acp_v2.rs
        ./src/acp_v2/keeper_tasks.rs
        ./src/acp_v2/oneshot.rs
        ./src/acp_v2/terminals.rs
        ./src/acp_v2/updates.rs
        ./src/acp_wrap_up.rs
        ./components/store/src/agent_model.rs
        # The worker's prompt-origin tags and echoed-image references.
        ./components/store/src/prompt_origin.rs
        ./components/store/src/artifacts/echo.rs
        ./src/agent_sink.rs
        ./src/native_configuration.rs
        ./src/bin/matrix-codex-app-server.rs
        ./src/cgroup.rs
        # src/cgroup/containment is gated by machine-host and is not worker code.
        ./src/claude_shell.rs
        ./components/store/src/first_party_sources.rs
        ./components/store/src/plugin_runtime_args.rs
        ./src/provider/deepseek_cache.rs
        ./src/provider/deepseek_context.rs
        ./src/provider/managed_config.rs
        ./src/provider/mod.rs
        ./components/store/src/provider_behavior.rs
        ./src/provider_catalog.rs
        # Only the worker-relevant modules of the shared wire crate decide the
        # pool generation; Machine protocol edits must not drain live sessions.
        ./components/wire/Cargo.toml
        ./components/wire/src/lib.rs
        ./components/wire/src/provider_account.rs
        ./components/wire/src/provider_account
        ./components/wire/src/runtime_wire.rs
        ./components/wire/src/runtime_wire/account_admission.rs
        ./components/wire/src/worker_task.rs
        ./components/wire/src/wrap_up.rs
        ./components/wire/src/execution_environment.rs
        ./components/wire/src/execution_environment
        ./components/wire/src/execution_protocol.rs
        ./components/wire/src/runtime_trace.rs
        ./src/runtime_trace.rs
        ./src/logs.rs
        ./src/logs
        ./components/store/src/managed_calls/round.rs
        ./src/worker.rs
        ./src/worker
        ./src/worker_execution.rs
        ./src/worker_execution
        ./src/execution_relay.rs
        ./src/worker_telemetry.rs
        ./src/bin/cowboy-acp-worker.rs
      ] ++ plugin-contract-files ++ [
        (pkgs.lib.fileset.fileFilter (file: file.name == "host.json") ./plugins)
      ])));
      worker-registry-input = builtins.fromJSON (builtins.readFile ./components/worker-registry-input.json);
      worker-registry-digest = assert worker-registry-input.schema == 1;
        assert builtins.match "[0-9a-f]{64}" worker-registry-input.registry_sha256 != null;
        worker-registry-input.registry_sha256;
      worker-registry-check = pkgs.runCommand "cowboy-worker-registry-input-check" { } ''
        mkdir -p components
        ln -s ${./components/registry.json} components/registry.json
        ln -s ${./components/registry-archive.json} components/registry-archive.json
        ln -s ${./components/worker-registry-input.json} components/worker-registry-input.json
        mkdir tools
        cp ${./tools/worker-registry-input.ts} tools/worker-registry-input.ts
        cp ${./tools/component-registry.ts} tools/component-registry.ts
        ${bun}/bin/bun tools/worker-registry-input.ts
        touch "$out"
      '';
      worker-generation = "worker-" + builtins.substring 0 20 (
        builtins.hashString "sha256" (
          pkgs.lib.concatMapStringsSep ":"
            (path: if path == ./components/registry.json then worker-registry-digest
              else builtins.hashFile "sha256" path)
            worker-generation-files
        )
      );

      # The SPA uses Cowboy's local two-layer builder: a deps-only FOD
      # (installed node_modules, keyed by the lockfiles → depsHash below) + a
      # normal content-addressed offline build. Any source edit rebuilds
      # automatically; only refresh depsHash when web/bun.lock or a manifest
      # changes (lib.fakeHash → build → copy "got"). Local component packages
      # contribute only their workspace manifests; their source stays in the
      # ordinary content-addressed build rather than the dependency tree.
      # The service worker's VERSION is the cache generation installed PWAs
      # compare to detect an update and order their caches by. The build sets
      # it to the source commit time: it grows along main and is identical for
      # an identical rebuild, so web/public/sw.js is never bumped by hand.
      service-worker-generation = toString self.lastModified;
      web-workspaces = [
        "web"
        "components/app-shell"
        "components/provider-authoring"
        "components/provider-ui"
        "components/state-store"
        "components/state-sync"
        "components/state-sync-idb"
      ];
      # Narrow frontend build closure: Rust, docs, and unrelated plugin edits
      # never invalidate the Vite/TypeScript bundle.
      web-build-fileset = pkgs.lib.fileset.unions [
        ./package.json
        ./bun.lock
        ./bunfig.toml
        ./web
        ./components/app-shell
        ./components/provider-authoring
        ./components/provider-ui
        ./components/state-store
        ./components/state-sync
        ./components/state-sync-idb
        ./contracts/widget-v1.ts
        ./contracts/widget-v1.examples.ts
        ./contracts/strict-json.ts
        ./contracts/client-resource-budgets.json
        ./plugins/codex/provider.json
        ./plugins/claude-code/provider.json
        ./plugins/antigravity/provider.json
        ./plugins/codex-deepseek/provider.json
        ./plugins/deepseek-harness/provider.json
        ./plugins/grok/provider.json
        ./plugins/matrix-pi-anthropic/provider.json
        ./plugins/matrix-pi-openai/provider.json
        ./tests/fixtures/plugin-lifecycle-history.json
        ./contracts/code-buffer-client.fixture.json
        ./contracts/code-buffer-destination.fixture.json
        ./contracts/code-buffer-navigation.fixture.json
        ./contracts/code-buffer-sync.fixture.json
        ./plugins/zed/adapter/fixtures/content.json
      ];
      web-build-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = web-build-fileset;
      };
      # Narrow web unit-test closure: adds only the repository fixtures and
      # contract files web/src/*.test.ts read directly, excluding almost all
      # Rust code. Runs concurrently with cowboy-web-bundle during releases.
      web-test-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [
          web-build-fileset
          ./tools/test-assert.ts
          ./tools/color-usage-audit.ts
          ./tools/frontend-performance-delivery.ts
          ./contracts
          ./tests/fixtures
          ./plugins
          ./examples
          ./apps/native-shell
          ./apps/macos-installer/Resources/Cowboy.icns
          ./components/plugin-api/types.ts
          ./components/provider-runtime/packages/antigravity-acp/proxy.mjs
          ./components/server/src/server.rs
          ./components/server-plugins/src/server/routes.rs
          ./components/wire/src/project_environment.rs
          ./components/server-runtime/src/server/startup_tasks.rs
          ./assets/brand
          ./site/assets
          ./README.md
          ./README.zh-CN.md
          ./docs/architecture/09-frontend.md
          ./docs/mobile-spatial-presentation.md
        ];
      };
      cowboy-web-bundle = buildBunViteApp {
        pname = "cowboy";
        version = "0.1.0";
        src = web-build-src;
        workspaces = web-workspaces;
        depsHash = "sha256-15Bjvw5gJFyFn98Hk1FqLJSsOH9Gv92NmAeFkbIRyl0=";
      };
      cowboy-web-check = pkgs.stdenvNoCC.mkDerivation {
        pname = "cowboy-web-check";
        version = "0.1.0";
        src = web-test-src;
        nativeBuildInputs = [ bun ];
        dontConfigure = true;
        buildPhase = ''
          export HOME=$TMPDIR
          cp -R ${cowboy-web-bundle.webDeps}/. .
          chmod -R u+w node_modules
          mkdir -p $TMPDIR/bin
          ln -s ${bun}/bin/bun $TMPDIR/bin/node
          export PATH=$TMPDIR/bin:$PATH
          patchShebangs node_modules
          cd web
          bun test src
          bun test ./src/storeConnection.isolated.ts
        '';
        installPhase = ''
          touch "$out"
        '';
        dontFixup = true;
      };
      # Stamp the commit's service-worker generation onto the cached bundle in
      # milliseconds so non-web commits never rebuild Vite.
      cowboy-web = pkgs.runCommand "cowboy-web-0.1.0" { } ''
        cp -R ${cowboy-web-bundle} "$out"
        chmod -R u+w "$out"
        test "${service-worker-generation}" -gt 2108
        sed -i -E 's/^const VERSION = "cowboy-v[0-9]+";$/const VERSION = "cowboy-v${service-worker-generation}";/' "$out/sw.js"
        grep -qx 'const VERSION = "cowboy-v${service-worker-generation}";' "$out/sw.js"
        substituteInPlace "$out/index.html" --replace-fail \
          'name="cowboy-web-build" content="development"' \
          'name="cowboy-web-build" content="cowboy-v${service-worker-generation}"'
      '';

      # This host's pinned Nixpkgs still has the first fetchCargoVendor
      # implementation, which downloads through crates.io's rate-limited API.
      # crates.io now rejects that bulk endpoint with a data-access 403. Newer
      # Nixpkgs uses the official immutable static CDN for exactly this reason.
      # Patch only the vendoring helper inside the FOD; Cargo.lock checksums and
      # the aggregate cargo hash remain fully enforced.
      staticCratesVendorPatch = ''
          vendor_util="$(command -v fetch-cargo-vendor-util-v2 || command -v fetch-cargo-vendor-util)"
          if grep -q "https://crates.io/api/v1/crates/" "$vendor_util"; then
            patched_util="$TMPDIR/cargo-vendor-bin/$(basename "$vendor_util")"
            mkdir -p "$(dirname "$patched_util")"
            cp "$vendor_util" "$patched_util"
            chmod u+w "$patched_util"
            substituteInPlace "$patched_util" \
              --replace-fail \
                "https://crates.io/api/v1/crates/" \
                "https://static.crates.io/crates/"
            export PATH="$(dirname "$patched_util"):$PATH"
          fi
        '';

      # Fetch the pinned private SDK as the evaluating caller. The sandboxed
      # vendor builder receives source only, never an SSH agent or credential.
      cardeaLegacyRev = "bb74850ac54ff0b2ee7fb2108ecdcf7fac655302";
      cardeaLegacySource = builtins.fetchGit {
        url = "ssh://git@github.com/dravengarden/cardea.git";
        rev = cardeaLegacyRev;
      };
      cardeaSdkRev = "a7547dc9deac562f86356a5810b070441c148367";
      cardeaSdkSource = builtins.fetchGit {
        url = "ssh://git@github.com/dravengarden/cardea.git";
        rev = cardeaSdkRev;
      };
      blitzMcpRev = blitz-mcp.rev;
      cardeaVendorGit = pkgs.writeShellScriptBin "nix-prefetch-git" ''
        set -euo pipefail
        sdk_vendor_url= sdk_vendor_rev= sdk_vendor_out=
        while (( $# )); do
          case "$1" in
            --url) sdk_vendor_url="$2"; shift 2 ;;
            --rev) sdk_vendor_rev="$2"; shift 2 ;;
            --out) sdk_vendor_out="$2"; shift 2 ;;
            --builder|--quiet|--fetch-submodules) shift ;;
            *) echo "Unsupported private SDK vendor argument" >&2; exit 1 ;;
          esac
        done
        test -n "$sdk_vendor_out"
        mkdir -p "$sdk_vendor_out"
        if [ "$sdk_vendor_url" = ssh://git@github.com/dravengarden/cardea.git ] && [ "$sdk_vendor_rev" = ${cardeaSdkRev} ]; then
          cp -a ${cardeaSdkSource}/. "$sdk_vendor_out/"
        elif [ "$sdk_vendor_url" = ssh://git@github.com/dravengarden/cardea.git ] && [ "$sdk_vendor_rev" = ${cardeaLegacyRev} ]; then
          cp -a ${cardeaLegacySource}/. "$sdk_vendor_out/"
        elif [ "$sdk_vendor_url" = https://github.com/dravengarden/blitz-mcp.git ] && [ "$sdk_vendor_rev" = ${blitzMcpRev} ]; then
          cp -a ${blitz-mcp}/. "$sdk_vendor_out/"
        else
          echo "Unsupported git vendor dependency: $sdk_vendor_url @ $sdk_vendor_rev" >&2
          exit 1
        fi
      '';

      cowboy-cargo-deps = rustPlatform.fetchCargoVendor {
        pname = "cowboy";
        version = "0.1.0";
        src = cowboy-src;
        hash = "sha256-WetxL66IniCYei3YnTmiGiD6+NN4EJee0M1xN+6roqI=";
        preBuild = staticCratesVendorPatch + ''
          export PATH="${cardeaVendorGit}/bin:$PATH"
        '';
      };

      # Release Rust packages split their dependency graph from the workspace
      # with crane, as the Hawk Rust standard recommends: each release
      # otherwise compiled about 400 crates and jemalloc before Cowboy's own
      # crates could start (85s of a 226s Controller build, 2026-11-22 on
      # Hawk). A deps derivation depends only on the lockfile, the manifests
      # and the environment its build scripts read, so an ordinary source
      # change rebuilds the workspace crates alone. It reads the same
      # fetchCargoVendor tree, private SDK pin included, through crane's
      # vendor-directory contract.
      craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
      cowboy-crane-vendor = pkgs.runCommand "cowboy-crane-vendor" { } ''
        mkdir -p "$out"
        for source in ${cowboy-cargo-deps}/source-*; do ln -s "$source" "$out/"; done
        substitute ${cowboy-cargo-deps}/.cargo/config.toml "$out/config.toml" \
          --replace-fail "@vendor@" "$out"
      '';
      # `-Z threads=8` runs the nightly parallel compiler frontend within Hawk's
      # concurrency budget. On nightly, curve25519-dalek 4.1.3 picks its faulty
      # AVX-512 backend (RUSTSEC-2026-0620) on CPUs that have it; the serial
      # backend does not contain that code. The dev shell uses the same flags.
      matrix-rustflags = "-Z threads=8 --cfg curve25519_dalek_backend=\"serial\"";
      # What the dependencies' build scripts read. A deps derivation and the
      # package built from it must agree, or Cargo rebuilds the whole graph.
      cowboy-release-cenv = {
        # jemalloc's configure probes use -Werror while Nix enables
        # _FORTIFY_SOURCE; keep C probes optimized so glibc does not reject
        # that valid combination during debug test builds.
        CFLAGS = "-O1";
        RUSTFLAGS = matrix-rustflags;
        # Cowboy is a low-throughput control plane with bursty JSON restore
        # allocations. Prefer promptly releasing memory over allocator
        # throughput: one arena, no thread cache, no dirty/muzzy decay, and no
        # retained virtual mappings. abort_conf makes a typo fail the build/run
        # instead of silently falling back to a higher-residency default. The
        # resident Machine and the CLI share the policy: they are low-throughput
        # relays whose freed pages should return to the host promptly.
        JEMALLOC_SYS_WITH_MALLOC_CONF =
          "abort_conf:true,background_thread:true,narenas:1,tcache:false,dirty_decay_ms:0,muzzy_decay_ms:0,retain:false,metadata_thp:disabled,thp:never";
      };

      # API/control plane + detached ACP worker. The SPA is served from a
      # runtime path and is intentionally absent from this derivation. The
      # Controller lives in the cowboy-server package; the release keeps
      # shipping it as bin/cowboy so ExecStart paths and the CLI do not move.
      cowboy-controller-cargo-args =
        "--locked -p matrix-server --bin cowboy-controller -p cowboy --bin matrix-acp-worker --bin matrix-codex-app-server";
      cowboy-controller-common = cowboy-release-cenv // {
        pname = "cowboy";
        version = "0.1.0";
        src = cowboy-src;
        strictDeps = true;
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = [ pkgs.openssl ];
      };
      # Cowboy owns its Linux supervisor and runtime independently of the
      # protocol libraries. Keep the static launch executable and workerd
      # pinned; never fall back to host binaries at runtime.
      matrix-workerd = pkgs.stdenv.mkDerivation rec {
        pname = "workerd";
        version = "1.20261217.1";
        src = pkgs.fetchurl {
          url = "https://registry.npmjs.org/@cloudflare/workerd-linux-64/-/workerd-linux-64-${version}.tgz";
          hash = "sha256-3BQeGwVIF41+T90Bg517URRlADPcYGRsq7FFk7ZEUh8=";
        };
        nativeBuildInputs = [ pkgs.autoPatchelfHook ];
        buildInputs = [ pkgs.stdenv.cc.cc.lib ];
        sourceRoot = "package";
        installPhase = "install -Dm755 bin/workerd $out/bin/workerd";
      };
      # Other workspace members need valid manifests for Cargo resolution,
      # but they are not compiled. Stub their sources so MCP/Controller edits
      # do not rebuild the dev shell's supervisor.
      cowboy-supervisor-src = craneLib.mkDummySrc {
        src = cowboy-src;
        extraDummyScript = ''
          target="$out/components/codeact-runtime"
          chmod -R u+w "$target"
          cp -r --no-preserve=mode ${./components/codeact-runtime}/. "$target/"
        '';
      };
      supervisorRust = rustToolchain.override {
        targets = [ "x86_64-unknown-linux-musl" ];
      };
      supervisorRustPlatform = pkgs.makeRustPlatform {
        cargo = supervisorRust;
        rustc = supervisorRust;
      };
      cowboy-sandbox-supervisor = supervisorRustPlatform.buildRustPackage {
        pname = "cowboy-sandbox-supervisor";
        version = "0.1.0";
        src = cowboy-supervisor-src;
        cargoDeps = cowboy-cargo-deps;
        # Build scripts run against the native GNU toolchain; only the
        # launch binary is a self-contained statically linked musl ELF.
        CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS = "-C linker=rust-lld -C link-self-contained=yes";
        buildPhase = ''
          runHook preBuild
          cargo build --locked --offline --release --target x86_64-unknown-linux-musl \
            -p matrix-codeact-runtime --bin matrix-sandbox-supervisor
          runHook postBuild
        '';
        installPhase = ''
          runHook preInstall
          bin=target/x86_64-unknown-linux-musl/release/matrix-sandbox-supervisor
          if readelf -l "$bin" | grep -q INTERP; then
            echo "Sandbox supervisor must be self-contained" >&2
            exit 1
          fi
          install -Dm755 "$bin" "$out/bin/matrix-sandbox-supervisor"
          ln -s matrix-sandbox-supervisor "$out/bin/cowboy-sandbox-supervisor"
          runHook postInstall
        '';
        doCheck = false;
      };
      cowboy-sandbox-runtime = pkgs.symlinkJoin {
        name = "cowboy-sandbox-runtime";
        paths = [ matrix-workerd cowboy-sandbox-supervisor pkgs.esbuild pkgs.bubblewrap pkgs.typescript ];
      };
      # Pinned at build time; the Agent API runs only in the contained
      # workerd runtime, with no Bun or unsandboxed fallback.
      cowboy-agent-sandbox = {
        MATRIX_AGENT_SANDBOX_BWRAP = "${cowboy-sandbox-runtime}/bin/bwrap";
        MATRIX_AGENT_SANDBOX_WORKERD = "${cowboy-sandbox-runtime}/bin/workerd";
        MATRIX_AGENT_SANDBOX_ESBUILD = "${cowboy-sandbox-runtime}/bin/esbuild";
        MATRIX_AGENT_SANDBOX_SUPERVISOR = "${cowboy-sandbox-runtime}/bin/matrix-sandbox-supervisor";
        MATRIX_TSGO = "${pkgs.typescript}/bin/tsc";
      };
      # This derived digest must never become a stale worker-generation pin.
      # Enforce it inside the immutable worker build as well as the root gate.
      cowboy-controller-preBuild = ''
        test -e ${worker-registry-check}
      '';
      # Trusted review evaluator: only these reviewed sources are bundled,
      # never a script from the review's target worktree.
      review-signal-checker-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [
          ./tools/review-signal-risk.ts
          ./tools/failure-signals-diff.ts
          ./tools/failure-signals-routing.ts
          ./tools/failure-signals-approval.ts
          ./tools/failure-signals-scan.ts
          ./tools/signal-registry.ts
          ./tools/check-structure.ts
          ./tools/lib/command.ts
        ];
      };
      # Both bundles read a hand-written file list. As derivations of their own
      # they build in a second, so `release-bundles-check` finds an import that a
      # list misses at the start of the gate, not the release after it.
      review-signal-checker =
        pkgs.runCommandLocal "matrix-review-signal-checker.js" { } ''
          ${bun}/bin/bun build ${review-signal-checker-src}/tools/review-signal-risk.ts --target=bun --outfile="$out"
        '';
      frontend-performance-report =
        pkgs.runCommandLocal "matrix-frontend-performance-report.js" { } ''
          ${bun}/bin/bun build ${frontend-performance-report-src}/tools/frontend-performance-report.ts --target=bun --outfile="$out"
        '';
      # current_exe resolves the release symlink to this package, so the
      # closed Plugin runtime must be beside the real executable too.
      cowboy-controller-postInstall = ''
        mv "$out/bin/cowboy-controller" "$out/bin/cowboy"
        ln -s ${bun}/bin/bun "$out/bin/cowboy-plugin-js"
        mkdir -p "$out/libexec/review-signal-risk"
        : > "$out/libexec/review-signal-risk/bunfig.toml"
        install -m 644 ${review-signal-checker} "$out/libexec/review-signal-risk/checker.js"
        cat >"$out/bin/cowboy-review-signal-risk" <<EOF
        #!${pkgs.runtimeShell}
        cd "$out/libexec/review-signal-risk"
        exec ${pkgs.coreutils}/bin/env -i PATH=${pkgs.git}/bin HOME="$out/libexec/review-signal-risk" XDG_CONFIG_HOME="$out/libexec/review-signal-risk" ${bun}/bin/bun run --config="$out/libexec/review-signal-risk/bunfig.toml" --no-install --no-env-file --no-macros --no-addons "$out/libexec/review-signal-risk/checker.js" "\$@"
        EOF
        chmod +x "$out/bin/cowboy-review-signal-risk"
      '';
      cowboy-controller-deps = craneLib.buildDepsOnly (cowboy-controller-common // {
        cargoVendorDir = cowboy-crane-vendor;
        cargoExtraArgs = cowboy-controller-cargo-args;
        # Only the release graph: no check-mode or test dependencies.
        cargoCheckCommand = "true";
        doCheck = false;
      });
      # Keep the same runnable links in the package and its hermetic check.
      matrix-controller-links = ''
        ln -s cowboy "$out/bin/matrix"
        ln -s matrix-acp-worker "$out/bin/cowboy-acp-worker"
        ln -s matrix-acp-worker "$out/bin/matrix-machine-worker"
        ln -s matrix-codex-app-server "$out/bin/cowboy-codex-app-server"
        test -x "$out/bin/matrix"
        test -x "$out/bin/matrix-machine-worker"
      '';
      cowboy = craneLib.buildPackage (cowboy-controller-common // cowboy-agent-sandbox // {
        cargoVendorDir = cowboy-crane-vendor;
        cargoArtifacts = cowboy-controller-deps;
        cargoExtraArgs = cowboy-controller-cargo-args;
        # Release outputs never rerun the Rust suite: the exact commit already
        # passed `just check` (nextest over the same packages), and the check
        # phase doubled the release build (about 8 of 12 minutes). The hermetic
        # suite stays available as `checks.cowboy-tests` below.
        doCheck = false;
        preBuild = cowboy-controller-preBuild;
        postInstall = cowboy-controller-postInstall;
        postFixup = matrix-controller-links;
        passthru.workerGeneration = worker-generation;
        meta = {
          description = "Drive coding-agent CLIs from anywhere over ACP";
          mainProgram = "cowboy";
        };
      });
      # The hermetic suite keeps nixpkgs' builder and the release's flags.
      cowboy-tests = rustPlatform.buildRustPackage (cowboy-release-cenv // cowboy-agent-sandbox // {
        pname = "cowboy-tests";
        version = "0.1.0";
        src = cowboy-src;
        cargoDeps = cowboy-cargo-deps;
        cargoBuildFlags = builtins.tail (pkgs.lib.splitString " " cowboy-controller-cargo-args);
        cargoTestFlags = [ "-p" "sqlite-observe" "-p" "cowboy" "-p" "matrix-cli" "-p" "matrix-store" "-p" "matrix-server-accounts" "-p" "matrix-server-auth" "-p" "matrix-server-code" "-p" "matrix-server-code-buffers" "-p" "matrix-server-plugins" "-p" "matrix-server-runtime" "-p" "matrix-server-agent-api" "-p" "matrix-server-telemetry" "-p" "matrix-server" "-p" "matrix-wire" ];
        # cowboy-server dev-depends on cowboy-machine, which enables the
        # machine-host tests of the base crate in this build. This one runs a
        # real nested cargo build, which the sandbox (no writable toolchain
        # state) cannot do; it stays covered by just test.
        checkFlags = [
          "--skip"
          "session_workspace::storage::tests::routed_git_worktree_can_be_reused_and_captured_for_cleanup"
        ];
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = [ pkgs.openssl ];
        nativeCheckInputs = [ pkgs.cacert pkgs.gitMinimal pkgs.openssh bun ];
        preBuild = cowboy-controller-preBuild;
        preCheck = ''
          export SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
        '';
        postInstall = cowboy-controller-postInstall;
        postFixup = matrix-controller-links;
      });

      machine-runtime-path = pkgs.lib.makeBinPath (
        [ pkgs.openssh pkgs.gh bun pkgs.python3 ]
        ++ pkgs.lib.optional pkgs.stdenv.isLinux pkgs.iproute2
      );
      cowboy-machine-runtime-path = pkgs.runCommandLocal "cowboy-machine-runtime-path"
        { nativeBuildInputs = [ pkgs.makeWrapper ]; } ''
        makeWrapper ${pkgs.bash}/bin/bash "$out" --prefix PATH : ${machine-runtime-path}
        PATH= "$out" -c 'test "$(command -v ip)" = "${pkgs.iproute2}/bin/ip" && ip -Version'
      '';
      cowboy-machine-common = cowboy-release-cenv // {
        pname = "cowboy-machine";
        version = "0.1.0";
        src = machine-src;
        strictDeps = true;
        nativeBuildInputs = [ pkgs.makeWrapper pkgs.pkg-config ];
        buildInputs = [ pkgs.openssl ];
        cargoVendorDir = cowboy-crane-vendor;
        cargoExtraArgs =
          "--locked --no-default-features --features machine-host -p matrix-cli --bin matrix -p matrix-machine --bin matrix-machine --bin matrix-machine-install --bin matrix-execution-host";
        doCheck = false;
      };
      cowboy-machine-deps = craneLib.buildDepsOnly (cowboy-machine-common // {
        cargoCheckCommand = "true";
      });
      cowboy-machine = craneLib.buildPackage (cowboy-machine-common // {
        cargoArtifacts = cowboy-machine-deps;
        postInstall = ''
          ln -s ${bun}/bin/bun "$out/bin/cowboy-plugin-js"
          # User services have a closed PATH. Supply the connection tool while
          # retaining the OS user's existing gh login and configuration.
          wrapProgram $out/bin/matrix \
            --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.openssh pkgs.gh bun ]}
          wrapProgram $out/bin/matrix-machine \
            --prefix PATH : ${machine-runtime-path}
          ln -s matrix "$out/bin/cowboy"
          ln -s .matrix-wrapped "$out/bin/.cowboy-wrapped"
          ln -s matrix-machine "$out/bin/cowboy-machine"
          ln -s matrix-machine-install "$out/bin/cowboy-machine-install"
          ln -s matrix-execution-host "$out/bin/cowboy-execution-host"
        '';
        meta = {
          description = "Stable Matrix Machine host for detached ACP workers";
          mainProgram = "matrix-machine";
        };
      });

      # Runtime environment cannot enable this writer. Its native build binds
      # the exact clean revision and still requires root profile/floor admission.
      cowboy-machine-writer = assert release-revision != null;
        cowboy-machine.overrideAttrs (_old: {
          pname = "cowboy-machine-writer";
          MATRIX_SESSION_DELETION_WRITER_BUILD = "schema1";
          MATRIX_SESSION_INCARNATION_WRITER_BUILD = "schema1";
          MATRIX_SESSION_DELETION_WRITER_REVISION = release-revision;
        });

      # Immutable private broker fixtures. This is deliberately not a Machine
      # release: its closed metadata must refuse component activation.
      cowboy-deletion-conformance = rustPlatform.buildRustPackage {
        pname = "cowboy-deletion-conformance";
        version = "0.1.0";
        # Production Machine sources omit these fixture-only manifest inputs.
        # Keep them in the conformance closure rather than broadening the host.
        src = pkgs.runCommand "cowboy-deletion-conformance-source" {} ''
          mkdir -p "$out"
          cp -r ${machine-src}/. "$out/"
          chmod -R u+w "$out"
        '';
        cargoDeps = cowboy-cargo-deps;
        nativeBuildInputs = [ pkgs.pkg-config pkgs.python3 ];
        buildInputs = [ pkgs.openssl ];
        doCheck = false;
        buildPhase = ''
          runHook preBuild
          if ! cargo test --offline --locked --release --no-default-features \
            --features machine-host -p matrix-machine --lib --no-run --message-format=json \
            > conformance-build.json; then
            python3 - <<'PY'
          import json, pathlib, sys
          for line in pathlib.Path("conformance-build.json").read_text().splitlines():
              message = json.loads(line).get("message", {})
              if message.get("rendered"):
                  print(message["rendered"], file=sys.stderr)
          PY
            exit 1
          fi
          runHook postBuild
        '';
        installPhase = ''
          runHook preInstall
          mkdir -p "$out/bin" "$out/etc/cowboy-release"
          python3 - "$out" <<'PY'
          import json, pathlib, shutil, sys
          artifacts = [json.loads(line) for line in pathlib.Path("conformance-build.json").read_text().splitlines()]
          executables = [artifact["executable"] for artifact in artifacts
              if artifact.get("reason") == "compiler-artifact"
              and artifact["target"]["name"] == "matrix_machine"
              and artifact["target"]["kind"] == ["lib"]
              and artifact["profile"]["test"] and artifact.get("executable")]
          if len(executables) != 1:
              raise SystemExit("expected exactly one private broker test executable")
          shutil.copy2(executables[0], pathlib.Path(sys.argv[1]) / "bin/cowboy-deletion-conformance-native")
          PY
          cat > "$out/etc/cowboy-release/source.json" <<'JSON'
          ${builtins.toJSON {
            schema = 1;
            component = "cowboy-test";
            lane = "conformance";
            repository = "git@github.com:dravengarden/cowboy.git";
            revision = self.rev or null;
            dirty = !(self ? rev);
            fixture = "session-deletion-private-broker";
            sessionDeletionJournal = { readerSchema = 1; writerSchema = 1; };
          }}
          JSON
          runHook postInstall
        '';
        meta.description = "Nondeployable immutable private Session deletion broker fixtures";
      };

      cowboy-code-adapter-common = {
        pname = "cowboy-code-adapter";
        version = "0.1.0";
        src = code-adapter-src;
        strictDeps = true;
        CFLAGS = "-O1";
        RUSTFLAGS = matrix-rustflags;
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = [ pkgs.openssl ];
        cargoVendorDir = cowboy-crane-vendor;
        cargoExtraArgs =
          "--locked --no-default-features --features code-adapter --bin matrix-code-adapter";
        doCheck = false;
      };
      cowboy-code-adapter-deps = craneLib.buildDepsOnly (cowboy-code-adapter-common // {
        cargoCheckCommand = "true";
      });
      cowboy-code-adapter = craneLib.buildPackage (cowboy-code-adapter-common // {
        cargoArtifacts = cowboy-code-adapter-deps;
        postInstall = ''
          ln -s matrix-code-adapter "$out/bin/cowboy-code-adapter"
        '';
        meta = {
          description = "Filesystem and Git adapter for Matrix Machine";
          mainProgram = "matrix-code-adapter";
        };
      });

      # Independent immutable release tooling for external Plugin publishers
      # such as Cardea. Its SDK validator and Ed25519 tool are closure-pinned.
      cowboy-plugin-pack = rustPlatform.buildRustPackage {
        pname = "cowboy-plugin-pack";
        version = (builtins.fromTOML
          (builtins.readFile ./components/plugin-sdk/Cargo.toml)).package.version;
        src = cowboy-src;
        cargoDeps = cowboy-cargo-deps;
        cargoBuildFlags = [ "-p" "cowboy-plugin-sdk" "--bin" "cowboy-plugin-pack" ];
        cargoTestFlags = [ "-p" "cowboy-plugin-sdk" ];
        nativeBuildInputs = [ pkgs.makeWrapper pkgs.openssh ];
        postFixup = ''
          wrapProgram "$out/bin/cowboy-plugin-pack" --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.openssh ]}
        '';
        meta.mainProgram = "cowboy-plugin-pack";
      };

      zedRuntime = import ./plugins/zed/runtime/default.nix {
        inherit pkgs rustToolchain rustPlatform;
      };
      inherit (zedRuntime) cowboy-zed-adapter cowboy-zed-adapter-portable cowboy-zed-server;
      cowboy-mcp-relay-portable = import ./plugins/claude-code/relay/default.nix {
        inherit pkgs rustToolchain;
      };
      cowboy-agy-relay-portable = import ./plugins/antigravity/relay/default.nix {
        inherit pkgs rustToolchain;
      };
      cowboy-browser-launcher-portable = import ./plugins/machine-browser/runtime/default.nix {
        inherit pkgs rustToolchain;
      };

      release-revision = if self ? rev then self.rev else null;
      ledger-format = builtins.fromJSON (builtins.readFile ./components/store/src/ledger_format.json);
      release-source = lane: bootstrap: {
        schema = 1;
        component = "cowboy";
        inherit lane;
        repository = "git@github.com:dravengarden/cowboy.git";
        revision = release-revision;
        dirty = release-revision == null;
      } // pkgs.lib.optionalAttrs bootstrap { bootstrap = true; };

      # Fully managed NixOS hosts consume stable component profiles instead of
      # embedding these store paths in every system generation. Web is its own
      # zero-restart lane; controller and resident Machine maintenance remain
      # explicit, independently recoverable transactions.
      # The structure and module-layering ratchets over the exact release
      # source. A Controller release depends on it, so a commit that grows a
      # Rust offender or a cycle cannot be built even when just check was
      # skipped (the Web release runs the structure ratchet the same way).
      structure-check-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [
          ./apps/native-shell/tauri/src
          ./tools/check-structure.ts
          ./tools/check-module-layers.ts
          ./tools/lib/command.ts
          ./tools/structure-baseline.json
          ./tools/failure-signals-baseline.json
          ./observability/signal-codes.toml
          ./tools/module-edges-baseline.json
          ./tools/session-mutation-inventory.json
          ./.agents/skills/model-intel/scripts
          (pkgs.lib.fileset.fileFilter (file: file.hasExt "py") ./tools)
          ./migrations/sqlite
          ./components/session-rules/Cargo.toml
          (pkgs.lib.fileset.fileFilter (file:
            file.hasExt "rs" || file.hasExt "ts" || file.hasExt "tsx"
          ) ./src)
          (pkgs.lib.fileset.fileFilter (file:
            file.hasExt "rs" || file.hasExt "ts" || file.hasExt "tsx"
          ) ./components)
          (pkgs.lib.fileset.fileFilter (file:
            file.hasExt "rs" || file.hasExt "ts" || file.hasExt "tsx"
          ) ./web/src)
          (pkgs.lib.fileset.fileFilter (file:
            file.hasExt "rs" || file.hasExt "ts" || file.hasExt "tsx"
          ) ./plugins)
          (pkgs.lib.fileset.fileFilter (file:
            file.hasExt "rs" || file.hasExt "ts" || file.hasExt "tsx"
          ) ./tools)
        ];
      };

      cowboy-structure-check =
        pkgs.runCommand "cowboy-structure-check" {
          src = structure-check-src;
          nativeBuildInputs = [ bun ];
        } ''
          cd "$src"
          bun tools/check-structure.ts
          bun tools/check-module-layers.ts
          bun tools/check-session-mutation-inventory.ts
          bun tools/check-session-rules.ts
          bun tools/check-failure-signals.ts
          touch "$out"
        '';

      frontend-performance-report-src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [
          ./tools/frontend-performance-report.ts
          ./tools/frontend-performance-delivery.ts
          ./tools/lib/command.ts
          ./web/src/services/performanceHistograms.ts
          ./web/src/services/performanceMonitor.ts
          ./web/src/stallContext.ts
          ./web/src/uiResponseLabels.ts
        ];
      };
      # Matrix and Cowboy entry points share the same underlying artifact.
      # Keep the legacy names (including wrapped companion lookup and retained
      # worker paths) intact. Aliases are relative so they resolve in this
      # release root, not in another generation.
      matrix-command-aliases = ''
        for executable in "$out"/bin/cowboy*; do
          test -x "$executable"
          command="''${executable##*/}"
          alias="matrix''${command#cowboy}"
          ln -s "$command" "$out/bin/$alias"
          test -x "$out/bin/$alias"
        done
      '';
      cowboy-controller-release =
        pkgs.runCommand "cowboy-controller-release" { } ''
          test -e ${cowboy-structure-check}
          mkdir -p "$out/bin" "$out/etc/cowboy-release"
          ln -s ${cowboy}/bin/cowboy "$out/bin/cowboy"
          ln -s ${bun}/bin/bun "$out/bin/cowboy-plugin-js"
          ln -s ${vascoPkg}/bin/vasco "$out/bin/vasco"
          mkdir -p "$out/libexec"
          ln -s ${vascoPkg}/share/vasco/vasco.js "$out/libexec/vasco.js"
          install -m 644 ${frontend-performance-report} "$out/libexec/frontend-performance-report.js"
          cat >"$out/bin/cowboy-frontend-performance-report" <<EOF
          #!${pkgs.runtimeShell}
          exec ${bun}/bin/bun "$out/libexec/frontend-performance-report.js" --cowboy "$out/bin/cowboy" "\$@"
          EOF
          chmod +x "$out/bin/cowboy-frontend-performance-report"
          ${pkgs.lib.optionalString pkgs.stdenv.isLinux ''
            ln -s ${matrix-workerd}/bin/workerd "$out/bin/cowboy-workerd"
          ''}
          ${matrix-command-aliases}
          test -x "$out/bin/matrix"
          cat >"$out/etc/cowboy-release/source.json" <<'EOF'
          ${builtins.toJSON ((release-source "controller" false) // {
            # This Controller starts with stored project environments. Once the
            # release a rollback selects declares it too, the deployment opens
            # writes and refuses any release that does not.
            # Reader 2 adds `host-admin`, `access` and `write`.
            projectEnvironments = { readerSchema = 2; };
            # The deployment records the ledger formats that every release it
            # may still activate reads, before a writer of one starts.
            actorLedger = {
              readerSchema = ledger-format.reader;
              writerSchema = ledger-format.writer;
            };
          })}
          EOF
        '';

      # A Web release cannot be built from a commit that grows a structure
      # offender or breaks a web unit test; bundle, tests and structure check
      # run concurrently in Nix.
      cowboy-web-release = pkgs.runCommand "cowboy-web-release" { } ''
        test -e ${cowboy-structure-check}
        test -e ${cowboy-web-check}
        mkdir -p "$out/share/cowboy" "$out/etc/cowboy-release"
        ln -s ${cowboy-web} "$out/share/cowboy/web"
        ln -s cowboy "$out/share/matrix"
        test -d "$out/share/matrix/web"
        cat >"$out/etc/cowboy-release/source.json" <<'EOF'
        ${builtins.toJSON (release-source "web" false)}
        EOF
      '';

      # Resident-only upgrades retain the accepted native executor as well as
      # workers: recovery intentionally preserves every saved executor digest.
      retained-execution-runtime = cowboy-workers.packages.${system}.cowboy-execution-runtime;
      execution-configuration-for = runtime: pkgs.writeText "cowboy-execution.json" (builtins.toJSON {
        schema = 1;
        host_command = "${cowboy-machine}/bin/matrix-execution-host";
        executor = {
          command = "${runtime}/bin/codex";
          sha256 = runtime.executorDigest;
          version = runtime.executorVersion;
        };
        retention = {
          command = "${pkgs.nix}/bin/nix-store";
          closure = "${runtime}";
        };
        # Enters the file view of an isolated session.
        sandbox = "${pkgs.bubblewrap}/bin/bwrap";
      });

      # New environments pin the exact agent CLI their keeper offers; MCP
      # bindings require that identity. Existing environments keep their saved
      # contracts either way.
      pinned-execution-configuration = cli: runtime: pkgs.runCommand "cowboy-execution.json" {
        nativeBuildInputs = [ pkgs.jq ];
      } ''
        digest="$(${pkgs.coreutils}/bin/sha256sum ${cli}/bin/cowboy)"
        jq --arg command "${cli}/bin/cowboy" \
          --arg sha256 "''${digest%% *}" --arg version "${cli.version}" \
          '. + {agent_cli: {command: $command, sha256: $sha256, version: $version}}' \
          ${execution-configuration-for runtime} > "$out"
      '';
      execution-configuration = pinned-execution-configuration cowboy-machine execution-runtime;
      # Resident-only releases pin the accepted retained bundle's CLI, never the
      # newer resident build.
      retained-execution-configuration =
        pinned-execution-configuration retained-worker-package retained-execution-runtime;

      retained-worker-bundle = cowboy-workers.packages.${system}.cowboy-machine-release;
      retained-worker-package = cowboy-workers.packages.${system}.cowboy;
      retained-worker-interface-drift = import ./nix/retained-worker-interface.nix {
        current = ./.;
        prior = cowboy-workers.outPath;
        files = [
          "Cargo.toml"
          "Cargo.lock"
          "components/store/Cargo.toml"
          "components/wire/Cargo.toml"
          "components/plugin-sdk/Cargo.toml"
          "components/provider-sdk/Cargo.toml"
        ];
        directories = [
          "components/wire/src"
          "components/plugin-sdk/src"
          "components/provider-sdk/src"
        ];
      };
      retained-worker-interface-compatible = retained-worker-interface-drift == { };
      # Deliberate interface changes awaiting a separately accepted worker pin
      # may pass the developer gate, never the host-only release assertion.
      # Bind the exception to the exact pin AND file contents: any further
      # edit, new drift or stale exception must fail the check.
      retained-worker-interface-report =
        let
          actual = {
            pin = cowboy-workers.rev;
            files = retained-worker-interface-drift;
          };
          pending = builtins.fromJSON (builtins.readFile ./nix/retained-worker-interface-pending.json);
        in
        if retained-worker-interface-compatible && pending == null then
          actual // { status = "compatible"; }
        else if !retained-worker-interface-compatible && pending != null
          && pending.pin == actual.pin && pending.files == actual.files
          && builtins.isString pending.change && pending.change != ""
        then actual // { status = "expected_pending_worker_advance"; inherit (pending) change; }
        else throw "retained_worker_interface_unexpected: ${builtins.toJSON actual}; pending: ${builtins.toJSON pending}";
      cowboy-retained-worker-interface = pkgs.runCommandLocal "cowboy-retained-worker-interface" {
        passthru.report = retained-worker-interface-report;
        # Force the report during derivation evaluation too.
        report = builtins.toJSON retained-worker-interface-report;
      } "printf '%s\n' \"$report\" > $out";
      machine-release = bootstrap: retain-workers: writer:
        assert !(writer && bootstrap);
        let
          native-machine = if writer then cowboy-machine-writer else cowboy-machine;
          execution-config = if retain-workers then retained-execution-configuration else execution-configuration;
        in
        pkgs.runCommand
          (if writer then (if retain-workers then "cowboy-machine-writer-host-release" else "matrix-machine-writer-release") else if bootstrap then "cowboy-machine-bootstrap-release" else "cowboy-machine-release")
          { nativeBuildInputs = [ pkgs.makeWrapper ]; } ''
        test -e ${worker-registry-check}
        mkdir -p "$out/bin" "$out/libexec" "$out/etc/cowboy-release"
        ln -s ${native-machine}/bin/cowboy-machine \
          "$out/libexec/cowboy-machine"
        # Writer admission resolves the native executable this way and refuses
        # startup without it, so refuse the build instead.
        launcher="$(readlink -f "$out"/libexec/*)"
        native="$(dirname "$launcher")/.$(basename "$launcher")-wrapped"
        test -f "$native" && test ! -L "$native" && test -x "$native"
        ${
          if bootstrap then
            ''makeWrapper "$out/libexec/cowboy-machine" "$out/bin/cowboy-machine" \
              --set MATRIX_DEFAULT_EXECUTION_CONFIG ${execution-config}''
          else
            ''makeWrapper "$out/libexec/cowboy-machine" "$out/bin/cowboy-machine" \
              --set MATRIX_DEFAULT_EXECUTION_CONFIG ${execution-config} \
              --add-flags "--desired-generation ${if retain-workers then retained-worker-package.workerGeneration else worker-generation}"''
        }
        # Registration finds companions beside the native current_exe. Keep
        # both the native executable and its wrapper in this complete bundle.
        cp ${cowboy-machine}/bin/cowboy-machine-install \
          "$out/bin/cowboy-machine-install"
        cp ${cowboy-machine}/bin/cowboy-execution-host \
          "$out/bin/cowboy-execution-host"
        cp ${cowboy-machine}/bin/.cowboy-wrapped "$out/bin/.cowboy-wrapped"
        makeWrapper "$out/bin/.cowboy-wrapped" "$out/bin/cowboy" \
          --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.openssh pkgs.gh bun ]}
        ${if retain-workers then ''
          for command in cowboy-plugin-js cowboy-acp-worker cowboy-codex-app-server cowboy-code-adapter cowboy-zed-adapter cowboy-zed-server; do
            ln -s ${retained-worker-bundle}/bin/"$command" "$out/bin/$command"
          done
          cp ${retained-worker-bundle}/etc/cowboy-release/source.json \
            "$out/etc/cowboy-release/retained-worker-source.json"
        '' else ''
          ln -s ${bun}/bin/bun "$out/bin/cowboy-plugin-js"
          ln -s ${cowboy}/bin/cowboy-acp-worker "$out/bin/cowboy-acp-worker"
          ln -s ${cowboy}/bin/cowboy-codex-app-server \
            "$out/bin/cowboy-codex-app-server"
          ln -s ${cowboy-code-adapter}/bin/cowboy-code-adapter \
            "$out/bin/cowboy-code-adapter"
          ln -s ${cowboy-zed-adapter}/bin/cowboy-zed-adapter \
            "$out/bin/cowboy-zed-adapter"
          ln -s ${cowboy-zed-server}/bin/cowboy-zed-server \
            "$out/bin/cowboy-zed-server"
        ''}
        ${matrix-command-aliases}
        for command in matrix matrix-machine matrix-acp-worker matrix-machine-install; do
          test -x "$out/bin/$command"
        done
        machine_help="$(${cowboy-machine}/bin/cowboy-machine --help)"
        printf '%s\n' "$machine_help" \
          | ${pkgs.gnugrep}/bin/grep -F -- '--socket' >/dev/null
        if printf '%s\n' "$machine_help" \
          | ${pkgs.gnugrep}/bin/grep -F -- '--compat-socket' >/dev/null; then
          echo "cowboy-machine still exposes retired --compat-socket" >&2
          exit 1
        fi
        cat >"$out/etc/cowboy-release/source.json" <<'EOF'
        ${builtins.toJSON ((release-source "machine" bootstrap) // {
          workerGeneration = if retain-workers then retained-worker-package.workerGeneration else cowboy.workerGeneration;
          sessionDeletionJournal = {
            readerSchema = 1;
            writerSchema = if writer then 1 else 0;
          };
          # Every build reads and validates the incarnation namespace; only the
          # dedicated writer release writes it, behind its own root floor.
          sessionIncarnations = {
            readerSchema = 1;
            writerSchema = if writer then 1 else 0;
          };
        })}
        EOF
      '';
      # The Machine release matrix: one row per published output. `bootstrap`
      # selects the read-only first-install input, `retainWorkers` reuses the
      # pinned worker bundle (and so requires the retained worker interface to
      # be byte-identical), `writer` selects the active-writer Machine, and
      # `check` puts the row in `nix flake check` (a writer row needs a clean
      # revision, so it is built at release time instead). A Machine with an
      # installed deletion writer takes a writer row for every release: the
      # host row for a resident fix, the other to advance its workers. The
      # variants are not interchangeable: ordinary and bootstrap artifacts stay
      # read-only, and retiring a row is a separately accepted migration
      # (docs/compatibility-exits.md).
      machine-release-matrix = {
        cowboy-machine-release = { bootstrap = false; retainWorkers = false; writer = false; check = true; };
        cowboy-machine-host-release = { bootstrap = false; retainWorkers = true; writer = false; check = true; };
        cowboy-machine-bootstrap-release = { bootstrap = true; retainWorkers = false; writer = false; check = true; };
        cowboy-machine-host-bootstrap-release = { bootstrap = true; retainWorkers = true; writer = false; check = true; };
        cowboy-machine-writer-host-release = { bootstrap = false; retainWorkers = true; writer = true; check = false; };
        matrix-machine-writer-release = { bootstrap = false; retainWorkers = false; writer = true; check = false; };
      };
      machine-releases = pkgs.lib.mapAttrs (name: cell:
        let
          release = machine-release cell.bootstrap cell.retainWorkers cell.writer;
        in
        assert builtins.attrNames cell == [ "bootstrap" "check" "retainWorkers" "writer" ];
        if cell.retainWorkers then assert retained-worker-interface-compatible; release else release
      ) machine-release-matrix;
      machine-release-checks = pkgs.lib.filterAttrs
        (name: _: machine-release-matrix.${name}.check) machine-releases;

      cowboy-source-boundary = pkgs.runCommand "cowboy-source-boundary" { } ''
        test ! -e ${cowboy-src}/docs
        test ! -e ${cowboy-src}/web/public
        test -e ${cowboy-src}/web/src/protocol.ts
        test -e ${cowboy-src}/contracts/code-buffer-client.fixture.json
        test -e ${cowboy-src}/contracts/code-buffer-sync.fixture.json
        test -e ${cowboy-src}/contracts/code-buffer-sync-budget.fixture.json
        test -e ${cowboy-src}/contracts/code-buffer-navigation.fixture.json
        test -e ${cowboy-src}/contracts/code-buffer-destination.fixture.json
        test -e ${cowboy-src}/components/provider-sdk/Cargo.toml
        test -e ${cowboy-src}/components/plugin-sdk/Cargo.toml
        test -d ${cowboy-src}/components/plugin-sdk/testdata
        test -e ${cowboy-src}/plugins/codex/provider.json
        test -e ${cowboy-src}/plugins/zed/plugin.json
        test -e ${cowboy-src}/plugins/zed/adapter/fixtures/content.json
        test -e ${cowboy-src}/plugins/zed/adapter/fixtures/text.json
        test ! -e ${cowboy-src}/plugins/zed/adapter/src/main.rs
        test -e ${cowboy-src}/components/store/build.rs
        test -e ${cowboy-src}/plugins/grok/host.json
        test -e ${cowboy-src}/plugins/grok/collector/index.js
        test -e ${cowboy-src}/plugins/grok/collector/portable-account.json
        test -e ${cowboy-src}/plugins/codex/collector/portable-account.json
        test ! -e ${cowboy-src}/plugins/grok/ui/index.js
        test -e ${cowboy-src}/examples/authentication/password/host.json
        test -e ${cowboy-src}/examples/authentication/password/plugin.json
        test -e ${cowboy-src}/examples/authentication/password/authentication.json
        test -e ${cowboy-src}/examples/authentication/passkey/plugin.json
        test -e ${cowboy-src}/examples/authentication/passkey/authentication.json
        test -e ${cowboy-src}/examples/authentication/google/host.json
        test ! -e ${cowboy-src}/examples/authentication/google/ui/index.js
        test ! -e ${cowboy-src}/examples/authentication/README.md
        test ! -e ${cowboy-src}/components/provider-runtime/lock.json
        test -e ${machine-src}/components/provider-sdk/Cargo.toml
        test -e ${machine-src}/components/plugin-sdk/Cargo.toml
        test -d ${machine-src}/components/plugin-sdk/testdata
        test -e ${machine-src}/components/wire/Cargo.toml
        test -e ${machine-src}/components/store/build.rs
        test -e ${machine-src}/components/store/src/first_party_sources.rs
        test -e ${machine-src}/src/plugin_process.rs
        test -e ${machine-src}/components/wire/src/provider_account.rs
        test -e ${machine-src}/components/wire/src/provider_account/portable_contract.rs
        test -e ${machine-src}/src/cgroup/containment/linux.rs
        test -e ${machine-src}/src/code_buffer_read/content.rs
        test -e ${machine-src}/src/code_buffer_read/text.rs
        test -e ${machine-src}/plugins/zed/adapter/fixtures/content.json
        test -e ${machine-src}/plugins/zed/adapter/fixtures/text.json
        test ! -e ${machine-src}/plugins/zed/adapter/src/main.rs
        test ! -e ${machine-src}/contracts/code-buffer-sync.fixture.json
        test ! -e ${machine-src}/contracts/code-buffer-sync-budget.fixture.json
        test ! -e ${machine-src}/contracts/code-buffer-navigation.fixture.json
        test ! -e ${machine-src}/contracts/code-buffer-destination.fixture.json
        test -e ${machine-src}/plugins/grok/provider.json
        test ! -e ${machine-src}/components/provider-runtime/lock.json
        test -e ${code-adapter-src}/components/provider-sdk/Cargo.toml
        test -e ${code-adapter-src}/components/plugin-sdk/Cargo.toml
        test ! -e ${code-adapter-src}/components/wire/src/provider_account.rs
        test ! -e ${code-adapter-src}/providers
        test -e ${machine-src}/src/provider/deepseek_cache.rs
        test -e ${machine-src}/components/store/src/plugin_runtime_args.rs
        test -e ${machine-src}/plugins/grok/host.json
        test -e ${machine-src}/src/provider/deepseek_context.rs
        test -e ${machine-src}/components/machine/src/machine_plugins.rs
        test -e ${machine-src}/components/machine/src/machine_plugins/operations.rs
        test -e ${machine-src}/components/machine/src/machine_plugins/operations/installations.rs
        test -e ${machine-src}/components/machine/src/machine_plugins/operations/lease.rs
        test -e ${machine-src}/components/store/src/operation_budget.rs
        test -e ${machine-src}/src/owned_json.rs
        test -e ${machine-src}/components/wire/src/machine_protocol/plugin_step.rs
        test -e ${machine-src}/components/wire/src/machine_protocol/plugin_recovery.rs
        test -e ${machine-src}/components/wire/src/machine_protocol/installation_revision.rs
        test -e ${machine-src}/components/store/src/provider_behavior.rs
        test -e ${machine-src}/src/provider_catalog.rs
        test -e ${machine-src}/components/machine/src/provider_usage_spool.rs
        test -e ${machine-src}/components/store/src/session_workspace.rs
        test -e ${machine-src}/components/store/src/session_workspace/storage.rs
        test -e ${machine-src}/src/durable_state.rs
        test -e ${machine-src}/components/machine/src/machine_broker/deletions.rs
        test -e ${machine-src}/src/session_deletion_admission.rs
        test -e ${machine-src}/src/session_deletion_admission/reader_floor.rs
        test -e ${machine-src}/src/component_proof.rs
        test -e ${machine-src}/components/cli/src/machine_install/signed_bootstrap.rs
        test -e ${machine-src}/components/cli/src/machine_install/bootstrap_probe.rs
        test ! -e ${cowboy}/bin/cowboy-machine
        test ! -e ${cowboy}/bin/cowboy-machine-install
        test -x ${cowboy}/bin/cowboy-codex-app-server
        test -x ${cowboy}/bin/cowboy-plugin-js
        test -x ${cowboy-machine}/bin/cowboy-machine
        test -x ${cowboy-machine}/bin/cowboy-machine-install
        test -x ${cowboy-machine}/bin/cowboy
        test -x ${cowboy-machine}/bin/cowboy-plugin-js
        test -x ${cowboy-code-adapter}/bin/cowboy-code-adapter
        touch "$out"
      '';

      cowboy-zed-integration = pkgs.runCommand "cowboy-zed-integration" {
        nativeBuildInputs = [ pkgs.coreutils pkgs.jq pkgs.netcat-openbsd ];
      } ''
        runtime="$TMPDIR/cowboy-zed"
        export HOME="$runtime/home"
        export XDG_CACHE_HOME="$runtime/cache"
        export XDG_CONFIG_HOME="$runtime/config"
        export XDG_DATA_HOME="$runtime/data"
        export XDG_STATE_HOME="$runtime/state"
        mkdir -p "$HOME" "$XDG_CACHE_HOME" "$XDG_CONFIG_HOME" \
          "$XDG_DATA_HOME" "$XDG_STATE_HOME"
        ${cowboy-zed-adapter}/bin/cowboy-zed-adapter serve \
          --socket "$runtime/adapter.sock" \
          --zed-server ${cowboy-zed-server}/bin/cowboy-zed-server \
          --state-dir "$runtime/state" &
        adapter_pid=$!
        trap 'kill "$adapter_pid" 2>/dev/null || true; wait "$adapter_pid" 2>/dev/null || true' EXIT

        ${cowboy-zed-adapter}/bin/cowboy-zed-adapter probe \
          --socket "$runtime/adapter.sock" --wait-ms 30000 >/dev/null
        printf '%s\n' \
          '{"type":"openWorktree","path":"${./.}","trusted":true}' \
          | nc -N -U "$runtime/adapter.sock" \
          | jq -e '.type == "worktree" and .state == "ready" and .leases == 1' \
          >/dev/null
        printf '%s\n' \
          '{"type":"openBuffer","worktree":"${./.}","path":"Cargo.toml","leaseId":"nix-integration"}' \
          | nc -N -U "$runtime/adapter.sock" \
          | jq -e '.type == "buffer" and .path == "Cargo.toml" and .leases == 1' \
          >/dev/null
        printf '%s\n' \
          '{"type":"closeBuffer","worktree":"${./.}","path":"Cargo.toml","leaseId":"nix-integration"}' \
          | nc -N -U "$runtime/adapter.sock" \
          | jq -e '.type == "buffer" and .path == "Cargo.toml" and .leases == 0' \
          >/dev/null
        printf '%s\n' \
          '{"type":"closeWorktree","path":"${./.}"}' \
          | nc -N -U "$runtime/adapter.sock" \
          | jq -e '.type == "worktree" and .leases == 0' >/dev/null
        touch "$out"
      '';
      # Both public spellings point at exactly one derivation. This includes
      # the host-only releases and their retained-worker interface assertion.
      withMatrixNames = outputs: outputs // pkgs.lib.mapAttrs'
        (name: value: pkgs.lib.nameValuePair
          (pkgs.lib.replaceStrings [ "cowboy" ] [ "matrix" ] name) value)
        (pkgs.lib.filterAttrs (name: _: name == "cowboy" || pkgs.lib.hasPrefix "cowboy-" name) outputs);
    in
    {
      packages.${system} = withMatrixNames ({
        cowboy-execution-runtime = execution-runtime;
        inherit cowboy-cargo-deps cowboy-sandbox-runtime cowboy-sandbox-supervisor;
        default = cowboy;
        cowboy = cowboy;
        cowboy-machine = cowboy-machine;
        # The exact filtered source trees used by the release packages.
        # `just release-sources-check` type-checks inside them, including the
        # Plugin pack's SDK tests, so a missing module or embedded fixture
        # fails the gate rather than a release build.
        cowboy-machine-src = pkgs.runCommandLocal "cowboy-machine-src" { } "ln -s ${machine-src} $out";
        cowboy-code-adapter-src = pkgs.runCommandLocal "cowboy-code-adapter-src" { } "ln -s ${code-adapter-src} $out";
        matrix-review-signal-checker = review-signal-checker;
        matrix-frontend-performance-report = frontend-performance-report;
        cowboy-plugin-pack-src = pkgs.runCommandLocal "cowboy-plugin-pack-src" { } "ln -s ${cowboy-src} $out";
        cowboy-deletion-conformance = cowboy-deletion-conformance;
        cowboy-code-adapter = cowboy-code-adapter;
        cowboy-plugin-pack = cowboy-plugin-pack;
        cowboy-zed-adapter = cowboy-zed-adapter;
        cowboy-zed-adapter-portable = cowboy-zed-adapter-portable;
        cowboy-zed-server = cowboy-zed-server;
        cowboy-mcp-relay-portable = cowboy-mcp-relay-portable;
        cowboy-agy-relay-portable = cowboy-agy-relay-portable;
        cowboy-browser-launcher-portable = cowboy-browser-launcher-portable;
        cowboy-web = cowboy-web;
        # Optional local conformance tool, never part of a product runtime.
        cowboy-idb-test-browser = pkgs.firefox;
        # Second engine for the same isolated runner (Blink).
        cowboy-chromium-test-browser = pkgs.chromium;
        cowboy-controller-release = cowboy-controller-release;
        cowboy-web-release = cowboy-web-release;
        matrix-cli = cowboy // { meta = cowboy.meta // { mainProgram = "matrix"; }; };
        matrix-machine-worker = cowboy // { meta = cowboy.meta // { mainProgram = "matrix-machine-worker"; }; };
      } // machine-releases);

      # `cowboy-tests` runs the Rust tests hermetically in `nix flake check`;
      # the release package itself skips them (see `cowboy`). cowboy-web's
      # build runs TypeScript checking before Vite. Developer lint/test policy
      # is enforced by `just check` before a commit reaches a release.
      checks.${system} = withMatrixNames ({
        inherit cowboy-tests cowboy-retained-worker-interface;
        inherit cowboy cowboy-machine cowboy-code-adapter cowboy-source-boundary
          cowboy-web cowboy-web-check cowboy-controller-release cowboy-web-release
          cowboy-zed-integration cowboy-zed-adapter cowboy-zed-server;
        cowboy-worker-registry-input = worker-registry-check;
      } // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
        inherit cowboy-machine-runtime-path;
      } // machine-release-checks);

      # Android native-shell builds on Linux. The Rust and Tauri CLI versions
      # come from apps/native-shell/toolchain.json, so the shell cannot drift
      # from the Apple pins. The Android SDK/NDK stay owned by Android Studio's
      # SDK Manager (ANDROID_HOME, NDK_HOME); the builder verifies their exact
      # versions instead of vendoring them into Nix.
      devShells.${system} = {
      native-android = let
        nativeToolchain = builtins.fromJSON
          (builtins.readFile ./apps/native-shell/toolchain.json);
        androidRust = pkgs.rust-bin.stable.${nativeToolchain.rust}.minimal.override {
          targets = map (abi: abi.rustTarget) nativeToolchain.android.abis;
        };
        # nixpkgs trails the pinned CLI; build the exact crates.io release with
        # its published lockfile. Update both hashes with the toolchain pin.
        # crates.io's download API rejects Nix fetchers (see
        # staticCratesVendorPatch), so read the immutable static CDN directly.
        tauriCliSrc = pkgs.runCommand "tauri-cli-${nativeToolchain.tauriCli}-source" {
          crate = pkgs.fetchurl {
            url = "https://static.crates.io/crates/tauri-cli/tauri-cli-${nativeToolchain.tauriCli}.crate";
            hash = "sha256-egi/UZV6rXtGJ2ukJCsu3rgLavritCuVR/m5rkhdtGU=";
          };
        } ''
          mkdir "$out"
          tar -xzf "$crate" -C "$out" --strip-components=1
        '';
        tauriCli = rustPlatform.buildRustPackage {
          pname = "tauri-cli";
          version = nativeToolchain.tauriCli;
          src = tauriCliSrc;
          cargoDeps = rustPlatform.fetchCargoVendor {
            pname = "tauri-cli";
            version = nativeToolchain.tauriCli;
            src = tauriCliSrc;
            hash = "sha256-W2I0ow2XpgzUW02IHGZwK0l7RedS2UYXpeG4+jPSxVw=";
            preBuild = staticCratesVendorPatch;
          };
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.openssl pkgs.bzip2 pkgs.xz pkgs.zstd ];
          doCheck = false;
        };
      in pkgs.mkShell {
        MATRIX_NATIVE_ANDROID_SHELL = "1";
        JAVA_HOME = "${pkgs.jdk21}/lib/openjdk";
        nativeBuildInputs = [
          androidRust
          tauriCli
          pkgs.jdk21
          bun
          pkgs.python3
          pkgs.git
          pkgs.gnutar
          pkgs.just
          pkgs.jq
          pkgs.unzip
        ];
        shellHook = ''
          echo "cowboy native-android shell — $(rustc --version), $(cargo tauri --version)"
        '';
      };

      default = pkgs.mkShell (cowboy-agent-sandbox // {
        # See the controller package note above. This only affects C build
        # scripts; rustc keeps the profile selected by Cargo.
        CFLAGS = "-O1";
        # Rust toolchain plus opt-in sccache, and the frontend toolchain
        # (Cowboy's pinned Bun; node 24 remains for the Agent Plugin launchers,
        # which run on Node in production and are tested on it).
        ZION_SOURCE_DEFAULT = "${zion}";
        MATRIX_BUN_VERSION = bun.version;
        MATRIX_NODE_VERSION = cowboy-nodejs.version;
        # Read by tools/visual-test.ts (see visualBrowsers above).
        PLAYWRIGHT_BROWSERS_PATH = visualBrowsers;
        PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS = "true";
        MATRIX_VISUAL_PLAYWRIGHT = "${pkgs.playwright-test}/lib/node_modules";
        MATRIX_VISUAL_FONTS = visualFonts;
        # tikv-jemalloc-sys links this instead of building jemalloc in every
        # build directory (see cowboy-dev-jemalloc).
        JEMALLOC_OVERRIDE = "${cowboy-dev-jemalloc}/lib/libjemalloc_pic.a";
        # Match the Rust packages' OpenSSL inputs even when the caller has no
        # inherited developer environment (for example a remote executor).
        buildInputs = [ pkgs.openssl ];
        nativeBuildInputs = with pkgs; [
          pkg-config
          developmentRust
          wild
          sccache
          cargo-nextest
          cargo-deny
          cargo-machete
          brotli
          curl
          git
          nix
          gnutar
          gzip
          just
          jq
          go
          imagemagick
          (python3.withPackages (ps: [ ps.numpy ps.scipy ]))
          util-linux
          iproute2
          # `assert_process_stopped` reads process state with `ps`. A host that
          # happens to have procps on PATH hid this; the pinned shell must
          # declare it or four owned-runtime teardown tests abort on ENOENT.
          procps
          # Claude's PDF reads use pdfinfo and pdftoppm where they run; the
          # native-local baseline and the remote target both find them here.
          poppler-utils
        ] ++ [ bun cowboy-nodejs cowboy-sandbox-runtime vascoPkg ];

        shellHook = ''
          case " ''${RUSTFLAGS:-} " in
            *" curve25519_dalek_backend="*) ;;
            *) export RUSTFLAGS="''${RUSTFLAGS:+''$RUSTFLAGS }"${pkgs.lib.escapeShellArg matrix-rustflags} ;;
          esac
          # cargo of the new system starts from the build of main. See next/tools/warm.py.
          warm=$(git rev-parse --show-toplevel 2>/dev/null)/next/tools/bin
          if [ -x "$warm/cargo" ]; then export PATH="$warm:$PATH"; fi
          echo "matrix dev shell — rust + optional sccache + bun + sandbox runtime"
          sccache --version >/dev/null 2>&1 && echo "sccache: $(sccache --version)"
          echo "bun $(bun --version 2>/dev/null)"
        '';
      });
      };
    };
}
