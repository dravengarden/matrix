use super::*;

const FILE: &str = r#"// Research directory
{
  "project": "suger", /* stable source */
  "preset": "codex/review",
  "language_servers": "off",
  "review_directory": null,
  // "//" and ",]" inside text stay text
  "mcp_bindings": [
    { "name": "tg", "plugin_id": "telegram", "tools": ["tg_status", "tg_read",], "sources": ["work"], },
  ],
}
"#;

fn messages(text: &str) -> Vec<(usize, usize, String)> {
    compile(text)
        .unwrap_err()
        .into_iter()
        .map(|problem| {
            let (line, column) = position(text, problem.offset);
            (line, column, problem.message)
        })
        .collect()
}

#[test]
fn jsonc_compiles_to_the_stored_strict_form() {
    let value = compile(FILE).unwrap();
    let printed = canonical(&value);
    assert_eq!(
        printed,
        r#"{"language_servers":"off","mcp_bindings":"[{\"name\":\"tg\",\"plugin_id\":\"telegram\",\"sources\":[\"work\"],\"tools\":[\"tg_status\",\"tg_read\"]}]","preset":"codex/review","project":"suger","review_directory":null}"#
    );
    // The printed form is strict JSON the store accepts and `dir new` takes.
    let reread = closed_json(printed.as_bytes()).unwrap();
    assert_eq!(reread, value);
    let parsed = defaults::parse(&reread).unwrap();
    let bindings = parsed[&defaults::DefaultKey::McpBindings].clone().unwrap();
    assert_eq!(defaults::mcp_bindings(&bindings).unwrap()[0].name, "tg");
    // Layout and comments do not reach the canonical bytes.
    let plain = r#"{"review_directory":null,"language_servers":"off","preset":"codex/review","project":"suger","mcp_bindings":[{"tools":["tg_status","tg_read"],"sources":["work"],"plugin_id":"telegram","name":"tg"}]}"#;
    assert_eq!(canonical(&compile(plain).unwrap()), printed);
}

#[test]
fn preprocessing_keeps_offsets_text_and_other_errors() {
    let text = "{\"a\": \"// é /* ,]\", /* é\n */ \"b\": [1, 2 , ] , } // end";
    let strict = strict_json(text).unwrap();
    assert_eq!(strict.len(), text.len());
    assert_eq!(strict.matches('\n').count(), 1);
    assert_eq!(
        closed_json(strict.as_bytes()).unwrap(),
        json!({"a":"// é /* ,]","b":[1,2]})
    );
    for invalid in ["[,]", "[1,,]", "{,}", "{\"a\":1,,}", "{} /", "{\"a\" 1}"] {
        assert!(
            closed_json(strict_json(invalid).unwrap().as_bytes()).is_err(),
            "{invalid}"
        );
    }
    assert_eq!(strict_json("{ /* open").unwrap_err().offset, 2);
    // An escaped quote does not end the text, and a cut one does not panic.
    assert_eq!(strict_json(r#"["\"//"]"#).unwrap(), r#"["\"//"]"#);
    assert!(compile("{\"a\\").is_err());
}

#[test]
fn every_unknown_or_unenforced_field_is_refused_where_it_stands() {
    let found = messages(
        r#"{
  "projct": "suger",
  "git_remote": "git@example.test:x",
  "default_agent_id": "a",
  "_agent_epoch": "1",
  "mcpServers": {"x": {"command": "sh"}},
  "mcp_bindings": [
    {"name": "tg", "plugin_id": "telegram", "tool": ["tg_read"], "idle_stop_sec": 5},
    {"name": "x", "plugin_id": "x", "tools": ["y"], "command": "sh"}
  ]
}"#,
    );
    let at = |line: usize, text: &str| {
        assert!(
            found
                .iter()
                .any(|(found, _, message)| *found == line && message.contains(text)),
            "line {line}: {text}: {found:?}"
        );
    };
    at(2, "did you mean \"project\"?");
    at(3, "never grants access");
    at(4, "Agent settings");
    at(5, "unknown field \"_agent_epoch\"");
    at(6, "starts no command");
    at(8, "did you mean \"tools\"?");
    at(8, "execution.mcp_idle_stop_sec");
    at(8, "this binding needs \"tools\"");
    at(9, "selects an installed MCP Plugin");
    assert_eq!(found.len(), 9, "{found:?}");
    assert_eq!((found[0].0, found[0].1), (2, 3));
}

#[test]
fn values_and_syntax_errors_name_their_place() {
    for (text, line, column, reason) in [
        ("{\n  \"machine\": \"local\"\n}", 2, 3, "enrolled Machine"),
        ("{\"preset\": \"opus\"}", 1, 2, "provider/preset"),
        ("{\"project\": 4}", 1, 2, "must be a string"),
        ("{\"language_servers\": true}", 1, 2, "write \"on\""),
        ("{\"mcp_bindings\": \"[]\"}", 1, 2, "must be a list"),
        ("{\"mcp_bindings\": []}", 1, 2, "must not be empty"),
        ("{\"mcp_bindings\": [1]}", 1, 19, "must be an object"),
        (
            "{\"project\": \"a\",\n \"project\": \"b\"}",
            2,
            2,
            "set twice",
        ),
        ("{\n \"project\" \"a\"}", 2, 12, "expected `:`"),
        ("[]", 1, 1, "expected one object"),
        ("{ // nothing\n}", 1, 1, "no field is set"),
    ] {
        let found = messages(text);
        assert_eq!(found.len(), 1, "{text}: {found:?}");
        assert_eq!(
            (found[0].0, found[0].1),
            (line, column),
            "{text}: {found:?}"
        );
        assert!(found[0].2.contains(reason), "{text}: {found:?}");
    }
}

#[test]
fn a_parent_limit_is_reported() {
    let values = compile(FILE).unwrap();
    let effective = |bindings: Value| json!({"values":{"mcp_bindings":bindings},"sources":{}});
    assert!(narrowed(&values, &effective(values["mcp_bindings"].clone())).is_none());
    let less = r#"[{"name":"tg","plugin_id":"telegram","tools":["tg_status"]}]"#;
    let note = narrowed(&values, &effective(json!(less))).unwrap();
    assert!(note.contains("tg_status") && !note.contains("tg_read"));
    assert!(
        narrowed(&values, &effective(Value::Null))
            .unwrap()
            .contains("get none")
    );
    assert!(narrowed(&json!({"project":"a"}), &effective(Value::Null)).is_none());
}

#[test]
fn files_are_read_with_their_name_in_every_error() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("dir.jsonc");
    std::fs::write(&path, FILE).unwrap();
    assert_eq!(load(&path).unwrap(), compile(FILE).unwrap());
    std::fs::write(&path, "{\"nope\": 1}").unwrap();
    let error = load(&path).unwrap_err().to_string();
    assert!(
        error.contains("dir.jsonc:1:2: unknown field \"nope\""),
        "{error}"
    );
    std::fs::write(&path, " ".repeat(65 * 1024)).unwrap();
    assert!(load(&path).is_err());
}

