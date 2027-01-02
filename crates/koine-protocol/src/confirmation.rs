//! What is recorded of each confirmation an agent asks for: a command with
//! its secrets covered, the group of similar commands it belongs to, the
//! forms that keep an allow rule from matching it, and whether it is risky.
//!
//! Covering is by known shapes, so it can miss one: whoever keeps these
//! texts treats them as private all the same.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::MessageId;

/// Longest command kept, in characters.
pub const MAX_COMMAND: usize = 500;
/// Longest group, in characters.
pub const MAX_GROUP: usize = 200;
/// What stands for something covered.
pub const HIDDEN: &str = "[hidden]";
/// What stands for a word that changes from one command to the next.
pub const ANY: &str = "<x>";

/// Why the client asks, as far as it lets anyone know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// No rule of the client covers it.
    NoRule,
    /// An allow rule would cover it, but for its form (see [`Form`]).
    BrokenByForm,
    /// A rule of the client says to ask.
    AskRule,
    /// It asks to run outside the sandbox.
    OutsideSandbox,
    /// It asks for access to the network.
    Network,
    /// The client's configuration ends in asking; which part is not known.
    ClientSettings,
    /// Not known.
    #[serde(other)]
    Unknown,
}

/// Why the confirmation stayed in the client, out of the operator's sight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Left {
    /// The panel does not manage the conversation.
    NotManaged,
    /// Its text does not fit in a request.
    TooLong,
    /// It looks like it carries a secret.
    Secret,
    /// A tool the panel does not review.
    NotReviewed,
    /// koined could not be asked, or did not keep it.
    Unavailable,
    /// Not known.
    #[serde(other)]
    Unknown,
}

/// A form of a command line that prefix rules do not match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Several commands joined with `&&`, `||`, `;` or `&`.
    Chained,
    /// Joined with `|`.
    Piped,
    /// Input or output sent elsewhere.
    Redirected,
    /// `$(...)` or backquotes.
    Substitution,
    /// `$NAME`.
    Variable,
    /// `{a,b}`, `( ... )` or `{ ...; }`.
    Braces,
    /// Variables set before the command, or `env`.
    EnvPrefix,
    /// The program by its path.
    ProgramPath,
    /// More than one line.
    SeveralLines,
    /// Text for the command inside the line (`<<`).
    EmbeddedText,
    /// A quote that is not closed: what it would run cannot be told.
    OpenQuote,
}

/// What a bridge tells koined about one confirmation: more about a request
/// koined already has (`request`), or one that stayed in the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmationReport {
    /// The request it completes; `None` for one that koined never saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<MessageId>,
    /// When it was asked.
    pub at: DateTime<Utc>,
    /// Client tool or permission name.
    pub tool: String,
    /// Client that asked (`antigravity`, `codex`, `opencode`).
    pub client: String,
    /// Working directory.
    pub cwd: String,
    /// The command or paths, already through [`cover`].
    #[serde(default)]
    pub command: String,
    /// Its group and forms, taken before anything was covered.
    #[serde(default)]
    pub shape: Shape,
    /// Why the client asks.
    #[serde(default = "unknown_why")]
    pub why: Why,
    /// Why it stayed in the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    /// The call it is about, in the client: what was left to the client and
    /// then asked of the operator is one entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// The request is a prompt already in the client's terminal, which only
    /// takes a Yes or a No.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt: bool,
    /// What the client did once nobody answered the request in time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<Unanswered>,
}

/// What a client does when nobody answers in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unanswered {
    /// It did not run it, and told the agent.
    NotRun,
    /// It asks in its terminal, or decides by its own rules.
    LeftToClient,
    /// From a newer bridge.
    #[serde(other)]
    Unknown,
}

fn unknown_why() -> Why {
    Why::Unknown
}

/// What a command is like, apart from its details.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    /// The command with what changes taken out: `cargo test -p <x>`. All
    /// its parts, when it has several.
    #[serde(default)]
    pub group: String,
    /// The forms that keep a rule from matching.
    #[serde(default)]
    pub forms: Vec<Form>,
    /// Never to be allowed by a rule koine suggests.
    #[serde(default)]
    pub risky: bool,
}

// ---------- words ----------

/// A piece of a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A word as the shell would read it, quotes gone, and whether it had
    /// any.
    Word(String, bool),
    /// `&&`, `|`, `>`, `(`...
    Operator(String),
}

