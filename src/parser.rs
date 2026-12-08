//! Turns the plain-text output of the remote commands into rows. Every
//! remote command runs under LC_ALL=C, so the formats below are stable.

use serde_json::{Map, Value, json};

pub type Row = Map<String, Value>;

fn row(value: Value) -> Row {
    match value {
        Value::Object(map) => map,
        _ => unreachable!("rows are built from json objects"),
    }
}

fn kind(t: &str) -> String {
    match t {
        "d" => "dir",
        "f" => "file",
        "l" => "link",
        other => other,
    }
    .to_string()
}

/// PHP's `trim()` character set.
pub fn php_trim(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
}

/// PHP's `(int)` cast: leading integer, or 0.
pub fn php_int(s: &str) -> i64 {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0)
}

/// PHP's `(float)` cast on a plain decimal: leading number, or 0.
fn php_float(s: &str) -> f64 {
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0.0)
}

/// `preg_split('/\s+/', $s, $limit)`: the last field keeps its inner spaces.
pub fn split_ws(s: &str, limit: usize) -> Vec<&str> {
    let mut fields = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        if fields.len() + 1 == limit {
            fields.push(rest);
            break;
        }
        match rest.find(char::is_whitespace) {
            Some(i) => {
                fields.push(&rest[..i]);
                rest = rest[i..].trim_start();
            }
            None => {
                fields.push(rest);
                break;
            }
        }
    }
    fields
}

/// Non-blank lines, `\r\n` or `\n` separated.
pub fn lines(output: &str) -> Vec<&str> {
    output
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !php_trim(l).is_empty())
        .collect()
}

/// `find -printf '%y\t%s\t%TY-%Tm-%Td %TH:%TM\t%u\t%m\t%f\n'`, sorted by name.
pub fn listing(output: &str) -> Vec<Row> {
    let mut rows: Vec<(String, Row)> = lines(output)
        .into_iter()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(6, '\t').collect();
            (f.len() == 6).then(|| {
                (
                    f[5].to_string(),
                    row(json!({
                        "name": f[5],
                        "type": kind(f[0]),
                        "size": php_int(f[1]),
                        "modified": f[2],
                        "owner": f[3],
                        "mode": f[4],
                    })),
                )
            })
        })
        .collect();
    rows.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// `find -printf '%d\t%y\t%P\n'`, sorted so children follow their parent.