/// Valid JSON of just under the size limit, nested as deep as that allows.
fn deeply_nested() -> [(&'static str, String); 2] {
    let arrays = 32 * 1024 - 64;
    let objects = 64 * 1024 / 6 - 64;
    [
        (
            "arrays",
            format!(
                "{{\"mcp_bindings\":{}{}}}",
                "[".repeat(arrays),
                "]".repeat(arrays)
            ),
        ),
        (
            "objects",
            format!(
                "{{\"project\":{}1{}}}",
                "{\"a\":".repeat(objects),
                "}".repeat(objects)
            ),
        ),
    ]
}

#[tokio::test]
async fn deep_nesting_is_refused_where_it_passes_the_limit() {
    use clap::Parser as _;
    #[derive(clap::Parser)]
    struct Connect {
        #[command(flatten)]
        connect: ConnectArgs,
    }
    let root = tempfile::tempdir().unwrap();
    // Nothing accepts here and no request may be made: the file is refused
    // before a client exists.
    let connect = Connect::parse_from(["fixture"]).connect;
    for (kind, text) in deeply_nested() {
        assert!(text.len() as u64 <= MAX_BYTES, "{kind}");
        let found = messages(&text);
        assert_eq!(found.len(), 1, "{kind}");
        assert!(found[0].2.contains("nested deeper than 8"), "{found:?}");
        let file = root.path().join(kind);
        std::fs::write(&file, &text).unwrap();
        for command in [
            ConfigCommand::Check { file: file.clone() },
            ConfigCommand::Apply {
                directory: "research".into(),
                file: file.clone(),
            },
        ] {
            let error = run(&connect, command).await.unwrap_err().to_string();
            assert!(error.contains("nested deeper than 8"), "{kind}: {error}");
        }
    }
    // The limit counts open containers, and a long flat list is no problem.
    let nested = |levels: usize| format!("{}{}", "[".repeat(levels), "]".repeat(levels));
    assert!(Names::scan(&nested(MAX_DEPTH)).is_ok());
    assert_eq!(
        Names::scan(&nested(MAX_DEPTH + 1)).err().unwrap().offset,
        MAX_DEPTH
    );
    let flat = format!("[{}1]", "1,".repeat(30_000));
    assert_eq!(Names::scan(&flat).unwrap().0.len(), 30_001);
}
