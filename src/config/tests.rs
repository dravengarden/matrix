use super::*;

#[test]
fn a_missing_config_file_can_be_created_with_its_observed_revision() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("service.toml");
    let view = editable(Scope::Service, &path).unwrap();
    assert_eq!(view["values"]["schema"], 1);
    patch(
        Scope::Service,
        &path,
        view["revision"].as_str().unwrap(),
        &serde_json::json!({"plugins.auto_update_idle_sessions":false}),
    )
    .unwrap();
    assert_ne!(
        editable(Scope::Service, &path).unwrap()["revision"],
        view["revision"]
    );
    assert!(
        check_text(
            Scope::Service,
            &std::fs::read_to_string(path).unwrap(),
            None
        )
        .is_valid()
    );
}

fn codes(report: &Report) -> Vec<&'static str> {
    report
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn every_typed_key_matches_a_declared_field_of_its_kind() {
    fn assert_key<T: FromValue>(key: &Key<T>) {
        let field = key
            .scope
            .fields()
            .iter()
            .find(|field| field.key == key.path)
            .unwrap_or_else(|| panic!("{} is not declared", key.path));
        assert!(
            T::from_value(&field.default).is_some(),
            "{} has a key type that does not match its kind",
            key.path
        );
        // Reading through the typed key never panics.
        let _ = Config::defaults(key.scope).get(key);
    }
    assert_key(&schema::PLUGIN_GENERATION_RETENTION_INTERVAL);
    assert_key(&schema::PLUGIN_URGENT_RETENTION_COOLDOWN);
    assert_key(&schema::PLUGIN_REPIN_DORMANT_SESSIONS);
    assert_key(&schema::PLUGIN_REPIN_DORMANT_AFTER);
    assert_key(&schema::PLUGIN_AUTO_UPDATE_IDLE_SESSIONS);
    assert_key(&schema::PLUGIN_AUTO_UPDATE_IDLE_AFTER);
    assert_key(&schema::SESSIONS_RECLAIM_ON_CAPACITY);
    assert_key(&schema::SESSIONS_RECLAIM_MIN_IDLE);
    assert_key(&schema::SESSIONS_CACHE_PRESERVING_OPTIONS);
    assert_key(&schema::SESSIONS_CACHE_BREAKING_OPTIONS);
    assert_key(&schema::ACCOUNT_MACHINE_BROWSER);
    assert_key(&schema::BROWSERS_DEFAULT_MACHINE);
    assert_key(&schema::BROWSERS_STANDALONE);
    assert_key(&schema::PROJECTS_PICKER_HIDDEN);
    assert_key(&schema::DOC_TRANSLATION_MACHINE_ORDER);
    assert_key(&schema::CAPABILITIES_COMMANDS);
    assert_key(&schema::CAPABILITIES_SUBAGENTS);
    assert_key(&schema::CAPABILITIES_SWARM);
    assert_key(&schema::CAPABILITIES_WORKFLOWS);
    assert_key(&schema::CAPABILITIES_CODE_READS);
    assert_key(&schema::CAPABILITIES_CODE_EXTRAS);
    assert_key(&schema::CAPABILITIES_POST_EDIT_OBSERVE);
    assert_key(&schema::CAPABILITIES_POST_EDIT_INJECT);
    assert_key(&schema::EXPERIMENTS_ENABLED);
    assert_key(&schema::EXPERIMENTS_MAX_ACTIVE);
    assert_key(&schema::EXPERIMENTS_AI_CONTROL_POLICY);
    assert_key(&schema::EXPERIMENTS_FACTS_RETENTION_DAYS);
    assert_key(&schema::EXPERIMENTS_HARD_MIN_SESSIONS_PER_ARM);
    assert_key(&schema::EXPERIMENTS_HARD_MIN_DAYS);
    assert_key(&schema::EXPERIMENTS_HARD_SRM_ALPHA);
    assert_key(&schema::EVALS_MODE);
    assert_key(&schema::EVALS_RAW_RETENTION_DAYS);
    assert_key(&schema::DEVICE_MAX_SESSIONS);
    assert_key(&schema::DEVICE_DRAINING);
    assert_key(&schema::DEVICE_BROWSER_IPV4_ONLY);
    assert_key(&schema::DEVICE_BROWSER_IPV4_PER_UNIT);
    assert_key(&schema::DEVICE_CONTROLLER_PROBE_TIMEOUT);
    assert_key(&schema::DEVICE_DISK_LOW_WATERMARK);
    assert_key(&schema::DEVICE_ARTIFACT_CACHE_UNREFERENCED_AFTER);
    assert_key(&schema::DEVICE_HEARTBEAT_GAP_SAMPLER);
    assert_key(&schema::DEVICE_FILE_BUFFERS_ENABLED);
    assert_key(&schema::DEVICE_FILE_BUFFERS_MAX_FILE_SIZE);
    assert_key(&schema::DEVICE_FILE_BUFFERS_EXCLUDED);
    assert_key(&schema::DEVICE_FILE_BUFFERS_CACHE_MAX_BYTES);
    assert_key(&schema::DEVICE_FILE_BUFFERS_CACHE_MAX_AGE);
    assert_key(&schema::DEVICE_FILE_BUFFERS_TARGET_TEMP_MAX_AGE);
    assert_key(&schema::DEVICE_BROWSER_MAX_INSTANCES);
    assert_key(&schema::DEVICE_BROWSER_MEMORY_MAX);
    assert_key(&schema::DEVICE_BROWSER_MEMORY_HIGH);
    assert_key(&schema::DEVICE_BROWSER_MEMORY_INITIAL);
    assert_key(&schema::DEVICE_BROWSER_SESSION_RESERVE);
    assert_key(&schema::DEVICE_BROWSER_MEMORY_RESERVE);
    assert_key(&schema::DEVICE_BROWSER_CPU_QUOTA);
    assert_key(&schema::DEVICE_BROWSER_TASKS_MAX);
    assert_key(&schema::DEVICE_BROWSER_HIBERNATE_AFTER);
    assert_key(&schema::DEVICE_BROWSER_MAX_RUNTIME);
    assert_key(&schema::DEVICE_BROWSER_PROFILE_MAX_BYTES);
    assert_key(&schema::DEVICE_BROWSER_INSTANCE_MAX_BYTES);
    assert_key(&schema::DEVICE_BROWSER_SNAPSHOT_INTERVAL);
    assert_key(&schema::DEVICE_BROWSER_STAGING_MAX_BYTES);
    assert_key(&schema::DEVICE_BROWSER_MAX_WIDTH);
    assert_key(&schema::DEVICE_BROWSER_MAX_HEIGHT);
    assert_key(&schema::AUTOMATIONS_ENABLED);
    assert_key(&schema::AUTOMATIONS_MIN_INTERVAL);
    assert_key(&schema::AUTOMATIONS_MANUAL_RUN_MIN_INTERVAL);
    assert_key(&schema::AUTOMATIONS_MAX_PER_OWNER);
    assert_key(&schema::AUTOMATIONS_MAX_CONCURRENT_RUNS);
    assert_key(&schema::AUTOMATIONS_MAX_CONCURRENT_PER_ACCOUNT);
    assert_key(&schema::AUTOMATIONS_DEFAULT_TIMEOUT);
    assert_key(&schema::AUTOMATIONS_MAX_TIMEOUT);
    assert_key(&schema::AUTOMATIONS_MAX_CONSECUTIVE_FAILURES);
    assert_key(&schema::AUTOMATIONS_RUN_LEDGER_RETENTION);
    assert_key(&schema::AUTOMATIONS_MAX_PENDING_REVISIONS);
    assert_key(&schema::AUTOMATIONS_MAX_RETAINED_REVISIONS);
    assert_key(&schema::AUTOMATIONS_MAX_REVISION_STORAGE_BYTES);
    assert_key(&schema::AUTOMATIONS_MAX_ARTIFACT_STORAGE_BYTES);
    assert_key(&schema::DEVICE_AUTOMATIONS_ENABLED);
    assert_key(&schema::DEVICE_AUTOMATIONS_MAX_CONCURRENT_RUNS);
    assert_key(&schema::DEVICE_AUTOMATIONS_MEMORY_RESERVE);
    assert_key(&schema::DEVICE_AUTOMATIONS_PREFLIGHT_MEMORY_MAX);
    assert_key(&schema::DEVICE_AUTOMATIONS_PREFLIGHT_CPU_QUOTA);
    assert_key(&schema::DEVICE_AUTOMATIONS_PREFLIGHT_TASKS_MAX);
    assert_key(&schema::DEVICE_AUTOMATIONS_MAX_STORAGE_BYTES);
    assert_key(&schema::DEVICE_AUTOMATIONS_MAX_STORAGE_INODES);
}

