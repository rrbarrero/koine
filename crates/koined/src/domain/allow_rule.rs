//! Commands of an agent that the operator approves beforehand. Of a few
//! programs koine knows, all that start some way; of any other, only the
//! same line again in the same folder, which is what pressing Approve once
//! more would do. A list
//! of what is dangerous would never be whole: `git status` runs what the
//! repository's settings say, and `tar` what a file's name says.
//!
//! When in doubt a rule does not cover a command, and the operator is asked
//! as always: it reads a line strictly, not as a shell would.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use koine_protocol::approval::ApprovalRequest;
use koine_protocol::confirmation::{HIDDEN, cover_whole, runs_anything};
use serde::Serialize;

/// Most rules an agent has.
pub const MAX_RULES: usize = 50;
/// Longest start, in bytes.
pub const MAX_PREFIX: usize = 200;
/// Longest whole command.
const MAX_LINE: usize = 1000;

/// A rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AllowRule {
    /// Its number.
    pub id: i64,
    /// Whose commands.
    pub agent: AgentIdentity,
    /// The first words of the commands it covers, or the whole command.
    pub prefix: String,
    /// It covers only that same command, in `cwd`.
    pub exact: bool,
    /// The folder of an exact one; empty for the others.
    pub cwd: String,
    /// Administrator who made it.
    pub by: String,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Commands it approved.
    pub used: u64,
    /// The last time.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Why a command cannot be approved beforehand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum NotCovered {
    /// Not a command line, or one with something to read or answer.
    #[error("only commands can be approved beforehand")]
    NotACommand,
    /// The client does not say the whole line, nor where it runs.
    #[error("OpenCode shows koine only part of what it will run")]
    PartOnly,
    /// It asks for the network, whatever the command.
    #[error("it asks for access to the network, which no rule covers")]
    Network,
    /// Its start is not that.
    #[error("this command does not start like that")]
    OtherStart,
    /// More than one command, or one inside another.
    #[error("it runs more than one command")]
    Several,
    /// Variables, or anything that is not read as it is written.
    #[error("it has parts only the shell can tell, such as variables")]
    Unclear,
    /// It reads or writes a file through the shell.
    #[error("it reads a file through the shell, or writes one where it may not")]
    Files,
    /// Part of it was covered as a secret.
    #[error("part of it is hidden, as it looks like a secret")]
    Hidden,
    /// A program that runs whatever it is given, or destroys.
    #[error("that program can do anything: approving it always would approve everything")]
    Anything,
    /// Not one of the programs whose start is enough.
    #[error("koine does not know that program well enough: leave the whole command, as it is")]
    NotKnown,
    /// Not the start of a command.
    #[error("write the first words of the command as they are, without symbols or quotes")]
    BadStart,
}

/// Programs never approved beforehand, not even the same command, besides
/// those that run others: what destroys, what runs its arguments, and the
/// shell's own words. It is a help, not a wall: the operator has read an
/// exact command whole.
const NEVER: &[&str] = &[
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
    "pkexec",
    "crontab",
    "at",
    "batch",
    "chmod",
    "chown",
    "setsid",
    "stdbuf",
    "ionice",
    "flock",
    "strace",
    "ltrace",
    "systemd-run",
    "chroot",
    "unshare",
    "nsenter",
    "taskset",
    "builtin",
    "coproc",
    "noglob",
    "nocorrect",
    "trap",
    "alias",
    "repeat",
    "if",
    "then",
    "elif",
    "else",
    "fi",
    "for",
    "foreach",
    "while",
    "until",
    "do",
    "done",
    "case",
    "esac",
    "select",
    "function",
    "always",
    "-",
];

/// Among those that run others, the ones whose whole command says what.
const TELLING: &[&str] = &["docker", "podman", "kubectl"];

/// Programs approved by how the command starts: whatever comes after runs
/// nothing else on this machine, writes nothing and shows no file's contents.
/// But for `adb`: it runs on the phone, and `adb pull` writes wherever it is
/// told.
const KNOWN: &[&str] = &[
    "adb", "df", "free", "ls", "lsusb", "stat", "uname", "uptime",
];

