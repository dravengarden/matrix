use clap::Parser;
use cli::Cli;
use std::process::Command;

#[test]
fn https_name_accepts_only_a_file_argument() {
    let name = format!("client-{}.invalid", std::process::id());
    let origin = format!("https://{name}:8443");
    let args = [
        "cli",
        "--endpoint",
        &origin,
        "--credential-file",
        "private",
        "list",
    ];
    assert!(Cli::try_parse_from(args).is_ok());
    for bad in [
        format!("http://{name}"),
        format!("https://{}", std::net::Ipv4Addr::LOCALHOST),
        format!("https://user@{name}"),
        format!("{origin}/elsewhere"),
        format!("{origin}?x"),
        format!("{origin}#fragment"),
    ] {
        let mut a = args;
        a[2] = &bad;
        assert!(Cli::try_parse_from(a).is_err());
    }
}
#[test]
fn invalid_arguments_never_print_a_supplied_secret() {
    let invalid = format!(
        "https://fake:synthetic-secret@client-{}.invalid",
        std::process::id()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_cli"))
        .args(["--endpoint", &invalid, "list"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    for bytes in [output.stdout, output.stderr] {
        assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-secret"));
    }
}

#[test]
fn account_commands_use_the_private_operator_socket() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixListener,
    };
    let path = std::env::temp_dir().join(format!("account-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let cmd = Command::new(env!("CARGO_BIN_EXE_cli"))
        .arg("account")
        .arg(&path)
        .args(["release", "123", "reason with spaces"])
        .spawn()
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    std::fs::remove_file(path).unwrap();
    let mut data = String::new();
    stream.read_to_string(&mut data).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&data).unwrap(),
        serde_json::json!({"tag":"release","id":"123","reason":"reason with spaces"})
    );
    stream
        .write_all(br#"{"owner":"new","login_confirmed":true,"brake_unseen":false,"holds":[]}"#)
        .unwrap();
    drop(stream);
    assert!(cmd.wait_with_output().unwrap().status.success());
}