#[test]
fn capability_exposure_selectors_use_exact_provider_ids_and_modes() {
    let check = |selectors: &[&str]| {
        check_text(
            Scope::Service,
            &format!("schema = 1\n[capabilities]\ncommands = {selectors:?}\n"),
            None,
        )
        .is_valid()
    };
    let longest = format!("a{}:native", "-".repeat(63));
    assert!(check(&[
        "*:*",
        "*:remote",
        "codex-deepseek:*",
        "antigravity:remote",
        "grok:native",
        "1:remote",
        &longest,
    ]));
    let too_long = format!("{}:native", "a".repeat(65));
    for invalid in [
        "codex",
        ":remote",
        "codex:",
        "codex:REMOTE",
        "codex:local",
        "codex:native:remote",
        "Codex:native",
        "codex*:native",
        "codex_deepseek:remote",
        "-codex:native",
        "codex:native ",
        "é:native",
        &too_long,
    ] {
        assert!(!check(&[invalid]), "{invalid}");
    }
    assert!(check(&["*:*"; 32]));
    assert!(!check(&["*:*"; 33]));
}

#[test]
fn capability_exposure_defaults_are_native_first_and_code_can_opt_in() {
    let defaults = Config::defaults(Scope::Service);
    assert_eq!(
        defaults.get(&schema::CAPABILITIES_COMMANDS).as_ref(),
        ["antigravity:remote"]
    );
    for key in [
        &schema::CAPABILITIES_CODE_READS,
        &schema::CAPABILITIES_CODE_EXTRAS,
        &schema::CAPABILITIES_POST_EDIT_OBSERVE,
        &schema::CAPABILITIES_POST_EDIT_INJECT,
    ] {
        assert!(defaults.get(key).is_empty(), "{}", key.path);
    }
    let config = check_text(
        Scope::Service,
        r#"
        schema = 1
        [capabilities]
        code_reads = ["codex:native"]
        post_edit_observe = ["antigravity:remote"]
        "#,
        None,
    )
    .config
    .unwrap();
    assert_eq!(
        config.get(&schema::CAPABILITIES_CODE_READS).as_ref(),
        ["codex:native"]
    );
    assert_eq!(
        config.get(&schema::CAPABILITIES_POST_EDIT_OBSERVE).as_ref(),
        ["antigravity:remote"]
    );
    assert!(
        config
            .get(&schema::CAPABILITIES_POST_EDIT_INJECT)
            .is_empty()
    );
}