/// Those of [`KNOWN`] that write files anyway: the shell may write in `/tmp`
/// for them. For the others that would be new, as a name there may be a link
/// to any other file, and koined cannot see it.
const WRITES: &[&str] = &["adb"];

/// Options before the action that change only where it acts, and whether
/// they take a value: `adb -s <device> shell`.
const PLACES: &[(&str, &str, bool)] = &[
    ("adb", "-s", true),
    ("adb", "-t", true),
    ("adb", "-d", false),
    ("adb", "-e", false),
];

/// `words` without the options that only say where it acts.
fn without_places(words: &[String]) -> Vec<&str> {
    let program = words[0].as_str();
    let mut rest = &words[1..];
    while let Some((_, _, value)) = rest
        .first()
        .and_then(|w| PLACES.iter().find(|(p, o, _)| *p == program && o == w))
    {
        rest = rest.get(1 + usize::from(*value)..).unwrap_or_default();
    }
    std::iter::once(program)
        .chain(rest.iter().map(String::as_str))
        .collect()
}

/// A start the operator wrote, as words, if a rule may have it.
pub fn parse_prefix(text: &str) -> Result<Vec<String>, NotCovered> {
    let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let plain = |w: &String| {
        w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-:/=@,%".contains(c))
    };
    if words.is_empty() || text.len() > MAX_PREFIX || !words.iter().all(plain) {
        return Err(NotCovered::BadStart);
    }
    let program = words[0].as_str();
    // `./x`, `/opt/x`, `VAR=x`: not the name of a program.
    if program.contains(['/', '=']) || program.starts_with('-') {
        return Err(NotCovered::BadStart);
    }
    if never(program) {
        return Err(NotCovered::Anything);
    }
    if !KNOWN.contains(&program) {
        return Err(NotCovered::NotKnown);
    }
    Ok(words)
}

/// Whether `program` is not approved beforehand in any way.
fn never(program: &str) -> bool {
    NEVER.contains(&program)
        || program.starts_with("mkfs.")
        || (runs_anything(program) && !TELLING.contains(&program))
}

/// Whether `words`, a whole command, starts like `prefix`.
fn starts(prefix: &[String], words: &[String]) -> bool {
    let plain: Vec<&str> = prefix.iter().map(String::as_str).collect();
    let exact: Vec<&str> = words.iter().map(String::as_str).collect();
    exact.starts_with(&plain) || without_places(words).starts_with(&plain)
}

/// Whether the shell may write the file `name` for `program`, approved by its
/// start.
fn harmless_file(name: &str, program: &str) -> bool {
    if name == "/dev/null" {
        return true;
    }
    WRITES.contains(&program)
        && name.strip_prefix("/tmp/").is_some_and(|rest| {
            !rest.is_empty()
                && !rest.split('/').any(|part| part == "..")
                && rest
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        })
}

/// The words of `line`, if it is one plain command.
fn words(line: &str) -> Result<Vec<String>, NotCovered> {
    Ok(commands(line, false)?.remove(0))
}