/// Splits a line as a shell does, near enough to group it: nothing is
/// expanded, and an open quote runs to the end, which the flag tells.
fn tokens(line: &str) -> (Vec<Token>, bool) {
    let mut open = false;
    // How many `$(` are not closed: their `)` is no group of commands.
    let mut inside = 0_usize;
    let mut out = Vec::new();
    let mut word: Option<(String, bool)> = None;
    let mut chars = line.chars().peekable();
    let flush = |word: &mut Option<(String, bool)>, out: &mut Vec<Token>| {
        if let Some((text, quoted)) = word.take() {
            out.push(Token::Word(text, quoted));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                let (text, quoted) = word.get_or_insert_with(Default::default);
                *quoted = true;
                open = true;
                while let Some(q) = chars.next() {
                    if q == c {
                        open = false;
                        break;
                    }
                    if q == '\\' && c == '"' {
                        text.extend(chars.next());
                    } else {
                        text.push(q);
                    }
                }
            }
            '\\' => {
                // A line that goes on is one line.
                if chars.next_if_eq(&'\n').is_none() {
                    let next = chars.next();
                    word.get_or_insert_with(Default::default).0.extend(next);
                }
            }
            '\n' => {
                flush(&mut word, &mut out);
                out.push(Token::Operator(";".into()));
            }
            c if c.is_whitespace() => flush(&mut word, &mut out),
            '&' | '|' | ';' | '<' | '>' | '(' | ')' => {
                // `2>` and `$(`: the mark belongs to the operator.
                if c == '(' && word.as_ref().is_some_and(|(w, _)| w.ends_with('$')) {
                    word.get_or_insert_with(Default::default).0.push(c);
                    inside += 1;
                    continue;
                }
                if c == ')' && inside > 0 {
                    word.get_or_insert_with(Default::default).0.push(c);
                    inside -= 1;
                    continue;
                }
                flush(&mut word, &mut out);
                let mut op = c.to_string();
                while let Some(next) = chars.next_if(|n| match op.as_str() {
                    "&" => matches!(n, '&' | '>'),
                    "|" => matches!(n, '|' | '&'),
                    "<" => matches!(n, '<' | '&'),
                    ">" | "&>" => matches!(n, '>' | '&' | '|'),
                    "<<" => *n == '<',
                    _ => false,
                }) {
                    op.push(next);
                }
                out.push(Token::Operator(op));
            }
            c => word.get_or_insert_with(Default::default).0.push(c),
        }
    }
    flush(&mut word, &mut out);
    (out, open)
}

fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `NAME` of a `NAME=value` word.
fn assigned(word: &str) -> Option<&str> {
    word.split_once('=').map(|(n, _)| n).filter(|n| is_name(n))
}

// ---------- groups ----------

/// Programs that run whatever they are given, without any version at the
/// end of their name.
const RUNNERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "busybox",
    "python",
    "pypy",
    "ipython",
    "node",
    "nodejs",
    "tsx",
    "ts-node",
    "perl",
    "ruby",
    "deno",
    "bun",
    "php",
    "lua",
    "java",
    "awk",
    "gawk",
    "env",
    "xargs",
    "parallel",
    "eval",
    "exec",
    "source",
    ".",
    "command",
    "nohup",
    "nice",
    "time",
    "timeout",
    "watch",
    "script",
    "expect",
    "ssh",
    "osascript",
    "powershell",
    "pwsh",
    "npx",
    "uvx",
    "pipx",
    "bunx",
    "docker",
    "podman",
    "kubectl",
    "tmux",
    "screen",
    "find",
    "fd",
];

/// Whether `name` runs other code, whatever its version: `python3.12`.
fn is_runner(name: &str) -> bool {
    let plain = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    RUNNERS.contains(&name) || RUNNERS.contains(&plain)
}

/// Whether the program `name` runs whatever it is given, so that knowing
/// its name says nothing of what it will do.
pub fn runs_anything(name: &str) -> bool {
    is_runner(name)
}

/// Whether the program `name` does different things by its next word.
pub fn has_actions(name: &str) -> bool {
    WITH_ACTIONS.contains(&name)
}

/// Programs and subcommands whose effect goes past the project, or cannot
/// be undone.
const RISKY: &[&str] = &[
    "rm",
    "rmdir",
    "unlink",
    "shred",
    "dd",
    "mkfs",
    "truncate",
    "sudo",
    "su",
    "doas",
    "chmod",
    "chown",
    "kill",
    "pkill",
    "killall",
    "push",
    "scp",
    "rsync",
    "sftp",
    "curl",
    "wget",
    "nc",
    "systemctl",
    "launchctl",
    "service",
    "crontab",
    "at",
    "reboot",
    "shutdown",
    "mount",
    "umount",
    "clean",
    "reset",
    "prune",
    "purge",
    "delete",
    "destroy",
    "drop",
    "remove",
    "uninstall",
    "publish",
    "deploy",
    "release",
    "login",
    "logout",
    "apply",
    "restore",
    "rebase",
    "gh",
    "aws",
    "gcloud",
    "terraform",
    "psql",
    "mysql",
    "sqlite3",
    "redis-cli",
    "adb",
    "security",
    "defaults",
    "tee",
    "mv",
    "ln",
    "install",
];

fn base(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Programs that do different things by their next word, and the options
/// before it that take a value: `git -C <x> push` is a push.
const WITH_ACTIONS: &[&str] = &[
    "git",
    "docker",
    "podman",
    "compose",
    "cargo",
    "gh",
    "npm",
    "pnpm",
    "yarn",
    "kubectl",
    "helm",
    "systemctl",
    "uv",
    "go",
    "rustup",
    "brew",
    "koine",
    "make",
    "just",
];
const TAKES_VALUE: &[&str] = &[
    "-C",
    "-c",
    "-f",
    "-p",
    "-H",
    "-R",
    "-n",
    "--git-dir",
    "--work-tree",
    "--file",
    "--env-file",
    "--project-name",
    "--project-directory",
    "--profile",
    "--context",
    "--host",
    "--repo",
    "--prefix",
    "--config",
    "--manifest-path",
    "--namespace",
    "--directory",
];

/// A word that names an action, such as `test` in `cargo test`.
fn is_subcommand(word: &str) -> bool {
    (2..=20).contains(&word.len())
        && word.starts_with(|c: char| c.is_ascii_lowercase())
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-' || c == ':')
}

fn is_option(word: &str) -> bool {
    let name = word.trim_start_matches('-');
    word.len() > name.len()
        && word.len() - name.len() <= 2
        && (1..=30).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_uppercase() || c == '-')
}