#[test]
fn picker_hidden_project_patterns_have_a_live_service_schema() {
    let schema = json_schema(Scope::Service);
    let field = schema["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["key"] == "projects.picker_hidden")
        .unwrap();
    assert_eq!(field["type"], "array");
    assert_eq!(field["default"], serde_json::json!([]));
    assert_eq!(field["reload"], "live");
    assert!(field["accepts"].as_str().unwrap().contains("single `*`"));
    assert!(
        Scope::Device
            .fields()
            .iter()
            .all(|field| field.key != "projects.picker_hidden")
    );
}

#[test]
fn picker_hidden_project_patterns_accept_only_exact_ids_or_trailing_star_prefixes() {
    let check = |value: &str| {
        check_text(
            Scope::Service,
            &format!("schema = 1\n[projects]\npicker_hidden = {value}\n"),
            None,
        )
    };
    let report = check(r#"["od-*", "Example_1.2", ".group*"]"#);
    assert_eq!(
        report.config.unwrap().get(&schema::PROJECTS_PICKER_HIDDEN),
        ["od-*", "Example_1.2", ".group*"],
    );
    for invalid in [
        "",
        "*",
        "**",
        "od-**",
        "od-*-test",
        "*od",
        "od-?",
        "od/1",
        " od-1",
        "å",
    ] {
        assert_eq!(codes(&check(&format!("[{invalid:?}]"))), ["invalid-value"]);
    }
    assert_eq!(codes(&check("[1]")), ["wrong-type"]);
    let patterns: Vec<_> = (0..65).map(|index| format!("id-{index}")).collect();
    assert!(check(&serde_json::to_string(&patterns[..64]).unwrap()).is_valid());
    assert_eq!(
        codes(&check(&serde_json::to_string(&patterns).unwrap())),
        ["out-of-range"]
    );
}

#[test]
fn cache_impact_option_selectors_have_a_live_service_schema_and_validate_syntax() {
    let schema = json_schema(Scope::Service);
    for key in [
        "sessions.cache_preserving_options",
        "sessions.cache_breaking_options",
    ] {
        let field = schema["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["key"] == key)
            .unwrap();
        assert_eq!(field["type"], "array");
        assert_eq!(field["default"], serde_json::json!([]));
        assert_eq!(field["reload"], "live");
        assert!(Scope::Device.fields().iter().all(|field| field.key != key));
    }

    let check = |body: &str| {
        check_text(
            Scope::Service,
            &format!("schema = 1\n[sessions]\n{body}\n"),
            None,
        )
    };
    let report = check(
        r#"cache_preserving_options = ["claude-code:effort", "codex:reasoning_effort@gpt-6*", "*:live_ui", "claude-code:effort@claude-fable-5-2[1m]"]
cache_breaking_options = ["codex:reasoning_effort@gpt-5*", "antigravity:*"]"#,
    );
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let config = report.config.unwrap();
    assert_eq!(
        config.get(&schema::SESSIONS_CACHE_PRESERVING_OPTIONS),
        [
            "claude-code:effort",
            "codex:reasoning_effort@gpt-6*",
            "*:live_ui",
            "claude-code:effort@claude-fable-5-2[1m]",
        ]
    );
    assert_eq!(
        config.get(&schema::SESSIONS_CACHE_BREAKING_OPTIONS),
        ["codex:reasoning_effort@gpt-5*", "antigravity:*"]
    );

    for invalid in [
        "",
        "effort",
        ":effort",
        "claude-code:",
        "Claude-Code:effort",
        "-codex:reasoning_effort",
        "codex:reasoning_effort@",
        "codex:reasoning_effort@gpt 6",
        "codex:reasoning_effort@a@b",
        "codex:bad/option",
        "codex:effort*",
        "codex:*:extra",
    ] {
        let report = check(&format!("cache_preserving_options = [{invalid:?}]"));
        assert_eq!(codes(&report), ["invalid-value"], "{invalid:?}");
    }
}

#[test]
fn pattern_lists_replace_defaults_and_reject_bad_entries() {
    let defaults = Config::defaults(Scope::Device).get(&schema::DEVICE_FILE_BUFFERS_EXCLUDED);
    assert!(defaults.iter().any(|pattern| pattern == "*.pem"));
    let report = check_text(
        Scope::Device,
        "schema = 1\n[file_buffers]\nexcluded = [\"*.bin\", \"/srv/data/**\"]\n",
        None,
    );
    assert_eq!(
        report
            .config
            .unwrap()
            .get(&schema::DEVICE_FILE_BUFFERS_EXCLUDED),
        ["*.bin", "/srv/data/**"]
    );
    let empty = check_text(
        Scope::Device,
        "schema = 1\n[file_buffers]\nexcluded = []\n",
        None,
    );
    assert!(
        empty
            .config
            .unwrap()
            .get(&schema::DEVICE_FILE_BUFFERS_EXCLUDED)
            .is_empty()
    );
    let spans = format!("[\"{}\"]", "**/".repeat(9));
    for bad in [
        "[\"\"]",
        "[1]",
        "\"*.bin\"",
        "[\"a\\u0001\"]",
        spans.as_str(),
    ] {
        let text = format!("schema = 1\n[file_buffers]\nexcluded = {bad}\n");
        assert!(!check_text(Scope::Device, &text, None).is_valid(), "{bad}");
    }
}

#[test]
fn legacy_glob_pattern_limits_are_preserved_for_each_key() {
    for (scope, table, key, items) in [
        (Scope::Device, "file_buffers", "excluded", 256),
        (
            Scope::Service,
            "accounts",
            "antigravity_orchestrator_grants",
            64,
        ),
    ] {
        for (patterns, expected) in [
            (vec!["é".repeat(256)], vec![]),
            (vec!["é".repeat(257)], vec!["invalid-value"]),
            (
                vec!["prefix\u{0001}suffix".to_owned()],
                vec!["invalid-value"],
            ),
            (vec!["**/".repeat(8)], vec![]),
            (vec!["**/".repeat(9)], vec!["invalid-value"]),
            (vec!["*.txt".to_owned(); items], vec![]),
            (vec!["*.txt".to_owned(); items + 1], vec!["out-of-range"]),
        ] {
            let encoded = serde_json::to_string(&patterns).unwrap();
            let text = format!("schema = 1\n[{table}]\n{key} = {encoded}\n");
            assert_eq!(
                codes(&check_text(scope, &text, None)),
                expected,
                "{table}.{key} = {encoded}"
            );
        }
    }
}

#[test]
fn memory_initial_zero_keeps_existing_byte_order_valid() {
    let device = |body: &str| {
        check_text(
            Scope::Device,
            &format!("schema = 1\n[browser]\n{body}"),
            None,
        )
    };
    let defaults = device("").config.unwrap();
    assert_eq!(defaults.get(&schema::DEVICE_BROWSER_MEMORY_INITIAL), 0);
    assert_eq!(
        defaults.get(&schema::DEVICE_BROWSER_SESSION_RESERVE),
        512 << 20
    );
    assert!(
        device("memory_initial = \"0B\"\nmemory_high = \"1GiB\"\nmemory_max = \"1GiB\"").is_valid()
    );
    for value in ["768MiB", "1GiB", "2GiB"] {
        assert!(device(&format!("memory_initial = \"{value}\"")).is_valid());
    }
    for value in ["767MiB", "3GiB"] {
        assert_eq!(
            codes(&device(&format!("memory_initial = \"{value}\""))),
            vec!["out-of-order"]
        );
    }
    for value in ["511MiB", "9GiB"] {
        assert_eq!(
            codes(&device(&format!("session_reserve = \"{value}\""))),
            vec!["out-of-range"]
        );
    }
}

#[test]
fn browser_memory_reserve_is_bounded_by_high_and_high_by_max() {
    let device = |body: &str| {
        check_text(
            Scope::Device,
            &format!("schema = 1\n[browser]\n{body}"),
            None,
        )
    };
    let config = device("").config.unwrap();
    assert_eq!(
        config.get(&schema::DEVICE_BROWSER_MEMORY_RESERVE),
        768 << 20
    );
    let valid =
        device("memory_reserve = \"1GiB\"\nmemory_high = \"1GiB\"\nmemory_max = \"1GiB\"\n");
    assert!(valid.is_valid(), "{}", valid.render_text());
    assert_eq!(
        valid
            .config
            .unwrap()
            .get(&schema::DEVICE_BROWSER_MEMORY_RESERVE),
        1 << 30
    );
    // Per-field bounds.
    assert_eq!(
        codes(&device("memory_reserve = \"255MiB\"\n")),
        vec!["out-of-range"]
    );
    assert_eq!(
        codes(&device("memory_reserve = \"7GiB\"\n")),
        vec!["out-of-range"]
    );
    // Above the default memory_high, and above an explicit one.
    let above_default = device("memory_reserve = \"2GiB\"\n");
    assert_eq!(codes(&above_default), vec!["out-of-order"]);
    assert_eq!(above_default.diagnostics[0].path, "browser.memory_reserve");
    assert!(above_default.config.is_none());
    assert_eq!(
        codes(&device(
            "memory_reserve = \"1100MiB\"\nmemory_high = \"1GiB\"\n"
        )),
        vec!["out-of-order"]
    );
    // memory_high above the default memory_max names memory_high.
    let high = device("memory_high = \"3GiB\"\n");
    assert_eq!(codes(&high), vec!["out-of-order"]);
    assert_eq!(high.diagnostics[0].path, "browser.memory_high");
    // A lowered memory_max below the default memory_high names memory_max.
    let max = device("memory_max = \"1GiB\"\n");
    assert_eq!(codes(&max), vec!["out-of-order"]);
    assert_eq!(max.diagnostics[0].path, "browser.memory_max");
}

#[test]
fn declarations_are_unique_documented_and_defaults_are_in_range() {
    for scope in [Scope::Service, Scope::Device] {
        let mut seen = std::collections::BTreeSet::new();
        let mut closed_sections = std::collections::BTreeSet::new();
        let mut section = "";
        for field in scope.fields() {
            assert!(seen.insert(field.key), "duplicate key {}", field.key);
            // The template emits one table header per run of a section.
            let current = field.key.rsplit_once('.').map_or("", |(table, _)| table);
            if current != section {
                assert!(
                    closed_sections.insert(section),
                    "fields of [{section}] must be adjacent"
                );
                assert!(
                    !closed_sections.contains(current),
                    "fields of [{current}] must be adjacent"
                );
                section = current;
            }
            assert!(
                field.key.contains('.'),
                "{} must live in a section",
                field.key
            );
            assert!(
                !field.doc.trim().is_empty(),
                "{} needs documentation",
                field.key
            );
            // The generated template round-trips each default through the parser.
            let (table, name) = field.key.rsplit_once('.').unwrap();
            let text = format!(
                "schema = 1\n[{table}]\n{name} = {}\n",
                field.default.to_toml()
            );
            let report = check_text(scope, &text, None);
            assert!(report.is_valid(), "{}: {}", field.key, report.render_text());
            assert_eq!(report.config.unwrap().source(field.key), Some(Source::File));
        }
    }
}

#[test]
fn checked_in_examples_match_the_schema() {
    for scope in [Scope::Service, Scope::Device] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("config")
            .join(scope.file_name().replace(".toml", ".example.toml"));
        let checked_in = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            checked_in,
            example(scope),
            "{} is stale; regenerate it with `matrix config init --scope {} --print`",
            path.display(),
            scope.as_str()
        );
        let name = scope.as_str();
        let header = format!(
            "# Matrix {name} configuration (`matrix-{name}.toml`; legacy `cowboy-{name}.toml` remains supported during Phase B transition).\n# Canonical service origin: https://matrix.stormbird.xyz (legacy https://cowboy.stormbird.xyz accepted during transition).\n# Control-plane environment variables prefer `MATRIX_*` and fall back to `COWBOY_*` when unset{}\n",
            if name == "service" {
                ";\n# Zion memory backend variables (`ZION_*`) stay separate."
            } else {
                "."
            }
        );
        let canonical =
            std::fs::read_to_string(path.with_file_name(format!("matrix-{name}.example.toml")))
                .unwrap();
        assert_eq!(
            canonical,
            header + example(scope).split_once('\n').unwrap().1
        );
        assert!(check_text(scope, &canonical, None).is_valid());
        assert!(check_text(scope, &checked_in, None).is_valid());
    }
}

#[test]
fn missing_file_yields_defaults_and_valid_values_override_them() {
    let directory = tempfile::tempdir().unwrap();
    let path = Scope::Device.path_in(directory.path());
    let report = check_file(Scope::Device, &path);
    let config = report.config.unwrap();
    assert_eq!(config.get(&schema::DEVICE_MAX_SESSIONS), 8);
    assert_eq!(
        config.source("capacity.max_sessions"),
        Some(Source::Default)
    );

    let report = check_text(
        Scope::Device,
        "schema = 1\n[capacity]\nmax_sessions = 28\n",
        None,
    );
    let config = report.config.unwrap();
    assert_eq!(config.get(&schema::DEVICE_MAX_SESSIONS), 28);
    assert!(!config.get(&schema::DEVICE_DRAINING));
}

#[test]
fn diagnostics_locate_the_problem_and_say_how_to_fix_it() {
    let text = "schema = 1\n[capacity]\nmax_sesions = 4\ndraining = \"yes\"\n[capacity.extra]\n";
    let report = check_text(Scope::Device, text, None);
    assert!(!report.is_valid());
    assert_eq!(
        codes(&report),
        vec!["unknown-key", "wrong-type", "unknown-key"]
    );
    let typo = &report.diagnostics[0];
    assert_eq!((typo.line, typo.column), (Some(3), Some(1)));
    assert_eq!(typo.path, "capacity.max_sesions");
    assert_eq!(
        typo.hint.as_deref(),
        Some("did you mean `capacity.max_sessions`?")
    );
    let wrong = &report.diagnostics[1];
    assert_eq!(wrong.path, "capacity.draining");
    assert_eq!(wrong.found.as_deref(), Some("\"yes\""));
    assert_eq!(wrong.expected.as_deref(), Some("boolean (true or false)"));

    let json = report.to_json();
    assert_eq!(json["valid"], false);
    assert_eq!(json["diagnostics"][0]["code"], "unknown-key");
}

#[test]
fn ranges_units_schema_and_syntax_are_enforced() {
    let out_of_range = check_text(
        Scope::Device,
        "schema = 1\n[capacity]\nmax_sessions = 0\n",
        None,
    );
    assert_eq!(codes(&out_of_range), vec!["out-of-range"]);
    assert_eq!(
        out_of_range.diagnostics[0].expected.as_deref(),
        Some("integer from 1 to 1024")
    );

    let unit = check_text(
        Scope::Service,
        "schema = 1\n[plugins]\ngeneration_retention_interval = \"6 hours\"\n",
        None,
    );
    assert_eq!(codes(&unit), vec!["invalid-value"]);
    let short = check_text(
        Scope::Service,
        "schema = 1\n[plugins]\ngeneration_retention_interval = \"1m\"\n",
        None,
    );
    assert_eq!(codes(&short), vec!["out-of-range"]);

    assert_eq!(
        codes(&check_text(Scope::Device, "[capacity]\n", None)),
        vec!["missing-schema"]
    );
    assert_eq!(
        codes(&check_text(Scope::Device, "schema = 2\n", None)),
        vec!["unsupported-schema"]
    );
    let syntax = check_text(Scope::Device, "schema = 1\n[capacity\n", None);
    assert_eq!(codes(&syntax), vec!["syntax"]);
    assert_eq!(syntax.diagnostics[0].line, Some(2));

    // A Service setting is not a Device setting, and vice versa.
    assert_eq!(
        codes(&check_text(
            Scope::Device,
            "schema = 1\n[plugins]\ngeneration_retention_interval = \"6h\"\n",
            None
        )),
        vec!["unknown-key"]
    );
}

#[test]
fn units_parse_and_format_round_trip() {
    assert_eq!(parse_duration("90s"), Ok(Duration::from_secs(90)));
    assert_eq!(parse_duration("6h"), Ok(Duration::from_secs(21_600)));
    assert!(parse_duration("6").is_err());
    assert!(parse_duration("6w").is_err());
    assert_eq!(format_duration(Duration::from_secs(21_600)), "6h");
    assert_eq!(format_duration(Duration::from_secs(90)), "90s");
    assert_eq!(parse_bytes("1.5GiB"), Ok(3 << 29));
    assert_eq!(parse_bytes("512MiB"), Ok(512 << 20));
    assert!(parse_bytes("1.5GB").is_err());
    assert!(parse_bytes("1.2345GiB").is_err());
    assert_eq!(format_bytes(3 << 29), "1536MiB");
}

#[test]
fn browser_policy_switches_only_on_restart() {
    let handle = Handle::new(Config::defaults(Scope::Device));
    let next = check_text(
        Scope::Device,
        "schema = 1\n[browser]\nipv4_per_unit = true\n",
        None,
    );
    let (live, restart) = handle.reload(&next).unwrap();
    assert!(live.is_empty());
    assert_eq!(restart.len(), 1);
    assert!(!handle.get(&schema::DEVICE_BROWSER_IPV4_PER_UNIT));
    assert!(
        next.config
            .unwrap()
            .get(&schema::DEVICE_BROWSER_IPV4_PER_UNIT)
    );
}

#[test]
fn reload_applies_live_fields_and_holds_restart_fields() {
    let handle = Handle::new(Config::defaults(Scope::Device));
    let next = check_text(
        Scope::Device,
        "schema = 1\n[capacity]\nmax_sessions = 28\n",
        None,
    );
    let (live, restart) = handle.reload(&next).unwrap();
    assert!(live.is_empty());
    assert_eq!(restart.len(), 1);
    assert_eq!(
        handle.get(&schema::DEVICE_MAX_SESSIONS),
        8,
        "restart field keeps its startup value"
    );

    let service = Handle::new(Config::defaults(Scope::Service));
    let next = check_text(
        Scope::Service,
        "schema = 1\n[plugins]\ngeneration_retention_interval = \"1h\"\n",
        None,
    );
    let (live, _) = service.reload(&next).unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(
        service.get(&schema::PLUGIN_GENERATION_RETENTION_INTERVAL),
        Duration::from_secs(3600)
    );
    // An invalid edit changes nothing.
    let broken = check_text(Scope::Service, "schema = 1\n[plugins]\nnope = 1\n", None);
    assert!(service.reload(&broken).is_none());
    assert_eq!(
        service.get(&schema::PLUGIN_GENERATION_RETENTION_INTERVAL),
        Duration::from_secs(3600)
    );
}

#[test]
fn install_validates_keeps_history_and_rejects_unsafe_files() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = tempfile::tempdir().unwrap();
    let path = Scope::Device.path_in(directory.path());
    assert!(
        install(
            Scope::Device,
            &path,
            "schema = 1\n[capacity]\nmax_sessions = 0\n"
        )
        .is_err()
    );
    assert!(
        !path.exists(),
        "an invalid candidate never reaches the live path"
    );

    install(
        Scope::Device,
        &path,
        "schema = 1\n[capacity]\nmax_sessions = 4\n",
    )
    .unwrap();
    install(
        Scope::Device,
        &path,
        "schema = 1\n[capacity]\nmax_sessions = 6\n",
    )
    .unwrap();
    assert_eq!(
        check_file(Scope::Device, &path)
            .config
            .unwrap()
            .get(&schema::DEVICE_MAX_SESSIONS),
        6
    );
    let history = std::fs::read_dir(path.parent().unwrap().join("history"))
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(history, vec!["schema = 1\n[capacity]\nmax_sessions = 4\n"]);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let link = directory.path().join("link.toml");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert_eq!(
        codes(&check_file(Scope::Device, &link)),
        vec!["not-a-regular-file"]
    );
    assert!(load(Scope::Device, &link).is_err());
}
#[test]
fn agent_patch_compares_persisted_revision_and_serializes_competing_writers() {
    let root = tempfile::tempdir().unwrap();
    let path = Scope::Service.path_in(root.path());
    install(
        Scope::Service,
        &path,
        "schema = 1\n[plugins]\nauto_update_idle_sessions = false\n",
    )
    .unwrap();
    let initial = editable(Scope::Service, &path).unwrap();
    let revision = initial["revision"].as_str().unwrap();
    std::thread::scope(|threads| {
        let one = threads.spawn(|| {
            patch(
                Scope::Service,
                &path,
                revision,
                &serde_json::json!({"plugins.auto_update_idle_sessions":true}),
            )
        });
        let two = threads.spawn(|| {
            patch(
                Scope::Service,
                &path,
                revision,
                &serde_json::json!({"plugins.auto_update_idle_sessions":true}),
            )
        });
        let (one, two) = (one.join().unwrap(), two.join().unwrap());
        assert_ne!(one.is_ok(), two.is_ok());
        assert_eq!(
            one.err().or_else(|| two.err()).unwrap().to_string(),
            "revision_conflict"
        );
    });
    let current = editable(Scope::Service, &path).unwrap();
    assert_eq!(
        current["values"]["plugins"]["auto_update_idle_sessions"],
        true
    );
    assert_ne!(current["revision"], initial["revision"]);
    let revision = current["revision"].as_str().unwrap();
    assert!(
        patch(
            Scope::Service,
            &path,
            revision,
            &serde_json::json!({"not.a.setting":true})
        )
        .is_err()
    );
    assert_eq!(editable(Scope::Service, &path).unwrap(), current);
    patch(
        Scope::Service,
        &path,
        revision,
        &serde_json::json!({"plugins.auto_update_idle_sessions":null}),
    )
    .unwrap();
    assert!(
        !load(Scope::Service, &path)
            .unwrap()
            .get(&schema::PLUGIN_AUTO_UPDATE_IDLE_SESSIONS)
    );
}
#[test]
fn patch_rechecks_original_authority_after_waiting_for_the_shared_writer() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("service.toml");
    install(Scope::Service, &path, "schema = 1\n").unwrap();
    let revision = editable(Scope::Service, &path).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let lock = writer_lock(&path).unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let worker_allowed = Arc::clone(&allowed);
    let worker_path = path.clone();
    let worker = std::thread::spawn(move || {
        patch_checked(
            Scope::Service,
            &worker_path,
            &revision,
            &serde_json::json!({"plugins.auto_update_idle_sessions":true}),
            || {
                anyhow::ensure!(worker_allowed.load(Ordering::Acquire), "permission_denied");
                Ok(())
            },
        )
    });
    allowed.store(false, Ordering::Release);
    drop(lock);
    assert_eq!(
        worker.join().unwrap().unwrap_err().to_string(),
        "permission_denied"
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "schema = 1\n");
}