/// The words of each plain command of `line`: only one, unless it is the
/// `whole` line that is approved, which may join several and write any file
/// it names.
fn commands(line: &str, whole: bool) -> Result<Vec<Vec<String>>, NotCovered> {
    if line.contains(HIDDEN) {
        return Err(NotCovered::Hidden);
    }
    let mut before: Vec<Vec<String>> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    // Part of the word was in quotes.
    let mut quoted = false;
    // The next word is the file a `>` writes.
    let mut file = false;
    let mut chars = line.trim_matches([' ', '\t']).chars().peekable();
    let end = |word: &mut Option<String>, out: &mut Vec<String>, file: &mut bool| {
        match word.take() {
            Some(name) if std::mem::take(file) => {
                // A `>` before the program: not known for whom.
                let program = out.first().map_or("", String::as_str);
                if !whole && !harmless_file(&name, program) {
                    return Err(NotCovered::Files);
                }
            }
            Some(w) => out.push(w),
            None => {}
        }
        Ok(())
    };
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                end(&mut word, &mut out, &mut file)?;
                quoted = false;
            }
            // The next one, joined with `|`, `||`, `&&` or `;`.
            '|' | '&' | ';' if whole => {
                let twice = chars.next_if_eq(&c).is_some();
                if (c == '&') != twice && c != '|' || chars.peek() == Some(&'&') {
                    return Err(NotCovered::Unclear);
                }
                end(&mut word, &mut out, &mut file)?;
                if file || out.is_empty() {
                    return Err(NotCovered::Unclear);
                }
                quoted = false;
                before.push(std::mem::take(&mut out));
            }
            '\n' | '\r' | ';' | '|' | '&' | '(' | ')' | '`' => return Err(NotCovered::Several),
            '$' if chars.peek() == Some(&'(') => return Err(NotCovered::Several),
            c if c.is_control() || c.is_whitespace() => return Err(NotCovered::Unclear),
            // A file's name may look like an option.
            '*' | '?' | '[' | ']' => return Err(NotCovered::Unclear),
            '$' | '\\' | '!' | '{' | '}' | '~' | '^' => return Err(NotCovered::Unclear),
            '#' | '=' if word.is_none() => return Err(NotCovered::Unclear),
            '<' => return Err(NotCovered::Files),
            '>' => {
                if file {
                    return Err(NotCovered::Unclear);
                }
                // `2>`: the number is not a word of the command.
                if !quoted && matches!(word.as_deref(), Some("1" | "2")) {
                    word = None;
                }
                end(&mut word, &mut out, &mut file)?;
                quoted = false;
                let append = chars.next_if_eq(&'>').is_some();
                if !append && chars.next_if_eq(&'&').is_some() {
                    // `2>&1`, and nothing else.
                    if !matches!(chars.next(), Some('1' | '2'))
                        || chars.peek().is_some_and(|c| !matches!(c, ' ' | '\t'))
                    {
                        return Err(NotCovered::Unclear);
                    }
                } else {
                    if chars.peek().is_some_and(|c| matches!(c, '&' | '|')) {
                        return Err(NotCovered::Unclear);
                    }
                    file = true;
                }
            }
            '\'' | '"' => {
                quoted = true;
                let text = word.get_or_insert_with(String::new);
                loop {
                    match chars.next() {
                        None => return Err(NotCovered::Unclear),
                        Some(q) if q == c => break,
                        Some('$' | '`') if c == '"' => return Err(NotCovered::Unclear),
                        Some('\\' | '!') if c == '"' => return Err(NotCovered::Unclear),
                        Some(q) if q.is_control() => return Err(NotCovered::Unclear),
                        Some(q) => text.push(q),
                    }
                }
            }
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    end(&mut word, &mut out, &mut file)?;
    if file || out.is_empty() {
        return Err(NotCovered::Unclear);
    }
    before.push(out);
    Ok(before)
}

/// The command line of `request`, if a rule could cover it.
fn command(request: &ApprovalRequest) -> Result<&str, NotCovered> {
    // OpenCode's: the commands its parser finds in the line, without `cd`,
    // `export` or the folder it runs in.
    if matches!(request.tool.as_str(), "bash" | "shell") {
        return Err(NotCovered::PartOnly);
    }
    if !matches!(request.tool.as_str(), "run_command" | "Bash")
        || request.truncated
        || request.detail.is_some()
        || !request.questions.is_empty()
    {
        return Err(NotCovered::NotACommand);
    }
    let summary = request.summary.as_str();
    if summary.starts_with("[network access to ") {
        return Err(NotCovered::Network);
    }
    // Codex's reason goes after the command, on its own line. An agent could
    // write such a line as part of the command: it is let be only when, run
    // by a shell, it could do nothing.
    match summary.split_once('\n') {
        None => Ok(summary),
        Some((line, reason)) => {
            let reason = reason
                .strip_prefix("[outside the sandbox: ")
                .and_then(|r| r.strip_suffix(']'))
                .ok_or(NotCovered::Several)?;
            if reason.contains(|c: char| c.is_control() || "$`;&|<>(){}\\!".contains(c)) {
                return Err(NotCovered::Several);
            }
            Ok(line)
        }
    }
}