pub fn tree(output: &str) -> Vec<Row> {
    let mut rows: Vec<(Vec<u8>, Row)> = lines(output)
        .into_iter()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(3, '\t').collect();
            (f.len() == 3).then(|| {
                // "/" -> "\0" so "a/b" sorts right after "a", before "a-b".
                let key = f[2]
                    .bytes()
                    .map(|b| if b == b'/' { 0 } else { b })
                    .collect();
                (
                    key,
                    row(json!({ "path": f[2], "type": kind(f[1]), "depth": php_int(f[0]) })),
                )
            })
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// `ps -eo pid,user,pcpu,pmem,etime,args`
pub fn processes(output: &str) -> Vec<Row> {
    lines(output)
        .into_iter()
        .skip(1)
        .filter_map(|line| {
            let f = split_ws(php_trim(line), 6);
            (f.len() == 6).then(|| {
                row(json!({
                    "pid": php_int(f[0]),
                    "user": f[1],
                    "cpu": php_float(f[2]),
                    "mem": php_float(f[3]),
                    "elapsed": f[4],
                    "command": f[5],
                }))
            })
        })
        .collect()
}

/// `df -hP`
pub fn disks(output: &str) -> Vec<Row> {
    lines(output)
        .into_iter()
        .skip(1)
        .filter_map(|line| {
            let f = split_ws(php_trim(line), 6);
            (f.len() == 6).then(|| {
                row(json!({
                    "filesystem": f[0],
                    "size": f[1],
                    "used": f[2],
                    "available": f[3],
                    "use": f[4],
                    "mounted_on": f[5],
                }))
            })
        })
        .collect()
}

/// `free -h`: a header row of column names, then `Mem:` / `Swap:` rows
/// (Swap has fewer values, the missing ones come back null).
pub fn memory(output: &str) -> Vec<Row> {
    let lines = lines(output);
    let Some((header, rest)) = lines.split_first() else {
        return vec![];
    };
    let columns = split_ws(php_trim(header), usize::MAX);
    rest.iter()
        .map(|line| {
            let fields = split_ws(php_trim(line), usize::MAX);
            let mut row = Row::new();
            let label = fields.first().copied().unwrap_or("");
            row.insert("type".into(), label.trim_end_matches(':').into());
            for (i, column) in columns.iter().enumerate() {
                row.insert(
                    (*column).into(),
                    fields.get(i + 1).map_or(Value::Null, |v| (*v).into()),
                );
            }
            row
        })
        .collect()
}

/// `grep -H -n`: `file:line:text` (lazy file match, colons stay in the text).
pub fn matches(output: &str) -> Vec<Row> {
    lines(output)
        .into_iter()
        .filter_map(|line| {
            let mut from = 0;
            while let Some(i) = line[from..].find(':') {
                let start = from + i + 1;
                let digits = line[start..].bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 && line[start + digits..].starts_with(':') {
                    return Some(row(json!({
                        "file": &line[..from + i],
                        "line": php_int(&line[start..start + digits]),
                        "text": &line[start + digits + 1..],
                    })));
                }
                from = start;
            }
            None
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_find_listing_sorted_by_name() {
        let rows = listing(
            "f\t120\t2026-10-20 10:00\twww\t644\tindex.php\nd\t4096\t2026-10-19 09:30\troot\t755\tapp\n",
        );
        assert_eq!(
            Value::from(rows.into_iter().map(Value::Object).collect::<Vec<_>>()),
            json!([
                {"name": "app", "type": "dir", "size": 4096, "modified": "2026-10-19 09:30", "owner": "root", "mode": "755"},
                {"name": "index.php", "type": "file", "size": 120, "modified": "2026-10-20 10:00", "owner": "www", "mode": "644"},
            ])
        );
    }

    #[test]
    fn sorts_a_tree_so_children_follow_their_parent() {
        let rows = tree("1\td\ta-b\n2\tf\ta/x.txt\n1\td\ta\n");
        let paths: Vec<&str> = rows.iter().map(|r| r["path"].as_str().unwrap()).collect();
        assert_eq!(paths, ["a", "a/x.txt", "a-b"]);
    }

    #[test]
    fn parses_ps_output_keeping_spaces_in_the_command() {
        let output = "    PID USER     %CPU %MEM     ELAPSED COMMAND\n   812 www-data 12.5  3.1    01:02:03 php-fpm: pool www\n";
        assert_eq!(
            Value::Object(processes(output).remove(0)),
            json!({"pid": 812, "user": "www-data", "cpu": 12.5, "mem": 3.1, "elapsed": "01:02:03", "command": "php-fpm: pool www"})
        );
    }

    #[test]
    fn parses_df_output() {
        let output = "Filesystem      Size  Used Avail Use% Mounted on\n/dev/sda1        50G   20G   28G  42% /\n";
        assert_eq!(
            Value::Object(disks(output).remove(0)),
            json!({"filesystem": "/dev/sda1", "size": "50G", "used": "20G", "available": "28G", "use": "42%", "mounted_on": "/"})
        );
    }

    #[test]
    fn parses_free_output_padding_the_shorter_swap_row() {
        let output = "               total        used        free      shared  buff/cache   available\nMem:           3.8Gi       1.2Gi       400Mi        10Mi       2.2Gi       2.4Gi\nSwap:          1.0Gi          0B       1.0Gi\n";
        let rows = memory(output);
        assert_eq!(rows[0]["type"], "Mem");
        assert_eq!(rows[0]["total"], "3.8Gi");
        assert_eq!(rows[0]["available"], "2.4Gi");
        assert_eq!(rows[1]["type"], "Swap");
        assert_eq!(rows[1]["total"], "1.0Gi");
        assert_eq!(rows[1]["shared"], Value::Null);
        let keys: Vec<&String> = rows[0].keys().collect();
        assert_eq!(
            keys,
            [
                "type",
                "total",
                "used",
                "free",
                "shared",
                "buff/cache",
                "available"
            ]
        );
    }

    #[test]
    fn parses_grep_matches_keeping_colons_in_the_text() {
        assert_eq!(
            Value::Object(matches("/var/log/app.log:42:ERROR: db: timeout\n").remove(0)),
            json!({"file": "/var/log/app.log", "line": 42, "text": "ERROR: db: timeout"})
        );
        assert_eq!(
            matches("a:b:7:x\n")[0]["file"],
            "a:b",
            "lazy match skips a non-numeric middle field"
        );
    }

    #[test]
    fn casts_like_php() {
        assert_eq!(php_int("20"), 20);
        assert_eq!(php_int("50abc"), 50);
        assert_eq!(php_int("abc"), 0);
        assert_eq!(php_float("12.5"), 12.5);
        assert_eq!(split_ws("a  b c d", 3), ["a", "b", "c d"]);
    }
}
