//! Saved connection profiles (`~/.peek-cli/config.json`, shared with the PHP
//! version) and the one way `peek` talks to a server: a fixed argv over `ssh`.

use serde_json::{Map, Value};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TIMEOUT_SECONDS: u64 = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct Connection {
    pub name: String,
    pub host: String,
    pub port: Option<i64>,
    pub username: Option<String>,
    pub private_key: Option<String>,
}

impl Connection {
    /// `user@host`, or just `host` so ~/.ssh/config can supply the user.
    pub fn target(&self) -> String {
        match &self.username {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    fn from_value(name: &str, data: &Value) -> Self {
        let text = |key: &str| match data.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Bool(b)) => Some(if *b { "1".into() } else { String::new() }),
            Some(other) => Some(other.to_string()),
        };
        Self {
            name: name.to_string(),
            host: text("host").unwrap_or_default(),
            port: match data.get("port") {
                None | Some(Value::Null) => None,
                Some(Value::Number(n)) => {
                    Some(n.as_i64().unwrap_or(n.as_f64().unwrap_or(0.0) as i64))
                }
                Some(Value::Bool(b)) => Some(i64::from(*b)),
                Some(Value::String(s)) => Some(crate::parser::php_int(s)),
                Some(_) => Some(1),
            },
            username: text("username"),
            private_key: text("private_key"),
        }
    }

    fn to_value(&self) -> Value {
        serde_json::json!({
            "host": self.host,
            "port": self.port,
            "username": self.username,
            "private_key": self.private_key,
        })
    }
}

// ---- config store: the PHP json-config GlobalScope("peek-cli") ----

/// The PHP version's home resolution: HOME, USERPROFILE, HOMEDRIVE+HOMEPATH, cwd.
pub fn config_path() -> String {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let home = var("HOME")
        .or_else(|| var("USERPROFILE"))
        .or_else(|| Some(var("HOMEDRIVE")? + &var("HOMEPATH")?))
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|d| d.display().to_string())
        })
        .unwrap_or_else(|| ".".into());
    let sep = std::path::MAIN_SEPARATOR;
    format!(
        "{}{sep}.peek-cli{sep}config.json",
        home.trim_end_matches(['/', '\\'])
    )
}

fn config_all() -> Map<String, Value> {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| match v {
            Value::Object(o) => Some(o),
            _ => None,
        })
        .unwrap_or_default()
}

/// PHP `json_encode(..., JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES)`: 4-space indent.
pub fn pretty<T: serde::Serialize>(value: &T) -> String {
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    value.serialize(&mut ser).expect("JSON serializes");
    String::from_utf8(buf).expect("JSON is UTF-8")
}

fn config_save(config: &Map<String, Value>) -> std::io::Result<()> {
    let path = config_path();
    if let Some(dir) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    let eol = if cfg!(windows) { "\r\n" } else { "\n" };
    std::fs::write(&path, pretty(config) + eol)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn stored() -> Vec<(String, Value)> {
    match config_all().remove("connections") {
        Some(Value::Object(o)) => o.into_iter().collect(),
        Some(Value::Array(a)) => a
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => vec![],
    }
}

pub fn all() -> Vec<Connection> {
    stored()
        .iter()
        .map(|(name, data)| Connection::from_value(name, data))
        .collect()
}

pub fn get(name: &str) -> Option<Connection> {
    all().into_iter().find(|c| c.name == name)
}

pub fn get_or_fail(name: &str) -> Result<Connection, String> {
    get(name).ok_or_else(|| {
        format!(
            "Connection \"{name}\" not found. Run `peek connections:add` or `peek connections:list`."
        )
    })
}

fn connections_mut(config: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let entry = config
        .entry("connections")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Array(a) = entry {
        // An emptied list was saved by PHP as `[]`.
        *entry = Value::Object(
            std::mem::take(a)
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
        );
    }
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("connections is an object")
}

pub fn save(connection: &Connection) -> std::io::Result<()> {
    let mut config = config_all();
    connections_mut(&mut config).insert(connection.name.clone(), connection.to_value());
    config_save(&config)
}

pub fn forget(name: &str) -> std::io::Result<bool> {
    if get(name).is_none() {
        return Ok(false);
    }
    let mut config = config_all();
    connections_mut(&mut config).shift_remove(name);
    config_save(&config)?;
    Ok(true)
}

// ---- ssh ----

/// Single-quote for a remote POSIX shell.
pub fn quote(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "'\\''"))
}