/// `line`, if the same line again may be approved beforehand.
fn same_again(line: &str) -> Result<&str, NotCovered> {
    let line = line.trim_matches([' ', '\t']);
    if line.contains(HIDDEN) {
        return Err(NotCovered::Hidden);
    }
    if line.is_empty() || line.len() > MAX_LINE || line.chars().any(char::is_control) {
        return Err(NotCovered::Unclear);
    }
    for command in commands(line, true)? {
        let program = command[0].rsplit('/').next().unwrap_or_default();
        // `X=1 program`: what it changes cannot be told.
        if program.contains('=') {
            return Err(NotCovered::Unclear);
        }
        if never(program) {
            return Err(NotCovered::Anything);
        }
    }
    // It is kept, and shown in the list: no secret goes there.
    if cover_whole(line, MAX_LINE) != (line.to_owned(), false) {
        return Err(NotCovered::Hidden);
    }
    Ok(line)
}

/// Whether the commands that start with `prefix` may be approved, and
/// `request` is one.
fn covers_start(prefix: &str, request: &ApprovalRequest) -> Result<(), NotCovered> {
    let prefix = parse_prefix(prefix)?;
    if starts(&prefix, &words(command(request)?)?) {
        Ok(())
    } else {
        Err(NotCovered::OtherStart)
    }
}

/// What a new rule covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cover {
    /// The first words, or the whole command.
    pub prefix: String,
    /// Only that same command, in `cwd`.
    pub exact: bool,
    /// The folder of an exact one; empty for the others.
    pub cwd: String,
}

impl AllowRule {
    /// What it covers.
    pub fn cover(&self) -> Cover {
        Cover {
            prefix: self.prefix.clone(),
            exact: self.exact,
            cwd: self.cwd.clone(),
        }
    }
}

/// Whether a rule covers `request`.
pub fn covers(rule: &Cover, request: &ApprovalRequest) -> bool {
    if rule.exact {
        rule.cwd == request.cwd && command(request).and_then(same_again) == Ok(&rule.prefix)
    } else {
        covers_start(&rule.prefix, request).is_ok()
    }
}

/// The rule that `text`, as the operator left it, makes for `request`.
pub fn make(text: &str, request: &ApprovalRequest) -> Result<Cover, NotCovered> {
    let whole = command(request).and_then(same_again);
    let prefix = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match covers_start(&prefix, request) {
        Ok(()) => Ok(Cover {
            prefix,
            exact: false,
            cwd: String::new(),
        }),
        Err(why) => match whole {
            Ok(line) if line == text.trim_matches([' ', '\t']) => Ok(Cover {
                prefix: line.to_owned(),
                exact: true,
                cwd: request.cwd.clone(),
            }),
            // Of the whole command nothing can be said but why not it.
            Err(e) if why == NotCovered::NotKnown => Err(e),
            _ => Err(why),
        },
    }
}

