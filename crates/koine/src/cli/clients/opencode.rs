//! OpenCode's global configuration: `opencode.json` and `opencode.jsonc` in
//! its configuration directory (see [`config_dir`]). OpenCode 2.x loads both, `.json` first, and reads
//! each as JSONC (comments and trailing commas allowed). MCP servers merge by
//! name and a later file's value wins, so `.jsonc` overrides `.json`. Its own
//! settings editor writes to the later file that exists, `.jsonc` first.
//!
//! koine rewrites a file only when it is plain JSON: comments or trailing
//! commas would be lost, so for such a file it says what to add by hand.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::{Value, json};

use super::{SERVER, opencode_entry, pretty};
use crate::adapters::profiles::write_private;

/// OpenCode unloads a directory's services, its MCP servers included, after
/// this long without session activity (60 minutes by default). That closes
/// the bridge, and the agent stays offline until the session is used again.
pub const IDLE_KEY: &str = "location_idle_timeout";

const FILES: [&str; 2] = ["opencode.json", "opencode.jsonc"];

/// What an edit of OpenCode's configuration did.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// Written to this file.
    Written(PathBuf),
    /// Already as koine wants it.
    Present,
    /// The user set this other value in this file; kept as it is.
    Kept(PathBuf, Value),
    /// This file has comments or trailing commas: the text says what to add.
    ByHand(PathBuf, String),
}

/// A configuration file that exists: its text and what it holds.
struct Doc {
    path: PathBuf,
    text: String,
    value: Value,
}

/// OpenCode's configuration directory, as OpenCode finds it:
/// `$OPENCODE_CONFIG_DIR`, else `$XDG_CONFIG_HOME/opencode`, else
/// `~/.config/opencode`. An empty variable counts as unset.
pub fn config_dir(home: &Path, env: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let set = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    set("OPENCODE_CONFIG_DIR").unwrap_or_else(|| {
        set("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("opencode")
    })
}

/// The files OpenCode loads from `dir`, in its order, that exist.
fn docs(dir: &Path) -> anyhow::Result<Vec<Doc>> {
    let mut docs = Vec::new();
    for name in FILES {
        let path = dir.join(name);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&strip_jsonc(&text)).with_context(|| {
                format!("{} is not valid JSONC; edit it by hand", path.display())
            })?
        };
        docs.push(Doc { path, text, value });
    }
    Ok(docs)
}

/// The file koine edits: the one OpenCode's own editor writes to, or a new
/// `opencode.json`.
fn target(dir: &Path, docs: &[Doc]) -> PathBuf {
    docs.last()
        .map_or_else(|| dir.join(FILES[0]), |d| d.path.clone())
}

fn lookup<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(value, |node, key| node.get(key))
}

/// Sets `keys` to `value` in `file`, which must not have it yet.
fn set(file: &Path, docs: &[Doc], keys: &[&str], value: Value) -> anyhow::Result<Edit> {
    let doc = docs.iter().find(|d| d.path == file);
    let plain = doc
        .is_none_or(|d| d.text.trim().is_empty() || serde_json::from_str::<Value>(&d.text).is_ok());
    let mut root = doc.map_or_else(|| json!({}), |d| d.value.clone());
    if !plain {
        return Ok(Edit::ByHand(file.to_owned(), by_hand(&root, keys, value)));
    }
    let (last, parents) = keys.split_last().expect("non-empty path");
    let mut node = &mut root;
    for key in parents {
        node = node
            .as_object_mut()
            .with_context(|| format!("{}: unexpected structure", file.display()))?
            .entry(*key)
            .or_insert_with(|| json!({}));
    }
    node.as_object_mut()
        .with_context(|| {
            format!(
                "{}: `{}` is not an object",
                file.display(),
                parents.join(".")
            )
        })?
        .insert((*last).to_owned(), value);
    let mut text = pretty(&root).into_bytes();
    text.push(b'\n');
    write_private(file, &text)?;
    Ok(Edit::Written(file.to_owned()))
}

/// Where in `root` the user adds `keys` = `value`, and the exact text.
fn by_hand(root: &Value, keys: &[&str], value: Value) -> String {
    let depth = (0..keys.len())
        .take_while(|&i| lookup(root, &keys[..=i]).is_some_and(Value::is_object))
        .count();
    let (outer, inner) = keys.split_at(depth);
    let (first, rest) = inner.split_first().expect("the last key is missing");
    let nested = rest.iter().rev().fold(value, |v, key| json!({ (*key): v }));
    let place = if outer.is_empty() {
        "at the top level of the object".to_owned()
    } else {
        let path: Vec<String> = outer.iter().map(|k| format!("\"{k}\"")).collect();
        format!("inside {}", path.join(" → "))
    };
    format!("{place}:\n\n\"{first}\": {}", pretty(&nested))
}

