use super::*;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

const WALL: Duration = Duration::from_secs(10);

/// A command that answers every statement with `script`.
fn fake(dir: &Path, script: &str) -> Reader {
    let program = dir.join("vela");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    Reader::new(program, dir.to_path_buf())
}

#[test]
fn a_quoted_value_ends_only_at_its_last_quote() {
    for (value, expected) in [
        ("main-a.js", "'main-a.js'"),
        ("", "''"),
        ("'", "''''"),
        ("x' OR '1'='1", "'x'' OR ''1''=''1'"),
        ("' OR 1=1 --", "''' OR 1=1 --'"),
        (r"\' --", r"'\'' --'"),
        ("$1 ? {x} /* */", "'$1 ? {x} /* */'"),
    ] {
        assert_eq!(quote(value).unwrap(), expected);
    }
    for value in ["a\0b", "a\nb", "\u{85}", &"x".repeat(MAX_LITERAL + 1)] {
        assert_eq!(quote(value), Err(InvalidValue), "{value:?}");
    }
}

#[tokio::test]
async fn vela_reads_a_quoted_value_unchanged() {
    #[derive(Deserialize)]
    struct Row {
        value: String,
    }
    let Some(vela) = super::super::fixture::Vela::start().await else {
        return;
    };
    let reader = Reader::new("vela".into(), vela.data_dir());
    for value in [
        "",
        "'",
        "''",
        r"\",
        r"\'",
        "x' OR '1'='1",
        "'; SELECT 1 --",
        "/* \" $$ ${a} ? $1 :a {} %",
        "\u{e9}\u{1f980}",
    ] {
        let sql = format!("SELECT {} AS value", quote(value).unwrap());
        let answer = reader.query::<Row>(&sql, WALL).await.unwrap();
        assert!(answer.complete());
        assert_eq!(answer.rows[0].value, value);
    }
}

#[tokio::test]
async fn only_a_complete_answer_is_complete() {
    let dir = tempfile::tempdir().unwrap();
    for (coverage, truncated, reason, code, expected) in [
        ("complete", false, "", 0, Some(Coverage::Complete)),
        ("complete", true, "", 3, Some(Coverage::Truncated)),
        // The status and the text have to agree.
        ("complete", true, "", 0, Some(Coverage::Partial)),
        ("complete", false, "", 3, Some(Coverage::Partial)),
        (
            "partial",
            true,
            "missing segment",
            3,
            Some(Coverage::Partial),
        ),
        (
            "partial",
            true,
            "compute_budget_exceeded",
            3,
            Some(Coverage::OutOfTime),
        ),
        ("unavailable", false, "", 3, Some(Coverage::Partial)),
        ("unavailable", false, "Permission denied", 1, None),
        ("complete", false, "", 1, None),
    ] {
        let reader = fake(
            dir.path(),
            &format!(
                "cat > /dev/null; echo '{{\"coverage\":\"{coverage}\",\"rows\":[1],\
                 \"truncated\":{truncated},\"reasons\":[\"{reason}\"]}}'; exit {code}"
            ),
        );
        let answer = reader.query::<u8>("SELECT 1", WALL).await;
        match expected {
            Some(coverage) => assert_eq!(
                answer.unwrap(),
                Rows {
                    rows: vec![1],
                    coverage
                }
            ),
            None => {
                let Err(Error::Unavailable(why)) = answer else {
                    panic!("no answer has rows");
                };
                assert!(why.contains(reason), "{why}");
            }
        }
    }
}

#[tokio::test]
async fn the_statement_goes_to_the_input_and_the_environment_stays_here() {
    let dir = tempfile::tempdir().unwrap();
    let script = "cat > \"$3/statement\"; printf '%s\\n' \"$@\" > \"$3/arguments\"; env > \"$3/env\"; \
        echo '{\"coverage\":\"complete\",\"rows\":[],\"truncated\":false}'";
    let reader = fake(dir.path(), script);
    let statement = "SELECT '$(touch /tmp/x)' ; `id` -- \"";
    reader.query_arrays(statement, WALL).await.unwrap();
    let seen = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(seen("statement"), statement);
    assert!(!seen("arguments").contains("SELECT"));
    assert!(seen("env").contains("PATH="));
    assert!(!seen("env").contains("CARGO"));
}

#[tokio::test]
async fn a_failed_slow_or_missing_command_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let reader = fake(dir.path(), "exit 1");
    let long = format!("SELECT '{}'", "x".repeat(200_000));
    let answer = reader.query::<u8>(&long, WALL).await;
    assert!(matches!(answer, Err(Error::Unavailable(_))));

    let started = std::time::Instant::now();
    let reader = fake(dir.path(), "echo $$ > \"$3/pid\"; exec sleep 600");
    let slow = reader.query::<u8>("SELECT 1", Duration::from_secs(1));
    assert_eq!(slow.await, Err(Error::OutOfTime));
    assert!(started.elapsed() < Duration::from_secs(20));
    // The process does not outlive the read.
    let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();
    let process = PathBuf::from(format!("/proc/{}/cmdline", pid.trim()));
    let gone = || std::fs::read(&process).map_or(true, |line| line.is_empty());
    for _ in 0..100 {
        if gone() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone());

    let missing = Reader::new(dir.path().join("none"), dir.path().into());
    let answer = missing.query::<u8>("SELECT 1", WALL).await;
    assert!(matches!(answer, Err(Error::Unavailable(_))));
}
