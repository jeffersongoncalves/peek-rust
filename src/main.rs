mod out;
mod parser;
mod ssh;

use clap::{CommandFactory, Parser, Subcommand};
use out::Out;
use parser::{Row, php_int, php_trim};
use serde_json::Value;
use ssh::Connection;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;

const REPO_OWNER: &str = "jeffersongoncalves";
const REPO_NAME: &str = "peek-rust";

/// Read-only inspection of remote servers over SSH with named profiles and
/// table/json/csv output, built for pairing with an LLM.
#[derive(Parser)]
#[command(name = "peek", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Save a named SSH server profile
    #[command(name = "connections:add")]
    ConnectionsAdd {
        /// Profile name (e.g. "prod")
        name: Option<String>,
        /// SSH host, or a Host alias from ~/.ssh/config
        #[arg(long)]
        host: Option<String>,
        /// SSH port (leave empty to use ~/.ssh/config or 22)
        #[arg(long)]
        port: Option<String>,
        /// SSH username (leave empty to use ~/.ssh/config)
        #[arg(long)]
        username: Option<String>,
        /// Path to the SSH private key (leave empty to use ssh-agent/default identity)
        #[arg(long = "private-key")]
        private_key: Option<String>,
    },
    /// List saved SSH server profiles
    #[command(name = "connections:list")]
    ConnectionsList {
        /// table|json|csv
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Remove a saved SSH server profile
    #[command(name = "connections:remove")]
    ConnectionsRemove {
        /// Profile name
        name: String,
        /// Skip confirmation
        #[arg(long)]
        force: bool,
    },
    /// List a remote directory (hidden files included)
    Ls {
        /// Saved connection profile name
        connection: String,
        /// Remote directory (relative paths start at the SSH user's home)
        #[arg(default_value = ".")]
        path: String,
        /// table|json|csv
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Show a remote directory tree
    Tree {
        /// Saved connection profile name
        connection: String,
        /// Remote directory
        #[arg(default_value = ".")]
        path: String,
        /// How many levels deep to go
        #[arg(long, default_value = "2")]
        depth: String,
        /// Also descend into .git, node_modules and vendor
        #[arg(long)]
        all: bool,
        /// text|json|csv
        #[arg(long, default_value = "text")]
        format: String,
    },
    /// Print a remote file, capped at --max-bytes
    Cat {
        /// Saved connection profile name
        connection: String,
        /// Remote file
        path: String,
        /// Stop after this many bytes (protects against dumping a huge file)
        #[arg(long = "max-bytes", default_value = "100000")]
        max_bytes: String,
    },
    /// Print the first lines of a remote file
    Head {
        /// Saved connection profile name
        connection: String,
        /// Remote file
        path: String,
        /// Number of lines
        #[arg(long, default_value = "100")]
        lines: String,
    },
    /// Print the last lines of a remote file
    Tail {
        /// Saved connection profile name
        connection: String,
        /// Remote file (e.g. /var/log/nginx/error.log)
        path: String,
        /// Number of lines
        #[arg(long, default_value = "100")]
        lines: String,
    },
    /// Search a remote file or directory for matching lines
    Grep {
        /// Saved connection profile name
        connection: String,
        /// Text to search for (literal unless --regex)
        pattern: String,
        /// Remote file, or directory with --recursive
        path: String,
        /// Treat the pattern as an extended regex instead of a literal string
        #[arg(long)]
        regex: bool,
        /// Case-insensitive match
        #[arg(long = "ignore-case")]
        ignore_case: bool,
        /// Search a directory recursively (skips .git)
        #[arg(long)]
        recursive: bool,
        /// Stop after this many matching lines
        #[arg(long, default_value = "200")]
        max: String,
        /// text|json|csv
        #[arg(long, default_value = "text")]
        format: String,
    },
    /// List the top remote processes by CPU or memory
    Ps {
        /// Saved connection profile name
        connection: String,
        /// cpu|mem
        #[arg(long, default_value = "cpu")]
        sort: String,
        /// Number of processes to show
        #[arg(long, default_value = "20")]
        limit: String,
        /// table|json|csv
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Show remote disk usage
    Df {
        /// Saved connection profile name
        connection: String,
        /// Include tmpfs, devtmpfs, squashfs and overlay mounts
        #[arg(long)]
        all: bool,
        /// table|json|csv
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Show remote memory and swap usage
    Free {
        /// Saved connection profile name
        connection: String,
        /// table|json|csv
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Show remote uptime and load average (also a quick connection check)
    Uptime {
        /// Saved connection profile name
        connection: String,
    },
    /// Show `systemctl status` for a remote service (status only, never start/stop)
    Systemctl {
        /// Saved connection profile name
        connection: String,
        /// Service unit (e.g. nginx, php8.4-fpm)
        unit: String,
        /// Journal lines to include
        #[arg(long, default_value = "20")]
        lines: String,
    },
    /// Update the peek CLI to the latest version
    SelfUpdate {
        /// Only check for updates without installing
        #[arg(long)]
        check: bool,
    },
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            // Like Symfony Console: usage errors exit 1, help/version exit 0.
            return ExitCode::from(u8::from(e.use_stderr()));
        }
    };
    let out = Out::new();
    let result = match cli.command {
        None => {
            let _ = Cli::command().print_help();
            Ok(true)
        }
        Some(command) => dispatch(&out, command),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            out.fail(&message);
            ExitCode::FAILURE
        }
    }
}

/// `Ok(false)`: the command reported its own failure. `Err`: an uncaught
/// failure (unknown profile, unsafe path, ssh/remote error).
fn dispatch(out: &Out, command: Command) -> Result<bool, String> {
    match command {
        Command::ConnectionsAdd {
            name,
            host,
            port,
            username,
            private_key,
        } => connections_add(out, name, host, port, username, private_key),
        Command::ConnectionsList { format } => {
            let rows = ssh::all()
                .into_iter()
                .map(|c| {
                    row([
                        ("name", c.name.into()),
                        ("host", c.host.into()),
                        ("port", c.port.map_or("-".into(), Value::from)),
                        ("username", c.username.unwrap_or("-".into()).into()),
                        ("private_key", c.private_key.unwrap_or("-".into()).into()),
                    ])
                })
                .collect::<Vec<_>>();
            render_rows(out, &rows, &format);
            Ok(true)
        }
        Command::ConnectionsRemove { name, force } => connections_remove(out, &name, force),
        Command::Ls {
            connection,
            path,
            format,
        } => {
            let argv = args([
                "find",
                safe_path(&path)?,
                "-mindepth",
                "1",
                "-maxdepth",
                "1",
                "-printf",
                "%y\\t%s\\t%TY-%Tm-%Td %TH:%TM\\t%u\\t%m\\t%f\\n",
            ]);
            let output = remote(&connection, &argv, &[0])?;
            render_rows(out, &parser::listing(&output), &format);
            Ok(true)
        }
        Command::Tree {
            connection,
            path,
            depth,
            all,
            format,
        } => {
            let depth = php_int(&depth).max(1).to_string();
            let mut argv = args([
                "find",
                safe_path(&path)?,
                "-mindepth",
                "1",
                "-maxdepth",
                &depth,
            ]);
            if !all {
                argv.extend(args([
                    "(",
                    "-name",
                    ".git",
                    "-o",
                    "-name",
                    "node_modules",
                    "-o",
                    "-name",
                    "vendor",
                    ")",
                    "-prune",
                    "-o",
                ]));
            }
            argv.extend(args(["-printf", "%d\\t%y\\t%P\\n"]));
            let rows = parser::tree(&remote(&connection, &argv, &[0])?);
            if format != "text" {
                render_rows(out, &rows, &format);
                return Ok(true);
            }
            for r in &rows {
                let path = r["path"].as_str().unwrap_or("");
                let depth = r["depth"].as_i64().unwrap_or(1);
                let dir = if r["type"] == "dir" { "/" } else { "" };
                put(format!(
                    "{}{}{dir}\n",
                    "  ".repeat((depth - 1).max(0) as usize),
                    basename(path)
                ));
            }
            Ok(true)
        }
        Command::Cat {
            connection,
            path,
            max_bytes,
        } => {
            let max = php_int(&max_bytes).max(1);
            // One byte more than the cap tells us whether the file was cut.
            let argv = args([
                "head",
                "-c",
                &(max + 1).to_string(),
                "--",
                safe_path(&path)?,
            ]);
            let output = remote_bytes(&connection, &argv, &[0])?;
            let max = max as usize;
            put(&output[..output.len().min(max)]);
            if output.len() > max {
                put("\n");
                out.warn(&format!(
                    "Truncated at {max} bytes. Use --max-bytes, head or tail to see more."
                ));
            }
            Ok(true)
        }
        Command::Head {
            connection,
            path,
            lines,
        } => file_lines(&connection, "head", &path, &lines),
        Command::Tail {
            connection,
            path,
            lines,
        } => file_lines(&connection, "tail", &path, &lines),
        Command::Grep {
            connection,
            pattern,
            path,
            regex,
            ignore_case,
            recursive,
            max,
            format,
        } => {
            let max = php_int(&max).max(1);
            let mut argv = args([
                "grep",
                "-H",
                "-n",
                "-I",
                "-m",
                &max.to_string(),
                if regex { "-E" } else { "-F" },
            ]);
            if ignore_case {
                argv.push("-i".into());
            }
            if recursive {
                argv.extend(args(["-r", "--exclude-dir=.git"]));
            }
            argv.extend(args(["-e", &pattern, "--", safe_path(&path)?]));
            // grep exits 1 when nothing matched; that is an answer, not an error.
            let output = remote(&connection, &argv, &[0, 1])?;
            let lines: Vec<&str> = output
                .trim_end_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
                .split('\n')
                .map(|l| l.strip_suffix('\r').unwrap_or(l))
                .take(max as usize)
                .filter(|l| !l.is_empty())
                .collect();
            if format != "text" {
                render_rows(out, &parser::matches(&lines.join("\n")), &format);
            } else if lines.is_empty() {
                put("(no matches)\n");
            } else {
                put(lines.join("\n") + "\n");
            }
            Ok(true)
        }
        Command::Ps {
            connection,
            sort,
            limit,
            format,
        } => {
            let sort = if sort == "mem" { "-pmem" } else { "-pcpu" };
            let argv = args([
                "ps",
                "-eo",
                "pid,user,pcpu,pmem,etime,args",
                &format!("--sort={sort}"),
            ]);
            let mut rows = parser::processes(&remote(&connection, &argv, &[0])?);
            rows.truncate(php_int(&limit).max(1) as usize);
            render_rows(out, &rows, &format);
            Ok(true)
        }
        Command::Df {
            connection,
            all,
            format,
        } => {
            let mut argv = args(["df", "-hP"]);
            if !all {
                argv.extend(args([
                    "-x", "tmpfs", "-x", "devtmpfs", "-x", "squashfs", "-x", "overlay",
                ]));
            }
            render_rows(
                out,
                &parser::disks(&remote(&connection, &argv, &[0])?),
                &format,
            );
            Ok(true)
        }
        Command::Free { connection, format } => {
            let output = remote(&connection, &args(["free", "-h"]), &[0])?;
            render_rows(out, &parser::memory(&output), &format);
            Ok(true)
        }
        Command::Uptime { connection } => {
            let output = remote(&connection, &args(["uptime"]), &[0])?;
            put(format!("{}\n", php_trim(&output)));
            Ok(true)
        }
        Command::Systemctl {
            connection,
            unit,
            lines,
        } => {
            // systemctl status exits 3 for an inactive unit and 4 for an unknown one; both are answers.
            let argv = args([
                "systemctl",
                "status",
                "--no-pager",
                "--full",
                "-n",
                &php_int(&lines).max(0).to_string(),
                "--",
                &unit,
            ]);
            put(remote_bytes(&connection, &argv, &[0, 3, 4])?);
            Ok(true)
        }
        Command::SelfUpdate { check } => Ok(self_update(out, check)),
    }
}

fn args<const N: usize>(a: [&str; N]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn row<const N: usize>(fields: [(&str, Value); N]) -> Row {
    fields
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

/// Write to stdout, ignoring a closed pipe (`peek ... | head`).
fn put(bytes: impl AsRef<[u8]>) {
    let _ = std::io::stdout().write_all(bytes.as_ref());
}

/// PHP truthiness of a string: "" and "0" are false.
fn truthy(s: &str) -> bool {
    !s.is_empty() && s != "0"
}

fn basename(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// Quoting already stops shell injection; this stops option injection,
/// e.g. a "path" of `-delete` handed to find.
fn safe_path(path: &str) -> Result<&str, String> {
    if path.starts_with('-') {
        return Err(format!(
            "Refusing path \"{path}\": paths may not start with \"-\" (use ./{path} if you really mean it)."
        ));
    }
    Ok(path)
}

/// Runs argv on the host saved under the `connection` profile name.
fn remote_bytes(connection: &str, argv: &[String], ok: &[i32]) -> Result<Vec<u8>, String> {
    ssh::run(&ssh::get_or_fail(connection)?, argv, ok)
}

fn remote(connection: &str, argv: &[String], ok: &[i32]) -> Result<String, String> {
    remote_bytes(connection, argv, ok).map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn file_lines(connection: &str, program: &str, path: &str, lines: &str) -> Result<bool, String> {
    let n = php_int(lines).max(1).to_string();
    let argv = args([program, "-n", &n, "--", safe_path(path)?]);
    put(remote_bytes(connection, &argv, &[0])?);
    Ok(true)
}

/// `(string)` of a row value, the way Symfony's table and PHP's fputcsv see it.
fn cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "1" } else { "" }.into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => f.to_string(),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

/// fputcsv(..., escape: ''): quote fields holding `,` `"` space tab CR LF.
fn csv_line(fields: impl Iterator<Item = String>) -> String {
    let fields: Vec<String> = fields
        .map(|f| {
            if f.contains([',', '"', ' ', '\t', '\r', '\n']) {
                format!("\"{}\"", f.replace('"', "\"\""))
            } else {
                f
            }
        })
        .collect();
    fields.join(",") + "\n"
}

/// Renders rows as table (human), json, or csv (for LLM/pipe consumption).
fn render_rows(out: &Out, rows: &[Row], format: &str) {
    match format {
        "json" => put(ssh::pretty(&rows) + "\n"),
        "csv" => {
            let Some(first) = rows.first() else { return };
            let mut text = csv_line(first.keys().cloned());
            for r in rows {
                text += &csv_line(r.values().map(cell));
            }
            put(text);
        }
        _ => match rows.first() {
            None => put("(no rows)\n"),
            Some(first) => {
                let headers: Vec<&str> = first.keys().map(String::as_str).collect();
                let cells: Vec<Vec<String>> = rows
                    .iter()
                    .map(|r| {
                        headers
                            .iter()
                            .map(|h| r.get(*h).map_or(String::new(), cell))
                            .collect()
                    })
                    .collect();
                out.table(&headers, &cells);
            }
        },
    }
}

// ---- connections ----

/// Laravel Prompts `text()`. Without a terminal it takes the empty default,
/// which fails a required prompt.
fn prompt(label: &str, required: bool) -> Result<String, String> {
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return if required {
            Err(format!("{label} is required."))
        } else {
            Ok(String::new())
        };
    }
    dialoguer::Input::<String>::with_theme(&dialoguer::theme::ColorfulTheme::default())
        .with_prompt(label)
        .allow_empty(!required)
        .interact_text()
        .map_err(|e| e.to_string())
}

fn connections_add(
    out: &Out,
    name: Option<String>,
    host: Option<String>,
    port: Option<String>,
    username: Option<String>,
    private_key: Option<String>,
) -> Result<bool, String> {
    let name = match name.filter(|s| truthy(s)) {
        Some(n) => n,
        None => prompt("Profile name", true)?,
    };
    let host = match host.filter(|s| truthy(s)) {
        Some(h) => h,
        None => prompt("SSH host", true)?,
    };
    if host.starts_with('-') || host.contains([' ', '\t', '\n', '\r', '\x0B', '\x0C']) {
        out.error(&format!("Invalid host \"{host}\"."));
        return Ok(false);
    }
    let port = match port {
        Some(p) => p,
        None => prompt("SSH port", false)?,
    };
    let username = match username {
        Some(u) => u,
        None => prompt("SSH username", false)?,
    };
    let private_key = match private_key {
        Some(k) => k,
        None => prompt("SSH private key path", false)?,
    };

    ssh::save(&Connection {
        name: name.clone(),
        host,
        port: truthy(&port).then(|| php_int(&port)),
        username: truthy(&username).then_some(username),
        private_key: truthy(&private_key).then_some(private_key),
    })
    .map_err(|e| format!("Could not write {}: {e}", ssh::config_path()))?;

    out.info(&format!(
        "Connection \"{name}\" saved to {}",
        ssh::config_path()
    ));
    Ok(true)
}

fn connections_remove(out: &Out, name: &str, force: bool) -> Result<bool, String> {
    let tty = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let confirmed = force
        || (tty
            && dialoguer::Confirm::with_theme(&dialoguer::theme::ColorfulTheme::default())
                .with_prompt(format!("Remove connection \"{name}\"?"))
                .default(false)
                .interact()
                .map_err(|e| e.to_string())?);
    if !confirmed {
        out.warn("Aborted.");
        return Ok(true);
    }
    let removed =
        ssh::forget(name).map_err(|e| format!("Could not write {}: {e}", ssh::config_path()))?;
    if !removed {
        out.error(&format!("Connection \"{name}\" not found."));
        return Ok(false);
    }
    out.info(&format!("Connection \"{name}\" removed."));
    Ok(true)
}

// ---- self-update ----

fn self_update(out: &Out, check: bool) -> bool {
    let current = env!("CARGO_PKG_VERSION");
    out.info(&format!("Current version: <comment>{current}</comment>"));

    let releases = match self_update::backends::github::Update::configure()
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .bin_name("peek")
        .current_version(current)
        .build()
        .and_then(|u| u.get_latest_release())
    {
        Ok(r) => r,
        Err(e) => {
            out.error(&format!("Failed to fetch latest release from GitHub: {e}"));
            return false;
        }
    };
    let Some(release) = releases.latest() else {
        out.error("Invalid release data from GitHub.");
        return false;
    };
    let latest = release.version().trim_start_matches('v').to_string();

    if !self_update::version::bump_is_greater(current, &latest).unwrap_or(false) {
        out.info("You are already using the latest version.");
        return true;
    }
    out.info(&format!(
        "A new version is available: <comment>{latest}</comment>"
    ));
    if check {
        return true;
    }

    let target = self_update::get_target();
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    let asset_name = format!("{REPO_NAME}-{latest}-{target}.{ext}");
    let Some(asset) = release.assets().iter().find(|a| a.name() == asset_name) else {
        out.error(&format!(
            "Release asset {asset_name} not found in the latest release."
        ));
        return false;
    };

    let result = (|| -> Result<(), String> {
        let tmp = std::env::temp_dir().join(format!("peek_{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let archive = tmp.join(&asset_name);
        out.task("Downloading update", || {
            let mut file = std::fs::File::create(&archive).map_err(|e| e.to_string())?;
            self_update::Download::from_url(asset.download_url())
                .request_header("Accept", "application/octet-stream")
                .download_to(&mut file)
                .map_err(|e| format!("Failed to download the update: {e}"))
        })?;
        let bin = format!("peek{}", std::env::consts::EXE_SUFFIX);
        let replaced = out.task("Replacing binary", || {
            self_update::Extract::from_source(&archive)
                .extract_file(&tmp, &bin)
                .map_err(|e| format!("Failed to extract the update: {e}"))?;
            self_replace::self_replace(tmp.join(&bin))
                .map_err(|e| format!("Failed to replace the binary: {e}"))
        });
        let _ = std::fs::remove_dir_all(&tmp);
        replaced
    })();

    if let Err(e) = result {
        out.error(&e);
        return false;
    }
    println!();
    out.info(&format!(
        "Successfully updated to <comment>{latest}</comment>."
    ));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_cells_like_php_strings() {
        assert_eq!(cell(&Value::from(3.0)), "3");
        assert_eq!(cell(&Value::from(12.5)), "12.5");
        assert_eq!(cell(&Value::from(812)), "812");
        assert_eq!(cell(&Value::Null), "");
    }

    #[test]
    fn quotes_csv_like_fputcsv() {
        assert_eq!(
            csv_line(
                ["a", "b c", "say \"hi\"", "x,y"]
                    .map(String::from)
                    .into_iter()
            ),
            "a,\"b c\",\"say \"\"hi\"\"\",\"x,y\"\n"
        );
    }

    #[test]
    fn takes_the_basename_of_a_tree_path() {
        assert_eq!(basename("a/b/c.txt"), "c.txt");
        assert_eq!(basename("top"), "top");
    }
}
