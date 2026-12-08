use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh HOME per test, so profiles land in `<tmp>/.peek-cli/config.json`.
fn home(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("peek-rust-test-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn peek(home: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_peek"))
        .args(args)
        .env("HOME", home)
        .env("COLUMNS", "80")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn config(home: &Path) -> String {
    std::fs::read_to_string(home.join(".peek-cli").join("config.json")).unwrap()
}

#[test]
fn adds_and_lists_a_profile_non_interactively() {
    let h = home("add");
    let (code, out, _) = peek(
        &h,
        &[
            "connections:add",
            "prod",
            "--host=example.com",
            "--port=2222",
            "--username=deploy",
            "--private-key=",
        ],
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("  INFO  Connection \"prod\" saved to "),
        "{out}"
    );

    let saved = config(&h);
    assert!(
        saved.starts_with(
            "{\n    \"connections\": {\n        \"prod\": {\n            \"host\": \"example.com\",\n            \"port\": 2222,\n            \"username\": \"deploy\",\n            \"private_key\": null\n"
        ),
        "{saved}"
    );

    let (code, out, _) = peek(&h, &["connections:list", "--format=json"]);
    assert_eq!(code, 0);
    assert!(out.contains("\"host\": \"example.com\""), "{out}");
    assert!(out.contains("\"port\": 2222"), "{out}");
    assert!(out.contains("\"private_key\": \"-\""), "{out}");

    let (_, out, _) = peek(&h, &["connections:list"]);
    assert!(
        out.contains(
            "+------+-------------+------+----------+-------------+\n\
             | name | host        | port | username | private_key |\n\
             +------+-------------+------+----------+-------------+\n\
             | prod | example.com | 2222 | deploy   | -           |\n"
        ),
        "{out}"
    );

    let (_, out, _) = peek(&h, &["connections:list", "--format=csv"]);
    assert_eq!(
        out,
        "name,host,port,username,private_key\nprod,example.com,2222,deploy,-\n"
    );
}

#[test]
fn saves_a_bare_ssh_config_alias() {
    let h = home("alias");
    let (code, _, _) = peek(
        &h,
        &[
            "connections:add",
            "prod",
            "--host=prod-alias",
            "--port=",
            "--username=",
            "--private-key=",
        ],
    );
    assert_eq!(code, 0);
    assert!(config(&h).contains("\"port\": null"));
    let (_, out, _) = peek(&h, &["connections:list", "--format=csv"]);
    assert_eq!(
        out,
        "name,host,port,username,private_key\nprod,prod-alias,-,-,-\n"
    );
}

#[test]
fn reads_profiles_written_by_the_php_version() {
    let h = home("php");
    let dir = h.join(".peek-cli");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.json"),
        "{\n    \"connections\": {\n        \"web\": {\n            \"host\": \"10.0.0.1\",\n            \"port\": \"22\",\n            \"username\": null,\n            \"private_key\": \"~/.ssh/id\"\n        }\n    }\n}\n",
    )
    .unwrap();
    let (_, out, _) = peek(&h, &["connections:list", "--format=csv"]);
    assert_eq!(
        out,
        "name,host,port,username,private_key\nweb,10.0.0.1,22,-,~/.ssh/id\n"
    );

    // PHP saves an emptied profile list as `[]`.
    std::fs::write(dir.join("config.json"), "{\n    \"connections\": []\n}\n").unwrap();
    let (_, out, _) = peek(&h, &["connections:list"]);
    assert_eq!(out, "(no rows)\n");
}

#[test]
fn rejects_a_host_that_would_be_read_as_an_ssh_option() {
    let h = home("evil");
    let (code, out, _) = peek(
        &h,
        &[
            "connections:add",
            "evil",
            "--host=-oProxyCommand=id",
            "--port=",
            "--username=",
            "--private-key=",
        ],
    );
    assert_eq!(code, 1);
    assert!(
        out.contains("  ERROR  Invalid host \"-oProxyCommand=id\"."),
        "{out}"
    );
}

#[test]
fn refuses_a_path_that_would_be_read_as_an_option_before_connecting() {
    let h = home("path");
    peek(
        &h,
        &[
            "connections:add",
            "prod",
            "--host=example.com",
            "--port=",
            "--username=",
            "--private-key=",
        ],
    );
    let (code, _, err) = peek(&h, &["ls", "prod", "--", "-delete"]);
    assert_eq!(code, 1);
    assert!(err.contains("may not start with \"-\""), "{err}");
}

#[test]
fn reports_an_unknown_profile() {
    let h = home("unknown");
    let (code, out, err) = peek(&h, &["uptime", "nope"]);
    assert_eq!(code, 1);
    assert_eq!(out, "");
    assert!(
        err.contains(
            "Connection \"nope\" not found. Run `peek connections:add` or `peek connections:list`."
        ),
        "{err}"
    );
}

#[test]
fn removes_a_profile() {
    let h = home("remove");
    peek(
        &h,
        &[
            "connections:add",
            "prod",
            "--host=example.com",
            "--port=",
            "--username=",
            "--private-key=",
        ],
    );

    // No terminal: the confirmation takes its default (no).
    let (code, out, _) = peek(&h, &["connections:remove", "prod"]);
    assert_eq!(code, 0);
    assert!(out.contains("  WARN  Aborted."), "{out}");

    let (code, out, _) = peek(&h, &["connections:remove", "prod", "--force"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("  INFO  Connection \"prod\" removed."),
        "{out}"
    );

    let (code, out, _) = peek(&h, &["connections:remove", "prod", "--force"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("  ERROR  Connection \"prod\" not found."),
        "{out}"
    );
}

#[test]
fn a_missing_required_prompt_fails_without_a_terminal() {
    let h = home("prompt");
    let (code, _, err) = peek(&h, &["connections:add"]);
    assert_eq!(code, 1);
    assert!(err.contains("Profile name is required."), "{err}");
}

#[test]
fn lists_every_command() {
    let h = home("help");
    let (code, out, _) = peek(&h, &["--help"]);
    assert_eq!(code, 0);
    for cmd in [
        "connections:add",
        "connections:list",
        "connections:remove",
        "ls",
        "tree",
        "cat",
        "head",
        "tail",
        "grep",
        "ps",
        "df",
        "free",
        "uptime",
        "systemctl",
        "self-update",
    ] {
        assert!(out.contains(cmd), "{cmd}: {out}");
    }
}

#[test]
fn missing_argument_exits_1() {
    let h = home("usage");
    let (code, _, _) = peek(&h, &["tail", "prod"]);
    assert_eq!(code, 1);
}