#[test]
fn the_deprecated_antigravity_admission_key_is_accepted_and_ignored() {
    // A deployed Controller configuration still carries the boolean that
    // `accounts.antigravity_admitted` replaced; it must never stop startup.
    let report = check_text(
        Scope::Service,
        "schema = 1\n\n[accounts]\nantigravity_admission = true\n",
        None,
    );
    assert!(report.is_valid(), "{:?}", codes(&report));
    assert!(
        Config::defaults(Scope::Service)
            .get(&schema::ACCOUNT_ANTIGRAVITY_ADMITTED)
            .is_empty()
    );
}

#[test]
fn device_execution_user_mcp_defaults_and_allowlist_grammar() {
    let defaults = Config::defaults(Scope::Device);
    assert!(defaults.get(&schema::DEVICE_EXECUTION_USER_MCP));
    assert!(
        defaults
            .get(&schema::DEVICE_EXECUTION_USER_MCP_ALLOWLIST)
            .is_empty()
    );

    let valid = check_text(
        Scope::Device,
        "schema = 1\n\n[execution]\nuser_mcp = false\nuser_mcp_allowlist = [\"ios_sim\", \"GitHub\", \"chrome-devtools-draven\", \"my.server\"]\n",
        None,
    );
    assert!(valid.is_valid(), "{:?}", codes(&valid));
    let parsed = valid.config.unwrap();
    assert!(!parsed.get(&schema::DEVICE_EXECUTION_USER_MCP));
    assert_eq!(
        parsed.get(&schema::DEVICE_EXECUTION_USER_MCP_ALLOWLIST),
        vec!["ios_sim", "GitHub", "chrome-devtools-draven", "my.server"]
    );

    // Reject spaces, slashes, duplicates, and >32 entries.
    let bad_space = check_text(
        Scope::Device,
        "schema = 1\n\n[execution]\nuser_mcp_allowlist = [\"bad name\"]\n",
        None,
    );
    assert!(!bad_space.is_valid());
    let bad_dup = check_text(
        Scope::Device,
        "schema = 1\n\n[execution]\nuser_mcp_allowlist = [\"dup\", \"dup\"]\n",
        None,
    );
    assert!(!bad_dup.is_valid());
    let too_many_list = (0..33)
        .map(|i| format!("\"s{i}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let too_many = check_text(
        Scope::Device,
        &format!("schema = 1\n\n[execution]\nuser_mcp_allowlist = [{too_many_list}]\n"),
        None,
    );
    assert!(!too_many.is_valid());
}

#[test]
fn experiments_policy_keys_are_operator_host_only_for_writes_and_null_resets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cowboy-service.toml");
    // Host-level install (`matrix config apply --scope service`) succeeds for valid [experiments].
    let initial = "schema = 1\n\n[experiments]\nenabled = true\nai_control_policy = \"read_only\"\nhard_min_sessions_per_arm = 30\n";
    let report = install(Scope::Service, &path, initial).unwrap();
    assert!(report.is_valid(), "{:?}", codes(&report));
    let cfg = report.config.unwrap();
    assert_eq!(cfg.get(&schema::EXPERIMENTS_AI_CONTROL_POLICY), "read_only");
    assert_eq!(cfg.get(&schema::EXPERIMENTS_HARD_MIN_SESSIONS_PER_ARM), 30);

    let rev = editable(Scope::Service, &path).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();

    // Agent/MCP patch_checked must reject value mutations on any experiments.* key.
    let err_write = patch_checked(
        Scope::Service,
        &path,
        &rev,
        &serde_json::json!({"experiments.ai_control_policy": "draft_and_pause"}),
        || Ok(()),
    )
    .unwrap_err();
    assert_eq!(err_write.to_string(), "operator_only_setting");

    // Agent/MCP patch_checked must ALSO reject null resets-to-default on experiments.* keys.
    let err_reset = patch_checked(
        Scope::Service,
        &path,
        &rev,
        &serde_json::json!({"experiments.hard_min_sessions_per_arm": null}),
        || Ok(()),
    )
    .unwrap_err();
    assert_eq!(err_reset.to_string(), "operator_only_setting");

    // Confirm file stayed untouched.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

    // Schema metadata exposes write_class = "operator_host_only" for experiments.* keys.
    let schema = json_schema(Scope::Service);
    let fields = schema["fields"].as_array().unwrap();
    for field in fields {
        let key = field["key"].as_str().unwrap();
        let expected_class = if key.starts_with("experiments.")
            || key.starts_with("evals.")
            || key.starts_with("views.")
            || key == "diagnostics.signal_source_catalog"
            || key == "browsers.default_machine"
        {
            "operator_host_only"
        } else {
            "standard"
        };
        assert_eq!(field["write_class"], expected_class, "key={key}");
    }
}