/// One simple command without what changes, its forms and its risk.
fn simple(words: &[(String, bool)], forms: &mut Vec<Form>, risky: &mut bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut rest = words;
    while let Some(((word, _), more)) = rest.split_first()
        && assigned(word).is_some()
    {
        forms.push(Form::EnvPrefix);
        if out.is_empty() {
            out.push(format!("VAR={ANY}"));
        }
        rest = more;
    }
    let Some(((program, _), arguments)) = rest.split_first() else {
        return out.join(" ");
    };
    if program.contains('/') {
        forms.push(Form::ProgramPath);
    }
    let name = base(program);
    if name == "env" {
        forms.push(Form::EnvPrefix);
    }
    let plain = |w: &str| {
        w.len() <= 30
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
    };
    out.push(if plain(name) { name } else { ANY }.to_owned());
    *risky |= is_runner(name) || RISKY.contains(&name);
    let any = |out: &mut Vec<String>| {
        if out.last().is_none_or(|l| l != ANY) {
            out.push(ANY.to_owned());
        }
    };
    let mut naming = true;
    // Whether the action is still to come, and a value before it.
    let mut before = WITH_ACTIONS.contains(&name);
    let mut value = false;
    for (word, quoted) in arguments {
        if std::mem::take(&mut value) {
            any(&mut out);
        } else if before && !quoted && word.starts_with('-') && word.len() > 1 {
            value = TAKES_VALUE.contains(&word.as_str());
            // `git -c name=value` can run anything.
            *risky |= name == "git" && word == "-c";
            let option = word.split('=').next().unwrap_or(word);
            out.push(if !is_option(option) {
                ANY.to_owned()
            } else if option == word {
                word.clone()
            } else {
                format!("{option}={ANY}")
            });
        } else if before && !quoted && is_subcommand(word) {
            *risky |= RISKY.contains(&word.as_str()) || word == "run";
            out.push(word.clone());
            // `docker compose -f x up`: another action is to come.
            before = word == "compose";
        } else if *quoted {
            naming = false;
            any(&mut out);
        } else if is_option(word) {
            naming = false;
            // `-rf`, `--delete`, `--force`: they change what it does.
            *risky |= matches!(
                word.trim_start_matches('-'),
                "delete" | "force" | "no-verify" | "hard" | "prune" | "f" | "rf" | "fr"
                    // They take code to run.
                    | "exec" | "c" | "e" | "eval"
            ) || (name == "sed" && word.starts_with("-i"));
            out.push(word.clone());
        } else if let Some((option, _)) = word.split_once('=').filter(|(o, _)| is_option(o)) {
            naming = false;
            out.push(format!("{option}={ANY}"));
        } else if naming && is_subcommand(word) {
            // `npm run x`, `cargo run`: code of the project.
            *risky |= RISKY.contains(&word.as_str()) || word == "run";
            out.push(word.clone());
            // After a few, they are mostly names: `git fetch origin main`.
            naming = out.len() < 4;
        } else {
            naming = false;
            any(&mut out);
        }
    }
    out.join(" ")
}

/// What `command` is like. For anything but a command line, `tool` is the
/// group.
pub fn shape(tool: &str, command: Option<&str>) -> Shape {
    let Some(command) = command.map(str::trim).filter(|c| !c.is_empty()) else {
        return Shape {
            group: cut(tool, MAX_GROUP),
            ..Shape::default()
        };
    };
    let mut forms = Vec::new();
    // What comes after `<<` is text for the command, not commands.
    let line = match embedded(command) {
        Some(at) => {
            forms.push(Form::EmbeddedText);
            &command[..at]
        }
        None => command,
    };
    if line.trim().contains('\n') {
        forms.push(Form::SeveralLines);
    }
    if line.contains("$(") || line.contains('`') {
        forms.push(Form::Substitution);
    }
    let after_dollar = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '{';
    if line
        .match_indices('$')
        .any(|(i, _)| line[i + 1..].starts_with(after_dollar))
    {
        forms.push(Form::Variable);
    }
    let mut risky = forms.contains(&Form::Substitution);
    let mut groups: Vec<String> = Vec::new();
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut skip = false;
    let mut end = |words: &mut Vec<(String, bool)>, forms: &mut Vec<Form>, risky: &mut bool| {
        if !words.is_empty() {
            let group = simple(words, forms, risky);
            // The same again adds nothing.
            if !group.is_empty() && !groups.contains(&group) {
                groups.push(group);
            }
            words.clear();
        }
    };
    let (all, open) = tokens(line);
    for token in all {
        match token {
            Token::Word(..) if skip => skip = false,
            Token::Word(word, quoted) => {
                if !quoted && word.contains('{') && (word.contains(',') || word == "{") {
                    forms.push(Form::Braces);
                }
                words.push((word, quoted));
            }
            Token::Operator(op) => match op.as_str() {
                "(" | ")" => {
                    forms.push(Form::Braces);
                    end(&mut words, &mut forms, &mut risky);
                }
                "|" | "|&" => {
                    forms.push(Form::Piped);
                    end(&mut words, &mut forms, &mut risky);
                }
                op if op.contains(['<', '>']) => {
                    forms.push(Form::Redirected);
                    // `2>`: the number is not a word of the command.
                    if words
                        .last()
                        .is_some_and(|(w, q)| !q && matches!(w.as_str(), "1" | "2"))
                    {
                        words.pop();
                    }
                    // Writing over a file is not undone.
                    risky |= op.contains('>') && !op.ends_with('&');
                    skip = true;
                }
                _ => {
                    // The end of a line that has only one is no chain.
                    forms.push(Form::Chained);
                    end(&mut words, &mut forms, &mut risky);
                }
            },
        }
    }
    end(&mut words, &mut forms, &mut risky);
    if open {
        forms.push(Form::OpenQuote);
        risky = true;
        groups = vec![format!("{} (a quote is not closed)", groups.join(" ; "))];
    }
    forms.sort_unstable();
    forms.dedup();
    if groups.len() < 2 && !open {
        // `ls;` or an empty line: nothing was chained to it.
        let again = line.trim_end_matches([';', '\n', ' ', '&']);
        if !again.contains([';', '&', '\n']) {
            forms.retain(|f| *f != Form::Chained);
        }
    }
    Shape {
        group: cut(&groups.join(" ; "), MAX_GROUP),
        forms,
        risky,
    }
}