pub fn remote_command(argv: &[String]) -> String {
    // LC_ALL=C keeps ps/df/free headers and number formats parseable.
    ["env", "LC_ALL=C"]
        .iter()
        .map(|s| s.to_string())
        .chain(argv.iter().cloned())
        .map(|a| quote(&a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Non-interactive ssh argv; port, key and user left to ~/.ssh/config when unset.
pub fn command(connection: &Connection, argv: &[String]) -> Vec<String> {
    let mut command: Vec<String> = [
        "ssh",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "ConnectTimeout=10",
    ]
    .map(String::from)
    .to_vec();
    if let Some(port) = connection.port {
        command.extend(["-p".into(), port.to_string()]);
    }
    if let Some(key) = &connection.private_key {
        command.extend(["-i".into(), key.clone()]);
    }
    command.extend(["--".into(), connection.target(), remote_command(argv)]);
    command
}

/// Runs a fixed argv on the remote host and returns its stdout. Every argument
/// is single-quoted for the remote POSIX shell, so nothing the caller passes
/// (paths, patterns) can turn into `;`, `|`, `$()` or `>`.
/// `ok` lists exit codes that still mean "here is the output" (grep: 1 = no match).
pub fn run(connection: &Connection, argv: &[String], ok: &[i32]) -> Result<Vec<u8>, String> {
    let cmd = command(connection, argv);
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("SSH connection \"{}\" failed: {e}", connection.name))?;

    let pipe = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    };
    let stdout = pipe(Box::new(child.stdout.take().expect("piped stdout")));
    let stderr = pipe(Box::new(child.stderr.take().expect("piped stderr")));

    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(TIMEOUT_SECONDS) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "The process \"{}\" exceeded the timeout of {TIMEOUT_SECONDS} seconds.",
                cmd.join(" ")
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = stdout.join().unwrap_or_default();
    let err = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    let err = crate::parser::php_trim(&err);
    let code = status.code().unwrap_or(-1);

    if code == 255 {
        let reason = if err.is_empty() {
            "ssh exited with code 255"
        } else {
            err
        };
        return Err(format!(
            "SSH connection \"{}\" failed: {reason}",
            connection.name
        ));
    }
    if !ok.contains(&code) {
        let reason = if err.is_empty() {
            "no error output"
        } else {
            err
        };
        return Err(format!(
            "`{}` on \"{}\" exited with code {code}: {reason}",
            argv[0], connection.name
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn builds_a_non_interactive_ssh_command_with_port_key_and_user() {
        let c = Connection {
            name: "prod".into(),
            host: "example.com".into(),
            port: Some(2222),
            username: Some("deploy".into()),
            private_key: Some("/k/id".into()),
        };
        assert_eq!(
            command(&c, &args(&["uptime"])),
            args(&[
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "ConnectTimeout=10",
                "-p",
                "2222",
                "-i",
                "/k/id",
                "--",
                "deploy@example.com",
                "'env' 'LC_ALL=C' 'uptime'",
            ])
        );
    }

    #[test]
    fn leaves_port_key_and_user_to_ssh_config_when_unset() {
        let c = Connection {
            name: "prod".into(),
            host: "prod-alias".into(),
            port: None,
            username: None,
            private_key: None,
        };
        let cmd = command(&c, &args(&["uptime"]));
        assert!(!cmd.contains(&"-p".into()));
        assert!(!cmd.contains(&"-i".into()));
        assert_eq!(cmd[cmd.len() - 2], "prod-alias");
    }

    #[test]
    fn quotes_every_argument_so_shell_metacharacters_stay_literal() {
        assert_eq!(
            remote_command(&args(&[
                "grep",
                "-e",
                "x'; rm -rf / #",
                "--",
                "$(reboot) | > /etc/passwd"
            ])),
            "'env' 'LC_ALL=C' 'grep' '-e' 'x'\\''; rm -rf / #' '--' '$(reboot) | > /etc/passwd'"
        );
    }

    #[test]
    fn round_trips_arbitrary_arguments_through_a_real_posix_shell() {
        let a = [
            "it's",
            "$(id)",
            "`id`",
            "a;b|c>d",
            "%y\\t%s\\n",
            "*",
            "\"quoted\"",
            "!bang",
        ];
        let script = ["printf", "%s\\n"]
            .iter()
            .chain(a.iter())
            .map(|s| quote(s))
            .collect::<Vec<_>>()
            .join(" ");
        let Ok(out) = Command::new("sh").args(["-c", &script]).output() else {
            eprintln!("no POSIX sh available, skipped");
            return;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            text.trim_end_matches('\n').split('\n').collect::<Vec<_>>(),
            a
        );
    }
}