#[test]
fn signal_source_catalog_is_absolute_host_wiring_not_agent_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matrix-service.toml");
    let text =
        "schema = 1\n\n[diagnostics]\nsignal_source_catalog = \"/etc/matrix/log-sources.json\"\n";
    let report = install(Scope::Service, &path, text).unwrap();
    assert!(report.is_valid());
    assert_eq!(
        report.config.unwrap().get(&schema::SIGNAL_SOURCE_CATALOG),
        "/etc/matrix/log-sources.json"
    );
    let rev = editable(Scope::Service, &path).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    for value in [
        serde_json::json!("/tmp/other.json"),
        serde_json::Value::Null,
    ] {
        let err = patch_checked(
            Scope::Service,
            &path,
            &rev,
            &serde_json::json!({"diagnostics.signal_source_catalog": value}),
            || Ok(()),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "operator_only_setting");
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let invalid = "schema = 1\n[diagnostics]\nsignal_source_catalog = \"relative.json\"\n";
    assert!(install(Scope::Service, &path, invalid).is_err());
}

#[test]
fn evals_service_settings_gate_modes_and_operator_writes() {
    let defaults = Config::defaults(Scope::Service);
    assert_eq!(defaults.get(&schema::EVALS_MODE), "off");
    assert_eq!(defaults.get(&schema::EVALS_RAW_RETENTION_DAYS), 14);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("service.toml");
    let text = "schema = 1\n[evals]\nmode = \"full\"\nraw_retention_days = 7\n";
    let report = install(Scope::Service, &path, text).unwrap();
    assert!(report.is_valid(), "{}", report.render_text());
    let running = Handle::new(defaults);
    running.reload(&report).unwrap();
    assert_eq!(running.get(&schema::EVALS_MODE), "off");
    assert_eq!(running.get(&schema::EVALS_RAW_RETENTION_DAYS), 7);

    let revision = editable(Scope::Service, &path).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    for patch in [
        serde_json::json!({"evals.mode": "monitor"}),
        serde_json::json!({"evals.raw_retention_days": null}),
    ] {
        let error = patch_checked(Scope::Service, &path, &revision, &patch, || Ok(())).unwrap_err();
        assert_eq!(error.to_string(), "operator_only_setting");
    }
    for setting in [
        "mode = \"on\"",
        "raw_retention_days = 6",
        "raw_retention_days = 366",
    ] {
        let report = check_text(
            Scope::Service,
            &format!("schema = 1\n[evals]\n{setting}\n"),
            None,
        );
        assert!(!report.is_valid(), "{setting}");
    }
}

#[test]
fn view_release_settings_require_an_operator_and_default_to_off() {
    let config = Config::defaults(Scope::Service);
    assert_eq!(config.get(&schema::UPGRADE_VIEW_MODE), "off");
    assert!(config.get(&schema::UPGRADE_VIEW_ROOT).is_empty());
    for field in Scope::Service
        .fields()
        .iter()
        .filter(|f| f.key.starts_with("views."))
    {
        assert_eq!(field.write_class(), ConfigWriteClass::OperatorHostOnly);
    }
    assert!(
        !check_text(
            Scope::Service,
            "schema = 1\n[views]\nupgrade_mode = \"yes\"\n",
            None
        )
        .is_valid()
    );
}