/// The simple commands of a line, each as a rule would read it alone: its
/// words, without variables before it, redirections or the program's path.
pub fn parts(command: &str) -> Vec<Vec<String>> {
    let line = embedded(command).map_or(command, |at| &command[..at]);
    let mut all: Vec<Vec<String>> = vec![Vec::new()];
    let mut skip = false;
    for token in tokens(line).0 {
        match token {
            Token::Word(..) if skip => skip = false,
            Token::Word(word, quoted) => {
                let part = all.last_mut().expect("starts with one");
                if part.is_empty() && !quoted && assigned(&word).is_some() {
                    continue;
                }
                part.push(if part.is_empty() {
                    base(&word).to_owned()
                } else {
                    word
                });
            }
            Token::Operator(op) if op.contains(['<', '>']) => {
                let part = all.last_mut().expect("starts with one");
                if part.last().is_some_and(|w| w == "1" || w == "2") {
                    part.pop();
                }
                skip = true;
            }
            Token::Operator(_) => all.push(Vec::new()),
        }
    }
    all.retain(|p| !p.is_empty());
    all
}

/// Where the text given to a command inside its own line starts.
fn embedded(command: &str) -> Option<usize> {
    let at = command.find("<<")?;
    (!command[at..].starts_with("<<<")).then_some(at)
}

/// At most `max` characters of `text`, saying so when it is cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 1).collect();
    format!("{kept}…")
}

// ---------- covering ----------

/// Names whose value is not to be kept.
const SECRET_NAMES: &[&str] = &[
    "pass",
    "pwd",
    "token",
    "secret",
    "key",
    "auth",
    "credential",
    "cookie",
    "session",
    "bearer",
    "private",
    "signature",
    "otp",
    "pin",
    "dsn",
    "conn",
];

/// How known keys start.
const KEY_STARTS: &[&str] = &[
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "sk-",
    "sk_",
    "pk_",
    "rk_",
    "xox",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "eyJ",
    "npm_",
    "hf_",
    "koi_",
    "dop_",
    "shpat_",
    "SG.",
    "ops_",
    "age-secret-key-",
    "AGE-SECRET-KEY-",
];

fn names_a_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_NAMES.iter().any(|s| name.contains(s))
}

/// Characters keys and tokens are made of.
fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-+=.~".contains(c)
}

/// Whether a run of [`is_key_char`] looks like a key, a token or a hash.
fn looks_like_key(run: &str) -> bool {
    if KEY_STARTS.iter().any(|s| run.starts_with(s)) && run.len() >= 8 {
        return true;
    }
    let has = |f: fn(&char) -> bool| run.chars().any(|c| f(&c));
    run.len() >= 20
        && has(char::is_ascii_digit)
        && (has(char::is_ascii_uppercase) || has(char::is_ascii_lowercase))
        // `koine-confirmations-sample-2026.tar.gz` is a name.
        && run
            .split(['-', '.', '_', '='])
            .any(|p| p.len() >= 16 && p.chars().any(|c| c.is_ascii_digit()))
}