/// The rule to offer for `request`.
pub fn suggest(request: &ApprovalRequest) -> Result<Cover, NotCovered> {
    let line = command(request)?;
    let program = words(line).map(|w| w[0].clone());
    match program.and_then(|p| make(&p, request)) {
        Ok(cover) => Ok(cover),
        Err(_) => make(same_again(line)?, request),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(summary: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: koine_protocol::MessageId::parse("r").unwrap(),
            agent: AgentIdentity::parse("n:a").unwrap(),
            conversation: "c".into(),
            tool: "Bash".into(),
            summary: summary.into(),
            truncated: false,
            cwd: "/w".into(),
            expires_at: DateTime::UNIX_EPOCH,
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        }
    }

    fn start(prefix: &str, summary: &str) -> Result<(), NotCovered> {
        covers_start(prefix, &request(summary))
    }

    fn offered(summary: &str) -> Result<(String, bool), NotCovered> {
        suggest(&request(summary)).map(|c| (c.prefix, c.exact))
    }

    fn again(line: &str) -> Cover {
        Cover {
            prefix: line.into(),
            exact: true,
            cwd: "/w".into(),
        }
    }

    const SHOT: &str = "adb -s 192.0.2.7:37567 exec-out screencap -p > /tmp/ble-watch-far.png\n\
                        [outside the sandbox: ¿Permites guardar la medición con la pulsera alejada?]";

    #[test]
    fn a_known_program_is_covered_by_its_start() {
        for (prefix, summary) in [
            ("adb", SHOT),
            ("adb exec-out", SHOT),
            ("adb -s 192.0.2.7:37567", SHOT),
            ("adb", "adb devices"),
            ("adb shell", "adb -s x shell 'pm list *; echo $HOME'"),
            ("adb", "adb logcat -d 2>&1"),
            ("ls", "ls -la /srv 2>/dev/null"),
            ("adb", "adb logcat -d >> /tmp/log"),
        ] {
            assert_eq!(start(prefix, summary), Ok(()), "{summary}");
        }
        assert_eq!(offered(SHOT), Ok(("adb".into(), false)));
    }

    #[test]
    fn anything_more_than_that_command_is_asked() {
        use NotCovered::*;
        for (summary, why) in [
            ("adbx devices", OtherStart),
            ("echo adb", OtherStart),
            ("/opt/adb devices", OtherStart),
            ("X=1 adb devices", OtherStart),
            ("adb devices; rm -rf /srv", Several),
            ("adb devices && rm x", Several),
            ("adb devices & rm x", Several),
            ("adb devices | sh", Several),
            ("adb devices\nrm x", Several),
            ("adb shell $(rm x)", Several),
            ("adb shell `rm x`", Several),
            ("adb shell \"$(rm x)\"", Unclear),
            ("adb shell \"`rm x`\"", Unclear),
            ("adb shell $'a'", Unclear),
            ("adb push $HOME/.ssh/id x", Unclear),
            ("adb shell \\\nrm", Several),
            ("adb shell 'open", Unclear),
            ("adb push *", Unclear),
            ("adb push ?x", Unclear),
            ("adb push [a]x", Unclear),
            ("\u{a0}adb devices", Unclear),
            ("adb\u{2003}devices", Unclear),
            ("adb devices > /srv/.profile", Files),
            ("adb devices > /tmp/../srv/x", Files),
            ("adb devices > ~/.profile", Unclear),
            ("adb devices >& /srv/x", Unclear),
            ("adb devices >>&1", Unclear),
            ("adb devices >| /tmp/x", Unclear),
            ("adb devices &> /srv/x", Several),
            ("adb devices > /tmp/a > /srv/x", Files),
            ("adb devices > '/srv/x'", Files),
            ("> /tmp/x adb devices", Files),
            ("adb shell < /etc/passwd", Files),
            ("adb devices >", Unclear),
            ("adb devices <(rm x)", Files),
            ("adb shell [hidden]", Hidden),
            ("[network access to example.com]\nadb devices", Network),
            // A second line made to look like Codex's reason.
            ("adb devices\n[outside the sandbox: $(rm x)]", Several),
            ("adb devices\n[outside the sandbox: ]; rm x ]", Several),
            ("adb devices\n[outside the sandbox: a]\nrm x]", Several),
            ("adb devices\nrm x\n[outside the sandbox: a]", Several),
        ] {
            assert_eq!(start("adb", summary), Err(why), "{summary}");
        }
        // A name in /tmp may be a link: only for what writes files anyway.
        assert_eq!(start("ls", "ls > /tmp/x"), Err(Files));
        // `'2'>` is a word and a file, not the errors.
        assert_eq!(words("adb x '2'>/tmp/x").unwrap(), ["adb", "x", "2"]);
        for change in [
            |r: &mut ApprovalRequest| r.tool = "write_file".into(),
            |r: &mut ApprovalRequest| r.truncated = true,
            |r: &mut ApprovalRequest| r.detail = Some("adb devices; rm x".into()),
        ] {
            let mut r = request("adb devices");
            change(&mut r);
            let start = Cover {
                prefix: "adb".into(),
                exact: false,
                cwd: String::new(),
            };
            assert!(!covers(&start, &r) && !covers(&again("adb devices"), &r));
        }
    }

    #[test]
    fn of_any_other_program_only_the_same_command_again() {
        use NotCovered::*;
        // They run or write something else by an option, a file's name or the
        // folder's own settings.
        for line in [
            "git status --short",
            "git -C /tmp/x status",
            "cargo test -p koine 2>&1 | tail -5",
            "make",
            "./run.sh",
            "docker ps && git log; git diff || date",
            "git log > /srv/log 2>&1",
        ] {
            assert_eq!(offered(line), Ok((line.into(), true)), "{line}");
            assert!(covers(&again(line), &request(line)));
            // Another folder is another Makefile.
            let mut elsewhere = request(line);
            elsewhere.cwd = "/tmp/x".into();
            assert!(!covers(&again(line), &elsewhere));
            assert!(!covers(&again(line), &request(&format!("{line} x"))));
        }
        for start in ["git", "git status"] {
            assert_eq!(make(start, &request("git status -s")), Err(NotKnown));
        }
        // OpenCode's `export PATH=/tmp/x; ls` arrives as `ls`.
        for tool in ["bash", "shell"] {
            let mut part = request("ls");
            part.tool = tool.into();
            assert_eq!(suggest(&part), Err(PartOnly));
            assert!(!covers(&again("ls"), &part));
        }
        // With or without Codex's reason, it is the same command.
        let why = request("git status\n[outside the sandbox: to see]");
        assert!(covers(&again("git status"), &why));
        // A known program in a line that is more than it.
        let piped = "adb devices | wc -l";
        assert_eq!(offered(piped), Ok((piped.into(), true)));
        for (line, why) in [
            ("rm -rf build", Anything),
            ("cd /srv && rm -rf build", Anything),
            ("sudo adb devices", Anything),
            ("bash x.sh", Anything),
            ("X=1 python3.12 x.py", Unclear),
            ("/usr/bin/env adb", Anything),
            ("adb devices | sh", Anything),
            ("X=1 git status", Unclear),
            ("echo $(rm x)", Several),
            ("git commit -F- <<E", Files),
            ("git status & rm x", Unclear),
            ("git status |& rm x", Unclear),
            ("git status ;; rm x", Unclear),
            ("git status |", Unclear),
            ("{ rm x; }", Unclear),
            ("! rm x", Unclear),
            ("if true; then rm x; fi", Anything),
            ("for i in a; do rm x; done", Anything),
            ("date; then rm x", Anything),
            ("wc <(rm x)", Files),
            ("git status >(rm x)", Several),
            ("coproc rm x", Anything),
            ("builtin eval 'rm x'", Anything),
            ("setsid rm x", Anything),
            ("trap 'rm x' EXIT", Anything),
            ("$'rm' x", Unclear),
            ("r${X}m x", Unclear),
            ("$SHELL x", Unclear),
            ("{rm,x}", Unclear),
            ("r? x", Unclear),
            ("=rm x", Unclear),
            ("'rm' x", Anything),
            ("r\\m x", Unclear),
            ("/bin/rm x", Anything),
            ("tar cf /dev/null *", Unclear),
            ("find . -delete", Anything),
            ("- rm x", Anything),
            ("git status\nrm x", Several),
            ("curl -H [hidden] x", Hidden),
            ("curl --token abcdef1234567890 x", Hidden),
            ("[network access to example.com]\ngit fetch", Network),
        ] {
            assert_eq!(offered(line), Err(why), "{line}");
        }
    }

    #[test]
    fn a_start_is_plain_words_of_a_known_program() {
        use NotCovered::*;
        for (prefix, why) in [
            ("", BadStart),
            ("  ", BadStart),
            ("*", BadStart),
            ("adb;", BadStart),
            ("./run", BadStart),
            ("X=1 adb", BadStart),
            ("-x", BadStart),
            ("rm", Anything),
            ("sudo adb", Anything),
            ("bash -c", Anything),
            ("env adb", Anything),
            ("git status", NotKnown),
            ("cargo", NotKnown),
            ("tee", NotKnown),
            ("cat", NotKnown),
            ("ping", NotKnown),
        ] {
            assert_eq!(parse_prefix(prefix), Err(why), "{prefix:?}");
        }
    }
}