/// Adds the koine MCP server to the configuration in `dir`, unless a file
/// already has it.
pub fn ensure_mcp(dir: &Path) -> anyhow::Result<Edit> {
    let docs = docs(dir)?;
    let keys = ["mcp", "servers", SERVER];
    if docs.iter().any(|d| lookup(&d.value, &keys).is_some()) {
        return Ok(Edit::Present);
    }
    set(&target(dir, &docs), &docs, &keys, opencode_entry())
}

/// Sets `experimental.location_idle_timeout` to `false`, so OpenCode never
/// unloads a directory and closes the bridge with it. Other keys of
/// `experimental` are kept, and a value the user chose is never replaced.
pub fn keep_loaded(dir: &Path) -> anyhow::Result<Edit> {
    let docs = docs(dir)?;
    let keys = ["experimental", IDLE_KEY];
    // The later file wins, as in OpenCode.
    if let Some(doc) = docs
        .iter()
        .rev()
        .find(|d| lookup(&d.value, &keys).is_some())
    {
        let value = lookup(&doc.value, &keys).expect("found").clone();
        return Ok(if value == Value::Bool(false) {
            Edit::Present
        } else {
            Edit::Kept(doc.path.clone(), value)
        });
    }
    set(&target(dir, &docs), &docs, &keys, Value::Bool(false))
}

/// `text` without comments and trailing commas: what OpenCode's JSONC
/// parser accepts, as plain JSON.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    drop_trailing_commas(&out)
}