/// `text` without what looks like a key, credentials in addresses and the
/// home directory's owner.
fn cover_word(text: &str) -> String {
    let mut text = text.to_owned();
    let mut from = 0;
    // scheme://user:secret@host
    while let Some(start) = text[from..].find("://").map(|i| from + i + 3) {
        let end = text[start..]
            .find(|c: char| c == '/' || c.is_whitespace() || c == '\'' || c == '"')
            .map_or(text.len(), |i| start + i);
        if let Some(at) = text[start..end].rfind('@') {
            text.replace_range(start..start + at, HIDDEN);
            from = start + HIDDEN.len();
        } else {
            from = end;
        }
    }
    for home in ["/home/", "/Users/"] {
        let mut from = 0;
        while let Some(at) = text[from..].find(home).map(|i| from + i) {
            let owner = at + home.len();
            let end = text[owner..]
                .find(|c: char| !(c.is_alphanumeric() || "._-".contains(c)))
                .map_or(text.len(), |i| owner + i);
            text.replace_range(at..end, "~");
            from = at + 1;
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        out.push_str(if looks_like_key(run) { HIDDEN } else { run });
        run.clear();
    };
    for c in text.chars() {
        if is_key_char(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A piece of a line as it is written: a word with its quotes, or what is
/// between words.
fn written(line: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        let word = quote.is_some() || escaped || !(c.is_whitespace() || "&|;<>()".contains(c));
        if word != in_word && i > start {
            out.push((&line[start..i], in_word));
            start = i;
        }
        in_word = word;
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && (c == '\'' || c == '"') {
            quote = Some(c);
        }
    }
    if start < line.len() {
        out.push((&line[start..], in_word));
    }
    out
}

/// Which value of the next word is private, after an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Nothing to hide.
    Shown,
    /// Whatever it is.
    Any,
    /// Only one holding this: `-H 'Key: v'`, `-u user:pw`, `-b name=v`.
    Holding(char),
}

/// What of the next word to hide after `option`. `-H`, `-u` and `-b` are
/// curl's header, user and cookie, whatever runs curl (`docker exec … curl`,
/// `ssh host curl`, `xargs curl`, grpcurl): their value is hidden when it
/// has that shape, `:` for the first two and `=` for the cookie, so that
/// `git worktree add -b feat/x`, `sudo -u postgres` or `sort -u` stay.
fn hides_next(option: &str, program: &str) -> Next {
    let name = option.trim_start_matches('-');
    if !option.starts_with('-') || option.contains('=') {
        return Next::Shown;
    }
    if names_a_secret(name) || option == "--cookie" {
        return Next::Any;
    }
    let curl = matches!(program, "curl" | "wget" | "http" | "https" | "xh");
    match option {
        "-H" | "--header" | "-u" | "--user" | "-b" if curl => Next::Any,
        "-H" | "--header" | "-u" | "--user" => Next::Holding(':'),
        "-b" => Next::Holding('='),
        _ => Next::Shown,
    }
}

/// The program a command line runs, past variables set for it and
/// wrappers: `sudo -E env A=b curl …` is curl.
fn program_of(word: &str, current: &str) -> Option<String> {
    let bare = word.trim_matches(['\'', '"']);
    let base = bare.rsplit('/').next().unwrap_or(bare);
    if current.is_empty() {
        if bare.split_once('=').is_some_and(|(n, _)| is_name(n)) || base.starts_with('-') {
            return None;
        }
        return Some(
            if matches!(
                base,
                "sudo" | "env" | "time" | "nice" | "exec" | "command" | "nohup"
            ) {
                String::new()
            } else {
                base.to_owned()
            },
        );
    }
    None
}

/// The command to keep: secrets of known shapes covered, text given inside
/// the line counted instead of kept, one line, and at most
/// [`MAX_COMMAND`] characters.
pub fn cover(command: &str) -> String {
    let command = command.trim();
    let (line, lines_inside) = match embedded(command) {
        Some(at) => (
            &command[..at],
            Some(command[at..].lines().count().saturating_sub(1)),
        ),
        None => (command, None),
    };
    let mut out = cover_words(line, false);
    if let Some(n) = lines_inside {
        out = format!("{} [+{n} lines of text]", cut(&out, MAX_COMMAND - 30));
    }
    cut(&out, MAX_COMMAND)
}

/// A text to read, such as a plan, whole: secrets of known shapes covered.
pub fn cover_prose(text: &str) -> String {
    let lines: Vec<String> = text.split('\n').map(cover_text).collect();
    lines.join("\n")
}

/// The whole command, as koined keeps what reaches the panel: its lines
/// and the text given inside it (`<<`) kept, secrets of known shapes
/// covered in both, at most `max` characters. Whether it had to be cut.
pub fn cover_whole(command: &str, max: usize) -> (String, bool) {
    let mut out = String::with_capacity(command.len());
    // The word that ends text given inside the command, while inside it.
    let mut until: Option<String> = None;
    for (i, line) in command.trim().split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if let Some(end) = &until {
            if line.trim() == end {
                out.push_str(line);
                until = None;
            } else {
                out.push_str(&cover_text(line));
            }
            continue;
        }
        let (words, inside) = match embedded(line) {
            Some(at) => (&line[..at], Some(&line[at..])),
            None => (line, None),
        };
        out.push_str(&cover_words(words, true));
        // What separated the words from `<<` stays.
        out.push_str(&words[words.trim_end().len()..]);
        if let Some(rest) = inside {
            // `<<'EOF'`, `<<-EOF`, `<< "EOF"`: the word after it ends it.
            let word: String = rest[2..]
                .trim_start_matches('-')
                .trim_start()
                .chars()
                .take_while(|c| !c.is_whitespace() && !";&|)".contains(*c))
                .filter(|c| *c != '\'' && *c != '"')
                .collect();
            let after = rest[2..].trim_start_matches('-').trim_start();
            let tail = &after[after
                .find(|c: char| c.is_whitespace() || ";&|)".contains(c))
                .unwrap_or(after.len())..];
            out.push_str(&rest[..rest.len() - after.len()]);
            out.push_str(&after[..after.len() - tail.len()]);
            out.push_str(&cover_words(tail, true));
            if !word.is_empty() {
                until = Some(word);
            }
        }
    }
    let out = out.trim_end().to_owned();
    if out.chars().count() > max {
        (cut(&out, max), true)
    } else {
        (out, false)
    }
}

/// A line of text given to a command: words that look like keys, values of
/// `name: value` or `name=value` whose name says a secret, and what follows
/// `Bearer` or `Basic`, covered.
fn cover_text(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut hide_next = false;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String, hide_next: &mut bool| {
        if word.is_empty() {
            return;
        }
        let bare = word.trim_matches(|c: char| "\"',;{}[]()".contains(c));
        let lower = bare.to_ascii_lowercase();
        // `Authorization: Bearer x`: the scheme stays, the value goes.
        if *hide_next && (lower == "bearer" || lower == "basic") {
            out.push_str(word);
            word.clear();
            return;
        }
        if std::mem::take(hide_next) && !bare.is_empty() {
            out.push_str(HIDDEN);
        } else if let Some(at) = bare.find([':', '='])
            && names_a_secret(bare[..at].trim_matches(['"', '\'']).trim_start_matches('-'))
        {
            let (name, value) = bare.split_at(at + 1);
            out.push_str(name);
            if value.trim_matches(['"', '\'']).is_empty() {
                *hide_next = true;
            } else {
                out.push_str(HIDDEN);
            }
        } else {
            out.push_str(&cover_word(word));
        }
        if lower == "bearer" || lower == "basic" {
            *hide_next = true;
        }
        word.clear();
    };
    for c in line.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out, &mut hide_next);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out, &mut hide_next);
    out
}

