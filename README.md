![peek-rust](banners/peek-rust.png)

# peek-rust

Read-only inspection of remote servers over SSH through named profiles, with table/json/csv output. Built to pair with an LLM investigating a server (list a directory, tail a log, grep for an error, check processes, disk and memory) without handing it a shell. One native `peek` binary.

```console
> peek df prod
+------------+------+------+-----------+-----+------------+
| filesystem | size | used | available | use | mounted_on |
+------------+------+------+-----------+-----+------------+
| /dev/sda1  | 50G  | 20G  | 28G       | 42% | /          |
+------------+------+------+-----------+-----+------------+
```

It replaces [peek-cli](https://github.com/jeffersongoncalves/peek-cli), the PHP version: same command, same profiles file, no runtime to install, starts in milliseconds.

## Why not just `ssh host "<command>"`?

Because a free-form shell can't be made read-only: `find -delete`, `sed -i`, `sort -o`, `tee`, `awk 'BEGIN{system(...)}'`, `;`, `|`, `$( )` and `>` all slip past any filter. `peek` has no `exec` command at all. Each subcommand runs one fixed remote program with fixed flags:

- every argument you pass (path, pattern, unit) is single-quoted for the remote shell, so it can never become a new command, pipe or redirect;
- paths starting with `-` are refused, so a path can't turn into an option (e.g. `-delete` for `find`);
- `ssh` runs with `BatchMode=yes`, so it never stops to ask for a password.

## Requirements

- An `ssh` client on `PATH` (Windows 10+ ships OpenSSH; your `~/.ssh/config`, agent and keys apply as usual)
- Linux targets with GNU coreutils/findutils/procps (`find -printf`, `ps --sort`, `df -x`, `free`)

## Install

**Scoop**

```console
scoop bucket add peek-rust https://github.com/jeffersongoncalves/peek-rust
scoop install peek-rust
```

**winget**

```console
winget install JeffersonGoncalves.PeekRust
```

**Cargo**

```console
cargo install jeffersongoncalves-peek-rust
```

**Download**: grab the archive for your machine from [Releases](https://github.com/jeffersongoncalves/peek-rust/releases) (`x86_64-pc-windows-msvc` for most PCs, `aarch64-pc-windows-msvc` for ARM) and put `peek.exe` in a folder on your `PATH`. Linux (static musl) and macOS builds are there too.

Coming from peek-cli? Run `composer global remove jeffersongoncalves/peek-cli` first so the two `peek` commands don't clash. Your saved profiles keep working.

## Usage

### Connection profiles

Profiles are saved to `~/.peek-cli/config.json` (the same file the PHP version used).

```console
peek connections:add                     # interactive
peek connections:add prod --host=example.com --port=22 --username=deploy --private-key=~/.ssh/id_ed25519
peek connections:add prod --host=prod-alias --port= --username= --private-key=   # everything from ~/.ssh/config
peek connections:list
peek connections:remove prod             # asks first; --force skips the question
```

`--host` may be a `Host` alias from `~/.ssh/config`; leave port, username and key empty to let the SSH config decide. An option left out is asked for interactively. Keys with a passphrase need to be loaded in `ssh-agent` first, since `peek` never prompts.

### Files

```console
peek ls prod /var/www/app
peek tree prod /etc/nginx --depth=2       # skips .git, node_modules, vendor unless --all
peek cat prod /etc/nginx/nginx.conf       # capped at --max-bytes=100000
peek head prod /var/www/app/.env.example --lines=50
peek tail prod /var/log/nginx/error.log --lines=200
peek grep prod "SQLSTATE" /var/www/app/storage/logs --recursive
peek grep prod "timeout|refused" /var/log/syslog --regex --ignore-case --max=50
```

Relative paths start at the SSH user's home directory.

### System

```console
peek uptime prod                           # also a quick connection check
peek ps prod --sort=mem --limit=10
peek df prod                               # --all includes tmpfs, devtmpfs, squashfs, overlay
peek free prod
peek systemctl prod nginx --lines=20       # status only, never start/stop/restart
```

### Output formats

`ls`, `ps`, `df`, `free` and `connections:list` accept `--format=table|json|csv` (default `table`); `tree` and `grep` accept `--format=text|json|csv` (default `text`). `json` is the format to reach for when piping results to an LLM or another program.

### Update

```console
peek self-update           # download the latest release and replace peek
peek self-update --check   # only check
```

If you installed with Scoop, winget or Cargo, update through them instead so they keep track of the version.

## Exit codes

| Code | |
|------|--|
| 0 | success (including "no matches", an inactive/unknown unit for `systemctl`, and an aborted `connections:remove`) |
| 1 | unknown profile, refused path, invalid host, SSH or remote command failure, or a usage error |

Failures print an `ERROR` line on stderr, so stdout stays clean JSON/CSV. Colours are on in a terminal; `NO_COLOR=1` turns them off.

## Development

```console
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release      # target/release/peek(.exe)
```

Releases: bump `version` in `Cargo.toml`, commit, then push a tag with the same version (`git tag 0.2.0 && git push origin 0.2.0`). The workflow builds every target, publishes the release with all archives, and updates the Scoop manifest.

## License

MIT. See [LICENSE.md](LICENSE.md).