fn drop_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 1;
                }
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if !matches!(next, Some('}' | ']')) {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn the_directory_is_found_as_opencode_finds_it() {
        let home = Path::new("/users/me");
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                vars.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        assert_eq!(
            config_dir(home, env(&[])),
            Path::new("/users/me/.config/opencode")
        );
        assert_eq!(
            config_dir(home, env(&[("XDG_CONFIG_HOME", "/xdg")])),
            Path::new("/xdg/opencode")
        );
        assert_eq!(
            config_dir(
                home,
                env(&[("XDG_CONFIG_HOME", "/xdg"), ("OPENCODE_CONFIG_DIR", "/oc")])
            ),
            Path::new("/oc")
        );
        assert_eq!(
            config_dir(
                home,
                env(&[("XDG_CONFIG_HOME", ""), ("OPENCODE_CONFIG_DIR", "")])
            ),
            Path::new("/users/me/.config/opencode")
        );
    }

    #[test]
    fn an_existing_koine_entry_is_kept_as_it_is() {
        let home = tempfile::tempdir().unwrap();
        let original = r#"{"mcp":{"servers":{"other":{"command":["other"]},"koine":{"environment":{"KOINE_OPENCODE_SERVICE_FILE":"/custom/service.json"}}}},"theme":"dark"}"#;
        let file = write(home.path(), "opencode.json", original);
        assert_eq!(ensure_mcp(home.path()).unwrap(), Edit::Present);
        assert_eq!(std::fs::read_to_string(file).unwrap(), original);
    }

    #[test]
    fn jsonc_comments_and_trailing_commas_are_read() {
        let text = "{\n  // a comment with \"quotes\", and a comma,\n  \"url\": \"http://x/*not*/y//z\", /* block\n */\n  \"list\": [1, 2,],\n  \"esc\": \"a\\\"b,}\",\n}\n";
        let v: Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
        assert_eq!(
            v,
            json!({ "url": "http://x/*not*/y//z", "list": [1, 2], "esc": "a\"b,}" })
        );
    }

    #[test]
    fn a_new_setup_writes_opencode_json_once() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("opencode.json");
        assert_eq!(
            ensure_mcp(home.path()).unwrap(),
            Edit::Written(file.clone())
        );
        assert_eq!(
            keep_loaded(home.path()).unwrap(),
            Edit::Written(file.clone())
        );
        let written = std::fs::read_to_string(&file).unwrap();
        let v = read(&file);
        assert_eq!(v["mcp"]["servers"]["koine"]["type"], "local");
        assert_eq!(v["experimental"][IDLE_KEY], json!(false));
        assert_eq!(ensure_mcp(home.path()).unwrap(), Edit::Present);
        assert_eq!(keep_loaded(home.path()).unwrap(), Edit::Present);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
    }

    #[test]
    fn a_plain_jsonc_file_is_edited_in_place_and_merged() {
        let home = tempfile::tempdir().unwrap();
        let file = write(
            home.path(),
            "opencode.jsonc",
            r#"{"theme":"dark","experimental":{"subagent_depth":2},"mcp":{"servers":{"other":{"type":"local","command":["x"]}}}}"#,
        );
        assert_eq!(
            ensure_mcp(home.path()).unwrap(),
            Edit::Written(file.clone())
        );
        assert_eq!(
            keep_loaded(home.path()).unwrap(),
            Edit::Written(file.clone())
        );
        assert!(!home.path().join("opencode.json").exists());
        let v = read(&file);
        assert_eq!(v["theme"], "dark");
        assert_eq!(
            v["experimental"],
            json!({ "subagent_depth": 2, IDLE_KEY: false })
        );
        assert_eq!(v["mcp"]["servers"]["other"]["command"], json!(["x"]));
        assert_eq!(v["mcp"]["servers"]["koine"]["codemode"], json!(false));
    }

    #[test]
    fn a_jsonc_file_with_comments_is_never_rewritten() {
        let home = tempfile::tempdir().unwrap();
        let original = "{\n  // mine\n  \"theme\": \"dark\",\n  \"mcp\": { \"servers\": {} },\n}\n";
        let file = write(home.path(), "opencode.jsonc", original);
        let Edit::ByHand(path, how) = ensure_mcp(home.path()).unwrap() else {
            panic!("expected ByHand")
        };
        assert_eq!(path, file);
        assert!(
            how.starts_with("inside \"mcp\" → \"servers\":\n\n\"koine\": {"),
            "{how}"
        );
        assert!(how.contains("\"--target\",\n    \"opencode\""), "{how}");
        let Edit::ByHand(_, how) = keep_loaded(home.path()).unwrap() else {
            panic!("expected ByHand")
        };
        assert_eq!(
            how,
            "at the top level of the object:\n\n\"experimental\": {\n  \"location_idle_timeout\": false\n}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        assert!(!home.path().join("opencode.json").exists());
    }

    #[test]
    fn what_either_file_has_counts_and_jsonc_wins() {
        let home = tempfile::tempdir().unwrap();
        // koine already in .json, by an earlier koine; the user's settings in .jsonc.
        let json_file = write(
            home.path(),
            "opencode.json",
            r#"{"mcp":{"servers":{"koine":{"type":"local"}}},"experimental":{"location_idle_timeout":false}}"#,
        );
        let jsonc = write(
            home.path(),
            "opencode.jsonc",
            "{\n  // mine\n  \"experimental\": { \"location_idle_timeout\": \"2 hours\" },\n}\n",
        );
        assert_eq!(ensure_mcp(home.path()).unwrap(), Edit::Present);
        assert_eq!(
            keep_loaded(home.path()).unwrap(),
            Edit::Kept(jsonc.clone(), json!("2 hours"))
        );
        // Without the user's value, the setting goes where OpenCode reads it last.
        std::fs::write(&jsonc, "{\n  // mine\n  \"experimental\": {},\n}\n").unwrap();
        assert_eq!(keep_loaded(home.path()).unwrap(), Edit::Present);
        std::fs::write(
            &json_file,
            r#"{"mcp":{"servers":{"koine":{"type":"local"}}}}"#,
        )
        .unwrap();
        let Edit::ByHand(path, how) = keep_loaded(home.path()).unwrap() else {
            panic!("expected ByHand")
        };
        assert_eq!(path, jsonc);
        assert_eq!(
            how,
            "inside \"experimental\":\n\n\"location_idle_timeout\": false"
        );
    }

    #[test]
    fn a_users_value_or_a_broken_file_stays_as_it_is() {
        let home = tempfile::tempdir().unwrap();
        for (text, value) in [
            (
                r#"{"experimental":{"location_idle_timeout":"4 hours"}}"#,
                json!("4 hours"),
            ),
            (
                r#"{"experimental":{"location_idle_timeout":true}}"#,
                json!(true),
            ),
        ] {
            let file = write(home.path(), "opencode.json", text);
            assert_eq!(
                keep_loaded(home.path()).unwrap(),
                Edit::Kept(file.clone(), value)
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
        let file = write(home.path(), "opencode.json", r#"{"experimental":"on"}"#);
        let error = keep_loaded(home.path()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("`experimental` is not an object"),
            "{error}"
        );
        let broken = write(home.path(), "opencode.jsonc", "{ \"theme\": ");
        let error = ensure_mcp(home.path()).unwrap_err();
        assert!(error.to_string().contains("not valid JSONC"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            r#"{"experimental":"on"}"#
        );
        assert_eq!(std::fs::read_to_string(&broken).unwrap(), "{ \"theme\": ");
    }
}