/// One line of a command with secrets of known shapes covered. With
/// `whole`, long quoted text is covered word by word instead of counted.
fn cover_words(line: &str, whole: bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut hide = Next::Shown;
    // The program of the command being read; empty until its name.
    let mut program = String::new();
    let mut named = false;
    for (piece, is_word) in written(line) {
        if !is_word {
            // A new command after `&&`, `|`, `;` or `(`.
            if piece.contains(['&', '|', ';', '(']) {
                program.clear();
                named = false;
            }
            // Its newlines too: the record is a line.
            let gap: String = piece
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            out.push_str(&gap);
            // `--token; ls`: the option had no value.
            if !gap.trim().is_empty() {
                hide = Next::Shown;
            }
            continue;
        }
        let private = match std::mem::replace(&mut hide, Next::Shown) {
            Next::Shown => false,
            Next::Any => true,
            Next::Holding(c) => piece.contains(c),
        };
        if private {
            out.push_str(HIDDEN);
            continue;
        }
        if !named {
            match program_of(piece, &program) {
                Some(p) if p.is_empty() => {}
                Some(p) => {
                    program = p;
                    named = true;
                }
                None => {}
            }
        }
        hide = hides_next(piece, &program);
        let bare = piece.trim_matches(['\'', '"']);
        if let Some((name, _)) = piece.split_once('=')
            && (is_name(name) || (name.starts_with('-') && names_a_secret(name)))
        {
            // Any variable set for the command, whatever its name.
            out.push_str(name);
            out.push('=');
            out.push_str(HIDDEN);
        } else if says_a_secret(bare) || bare.contains("-----BEGIN") {
            out.push_str(HIDDEN);
        } else if bare != piece && (bare.chars().count() > 80 || bare.contains('\n')) {
            if whole {
                out.push_str(&cover_text(piece));
            } else {
                // Long quoted text is often what goes in a file.
                out.push_str(&format!("\"[{} characters]\"", bare.chars().count()));
            }
        } else {
            let covered = cover_word(piece);
            out.extend(
                covered
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c }),
            );
        }
    }
    out.trim_end().to_owned()
}

/// `Authorization: Bearer x`, `password: x`, `{"token": "x"}` in a quoted
/// word.
fn says_a_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("bearer ") || lower.contains("basic ") {
        return true;
    }
    lower.match_indices([':', '=']).any(|(i, _)| {
        let name: String = lower[..i]
            .chars()
            .rev()
            .skip_while(|c| "\"' ".contains(*c))
            .take_while(|c| c.is_ascii_alphanumeric() || "_-".contains(*c))
            .collect();
        let name: String = name.chars().rev().collect();
        let has_value = lower[i + 1..].starts_with(|c: char| c != '/' && c != ':');
        has_value && !name.is_empty() && names_a_secret(&name)
    })
}

/// A directory without its owner.
pub fn cover_path(path: &str) -> String {
    cut(&cover_word(path), MAX_COMMAND)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(command: &str) -> Shape {
        shape("run_command", Some(command))
    }

    #[test]
    fn the_whole_command_keeps_its_lines_and_text_and_covers_secrets() {
        let heredoc = "cd /srv/app && cat > deploy.env <<'EOF'\nMODE=production\npassword: hunter2\nAPI_TOKEN=hunter2\nAuthorization: Bearer abc.def.ghi\nplain line\nEOF\nmake deploy";
        let (kept, cut) = cover_whole(heredoc, 4096);
        assert!(!cut);
        assert!(
            !kept.contains("hunter2") && !kept.contains("abc.def.ghi"),
            "{kept}"
        );
        assert_eq!(
            kept.lines().collect::<Vec<_>>(),
            [
                "cd /srv/app && cat > deploy.env <<'EOF'",
                "MODE=production",
                "password: [hidden]",
                "API_TOKEN=[hidden]",
                "Authorization: Bearer [hidden]",
                "plain line",
                "EOF",
                "make deploy",
            ]
        );
        let (line, _) = cover_whole(
            "TOKEN=hunter2 curl -H 'Authorization: Bearer x' --password hunter2 https://u:hunter2@example.com",
            4096,
        );
        assert!(!line.contains("hunter2"), "{line}");
        let long = "echo '".to_owned() + &"word ".repeat(40) + "'";
        assert!(
            cover_whole(&long, 4096).0.contains("word word"),
            "quoted text kept, not counted"
        );
        let (cut_off, was_cut) = cover_whole(&"ab ".repeat(2000), 4096);
        assert!(was_cut && cut_off.chars().count() == 4096);
        assert_eq!(
            cover("cat > a <<EOF\nx\ny\nEOF"),
            "cat > a [+3 lines of text]",
            "bridges keep their own form"
        );
    }

    #[test]
    fn similar_commands_share_a_group() {
        for (command, group) in [
            (
                "cargo test -p koined --locked",
                "cargo test -p <x> --locked",
            ),
            (
                "cargo test -p koine   --locked",
                "cargo test -p <x> --locked",
            ),
            ("git commit -m 'one two'", "git commit -m <x>"),
            ("git -C /srv/a status --short", "git -C <x> status --short"),
            ("git -C a fetch origin main", "git -C <x> fetch origin <x>"),
            ("/opt/tools/check.sh a/b", "check.sh <x>"),
            (
                "docker compose -f a.yml --env-file .env up -d",
                "docker compose -f <x> --env-file <x> up -d",
            ),
            ("git log 'a", "git log <x> (a quote is not closed)"),
            ("sed -n 10,20p src/a.rs", "sed -n <x>"),
            ("sed -n 1,2p b.rs c.rs", "sed -n <x>"),
            ("ls", "ls"),
            ("ls;", "ls"),
            ("cd /tmp/x && git status", "cd <x> ; git status"),
            ("make check && make check", "make check"),
            ("grep --include=*.rs foo", "grep --include=<x> <x>"),
            ("FOO=1 BAR=2 cargo build", "VAR=<x> cargo build"),
            ("cargo build 2>&1 | tail -5", "cargo build ; tail <x>"),
        ] {
            assert_eq!(of(command).group, group, "{command}");
        }
    }

    #[test]
    fn the_forms_that_break_a_rule_are_named() {
        use Form::*;
        for (command, forms) in [
            ("ls -la", vec![]),
            ("ls;", vec![]),
            ("a && b", vec![Chained]),
            ("a | b", vec![Piped]),
            ("a > b", vec![Redirected]),
            ("a 2>&1", vec![Redirected]),
            ("echo $(ls)", vec![Substitution]),
            ("echo `ls`", vec![Substitution]),
            ("(echo $(ls))", vec![Substitution, Braces]),
            ("echo $HOME", vec![Variable]),
            ("cp a.{b,c}", vec![Braces]),
            ("(ls)", vec![Braces]),
            ("A=1 ls", vec![EnvPrefix]),
            ("env A=1 ls", vec![EnvPrefix]),
            ("/usr/bin/ls", vec![ProgramPath]),
            ("a\nb", vec![Chained, SeveralLines]),
            ("ls 'a", vec![OpenQuote]),
            ("cat <<EOF\nrm -rf /\nEOF", vec![EmbeddedText]),
            ("echo 'a && b > c'", vec![]),
        ] {
            assert_eq!(of(command).forms, forms, "{command}");
        }
    }

    #[test]
    fn what_cannot_be_undone_or_runs_anything_is_risky() {
        for command in [
            "rm x",
            "sudo ls",
            "git push",
            "git push origin main",
            "git -C /srv/a push",
            "git --git-dir=a/.git push",
            "docker compose -f a.yml down",
            "ls 'a",
            "bash -c ls",
            "python3 a.py",
            "env ls",
            "docker compose up -d",
            "ls && rm x",
            "cat a | sh",
            "echo a > b",
            "echo $(ls)",
            "/bin/rm x",
            "find . -delete",
            "git reset --hard",
            "X=1 kubectl get pods",
            "npm publish",
            "python3.12 a.py",
            "node a.js",
            "xargs ls",
            "/usr/bin/env ls",
            "timeout 5 ls",
            "npm run build",
            "uv run x",
            "git -c core.pager=x log",
            "sed -i s/a/b/ x",
        ] {
            assert!(of(command).risky, "{command}");
        }
        for command in [
            "ls -la",
            "cargo test",
            "git status",
            "git diff | head -5",
            "cargo build 2>&1",
            "echo 'rm x'",
            "sed -n 1p x",
        ] {
            assert!(!of(command).risky, "{command}");
        }
    }

    #[test]
    fn a_line_comes_apart_as_a_rule_would_read_it() {
        let of = |c: &str| -> Vec<String> { parts(c).iter().map(|p| p.join(" ")).collect() };
        assert_eq!(
            of("cd a && /bin/ls -l 2>&1 | head"),
            ["cd a", "ls -l", "head"]
        );
        assert_eq!(of("A=1 B=2 make check > x.log"), ["make check"]);
        assert_eq!(of("cat <<E\nrm x\nE"), ["cat"]);
        assert!(of(" ; ").is_empty());
    }

    #[test]
    fn other_tools_are_their_own_group() {
        assert_eq!(shape("write_file", None).group, "write_file");
        assert_eq!(shape("shell", Some("  ")).group, "shell");
        assert!(of(&"x ".repeat(500)).group.chars().count() <= MAX_GROUP);
    }

    /// Short options that are secrets for curl are plain for other tools.
    #[test]
    fn curl_options_are_covered_by_their_value_for_any_program() {
        for (command, kept) in [
            (
                "git worktree add -b feat/android-agent-detail ../w main",
                "git worktree add -b feat/android-agent-detail ../w main",
            ),
            ("grep -H -n foo src/a.rs", "grep -H -n foo src/a.rs"),
            ("sort -u names.txt", "sort -u names.txt"),
            (
                "sudo -u postgres psql -c 'select 1'",
                "sudo -u postgres psql -c 'select 1'",
            ),
            ("docker run --user 1000 img", "docker run --user 1000 img"),
            // Run by something else, or another client: by the value.
            (
                "docker exec api curl -H 'X-Api-Key: abc' http://x",
                "docker exec api curl -H [hidden] http://x",
            ),
            (
                "ssh host curl -u a:pw https://x.example",
                "ssh host curl -u [hidden] https://x.example",
            ),
            ("ls | xargs curl -b sid=abc", "ls | xargs curl -b [hidden]"),
            (
                "grpcurl -H 'authorization: Bearer t' api:443 x.Y/Z",
                "grpcurl -H [hidden] api:443 x.Y/Z",
            ),
            (
                "hey -H 'Cookie: s=1' https://x.example",
                "hey -H [hidden] https://x.example",
            ),
            ("docker run -u 1000:1000 img", "docker run -u [hidden] img"),
            (
                "curl -b session=abc https://example.com",
                "curl -b [hidden] https://example.com",
            ),
            (
                "ls && curl -u admin:pw https://example.com",
                "ls && curl -u [hidden] https://example.com",
            ),
            (
                "sudo curl -H 'X-A: b' https://example.com",
                "sudo curl -H [hidden] https://example.com",
            ),
            (
                "git log | curl -u a:b https://x.example",
                "git log | curl -u [hidden] https://x.example",
            ),
        ] {
            assert_eq!(cover(command), kept, "{command}");
        }
    }

    /// Every one of these must go, wherever it is.
    #[test]
    fn known_shapes_of_secrets_are_covered() {
        const S: &str = "hunter2x";
        for command in [
            "TOKEN=hunter2x deploy",
            "A=hunter2x B='hunter2x y' run",
            "mysql --password=hunter2x -e x",
            "mysql --password hunter2x -e x",
            "tool --api-key \"hunter2x z\" go",
            "curl -H 'Authorization: Bearer hunter2x' https://example.com",
            "curl -H \"X-Api-Key: hunter2x\" https://example.com",
            "curl -u admin:hunter2x https://example.com",
            "git clone https://user:hunter2x@example.com/a.git",
            "psql postgres://u:hunter2x@db.example.com/x",
            "echo 'password: hunter2x'",
            "echo '{\"token\": \"hunter2x\"}' ",
            "echo token=hunter2x",
            "cat <<EOF\nhunter2x\nEOF",
            "x --client-secret hunter2x\ny",
            "echo '-----BEGIN PRIVATE KEY-----\nhunter2x'",
        ] {
            let kept = cover(command);
            assert!(!kept.contains(S), "{command} -> {kept}");
            assert!(!kept.contains('\n'), "{kept}");
            assert_eq!(cover(&kept), kept, "covered again");
        }
        for key in [
            "ghp_abcdefgh1234",
            "sk-ant-abc12345",
            "AKIAABCDEFGH1234",
            "koi_abcdef12",
            "0123456789abcdef0123456789abcdef01234567",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIx.abc",
        ] {
            for command in [
                format!("use {key}"),
                format!("use '{key}' b"),
                format!("u x/{key}"),
            ] {
                let kept = cover(&command);
                assert!(!kept.contains(key), "{command} -> {kept}");
            }
        }
    }

    #[test]
    fn what_is_not_secret_stays_readable() {
        for command in [
            "cargo test -p koined --locked",
            "git commit -m 'fix the build'",
            "cd crates && ls -la | head -5",
            "sed -n 10,20p crates/koined/src/app.rs",
            "tar xf koine-confirmations-sample.tar.gz",
            "cargo build 2>&1",
            "curl https://example.com/a?b=c",
        ] {
            assert_eq!(cover(command), command);
        }
        assert_eq!(
            cover(concat!("ls /home", "/ana/a /Users", "/ana.b/c")),
            "ls ~/a ~/c"
        );
        assert_eq!(
            cover("cat > a <<EOF\nx\ny\nEOF"),
            "cat > a [+3 lines of text]"
        );
        let long = format!("git commit -m '{}'", "a b ".repeat(40));
        assert_eq!(cover(&long), "git commit -m \"[160 characters]\"");
        assert_eq!(cover(&"ab ".repeat(400)).chars().count(), MAX_COMMAND);
    }

    #[test]
    fn nothing_breaks_on_strange_lines() {
        for command in [
            "'",
            "\"a",
            "\\",
            "a \\",
            "&&",
            "<<",
            "ñ=ñ 'ñ",
            "$",
            "a=",
            "=",
            "--",
            "{",
        ] {
            let _ = (of(command), cover(command));
        }
    }

    #[test]
    fn a_report_reads_with_only_what_it_needs() {
        let report: ConfirmationReport = serde_json::from_str(
            r#"{"at":"2026-12-30T10:00:00Z","tool":"Bash","client":"codex","cwd":"/w","why":"from_the_future"}"#,
        )
        .unwrap();
        assert_eq!(report.why, Why::Unknown);
        assert_eq!((report.request, report.left), (None, None));
    }
}
