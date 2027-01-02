//! Commands of an agent that the operator approves beforehand, by how they
//! start. When in doubt a rule does not cover a command, and the operator is
//! asked as always: it reads a line strictly, not as a shell would.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use koine_protocol::approval::ApprovalRequest;
use koine_protocol::confirmation::{HIDDEN, has_actions, runs_anything};
use serde::Serialize;

/// Most rules an agent has.
pub const MAX_RULES: usize = 50;
/// Longest start, in bytes.
pub const MAX_PREFIX: usize = 200;

/// A rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AllowRule {
    /// Its number.
    pub id: i64,
    /// Whose commands.
    pub agent: AgentIdentity,
    /// The first words of the commands it covers.
    pub prefix: String,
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
    /// It writes or reads a file through the shell, out of `/tmp`.
    #[error("it reads a file, or writes one that is not in /tmp")]
    Files,
    /// Part of it was covered as a secret.
    #[error("part of it is hidden, as it looks like a secret")]
    Hidden,
    /// A program that runs whatever it is given, or destroys.
    #[error("that program can do anything: approving it always would approve everything")]
    Anything,
    /// A program that does different things by its next word.
    #[error("say also what it does, as in `git status`")]
    NeedsAction,
    /// Not the start of a command.
    #[error("write the first words of the command as they are, without symbols or quotes")]
    BadStart,
}

/// Programs never approved beforehand, besides those that run others.
const NEVER: &[&str] = &[
    "rm", "rmdir", "unlink", "shred", "dd", "mkfs", "truncate", "sudo", "su", "doas", "crontab",
    "at", "batch", "chmod", "chown", "sed", "vi", "vim", "ed", "gdb", "make", "just",
];

/// Options before the action that change only where it acts, and whether
/// they take a value: `adb -s <device> shell`, `git -C <dir> status`.
const PLACES: &[(&str, &str, bool)] = &[
    ("adb", "-s", true),
    ("adb", "-t", true),
    ("adb", "-H", true),
    ("adb", "-P", true),
    ("adb", "-d", false),
    ("adb", "-e", false),
    ("git", "-C", true),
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
    if runs_anything(program) || NEVER.contains(&program) || program.starts_with("mkfs.") {
        return Err(NotCovered::Anything);
    }
    if has_actions(program)
        && without_places(&words)
            .get(1)
            .is_none_or(|w| w.starts_with('-'))
    {
        return Err(NotCovered::NeedsAction);
    }
    Ok(words)
}

/// Whether `words`, a whole command, starts like `prefix`.
fn starts(prefix: &[String], words: &[String]) -> bool {
    let plain: Vec<&str> = prefix.iter().map(String::as_str).collect();
    let exact: Vec<&str> = words.iter().map(String::as_str).collect();
    exact.starts_with(&plain) || without_places(words).starts_with(&plain)
}

/// The start suggested for `words`.
fn suggestion(words: &[String]) -> String {
    let named = without_places(words);
    let take = if has_actions(&words[0]) { 2 } else { 1 };
    named[..take.min(named.len())].join(" ")
}

/// What a file the shell writes may be called.
fn harmless_file(name: &str) -> bool {
    name == "/dev/null"
        || name.strip_prefix("/tmp/").is_some_and(|rest| {
            !rest.is_empty()
                && !rest.split('/').any(|part| part == "..")
                && rest
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        })
}

/// The words of `line`, if it is one plain command.
fn words(line: &str) -> Result<Vec<String>, NotCovered> {
    if line.contains(HIDDEN) {
        return Err(NotCovered::Hidden);
    }
    let mut out: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    // The next word is the file a `>` writes.
    let mut file = false;
    let mut chars = line.trim().chars().peekable();
    let end = |word: &mut Option<String>, out: &mut Vec<String>, file: &mut bool| {
        match word.take() {
            Some(name) if std::mem::take(file) => {
                if !harmless_file(&name) {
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
            ' ' | '\t' => end(&mut word, &mut out, &mut file)?,
            '\n' | '\r' | ';' | '|' | '&' | '(' | ')' | '`' => return Err(NotCovered::Several),
            '$' if chars.peek() == Some(&'(') => return Err(NotCovered::Several),
            c if c.is_control() => return Err(NotCovered::Unclear),
            '$' | '\\' | '!' | '{' | '}' | '~' | '^' => return Err(NotCovered::Unclear),
            '#' | '=' if word.is_none() => return Err(NotCovered::Unclear),
            '<' => return Err(NotCovered::Files),
            '>' => {
                if file {
                    return Err(NotCovered::Unclear);
                }
                // `2>`: the number is not a word of the command.
                if matches!(word.as_deref(), Some("1" | "2")) {
                    word = None;
                }
                end(&mut word, &mut out, &mut file)?;
                chars.next_if_eq(&'>');
                if chars.next_if_eq(&'&').is_some() {
                    // `2>&1`, and nothing else.
                    if !matches!(chars.next(), Some('1' | '2'))
                        || chars.peek().is_some_and(|c| !matches!(c, ' ' | '\t'))
                    {
                        return Err(NotCovered::Unclear);
                    }
                } else {
                    file = true;
                }
            }
            '\'' | '"' => {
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
    Ok(out)
}

/// The command of `request`, as words, if a rule could cover it.
fn command(request: &ApprovalRequest) -> Result<Vec<String>, NotCovered> {
    if !matches!(
        request.tool.as_str(),
        "run_command" | "Bash" | "bash" | "shell"
    ) || request.truncated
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
    let line = match summary.split_once('\n') {
        None => summary,
        Some((line, reason)) => {
            let reason = reason
                .strip_prefix("[outside the sandbox: ")
                .and_then(|r| r.strip_suffix(']'))
                .ok_or(NotCovered::Several)?;
            if reason.contains(|c: char| c.is_control() || "$`;&|<>(){}\\!".contains(c)) {
                return Err(NotCovered::Several);
            }
            line
        }
    };
    words(line)
}

/// Whether a rule with this start covers `request`.
pub fn covers(prefix: &str, request: &ApprovalRequest) -> Result<(), NotCovered> {
    let prefix = parse_prefix(prefix)?;
    if starts(&prefix, &command(request)?) {
        Ok(())
    } else {
        Err(NotCovered::OtherStart)
    }
}

/// The start to offer for `request`.
pub fn suggest(request: &ApprovalRequest) -> Result<String, NotCovered> {
    let prefix = suggestion(&command(request)?);
    covers(&prefix, request).map(|()| prefix)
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

    #[test]
    fn a_rule_covers_what_starts_like_it() {
        let shot = "adb -s 192.0.2.7:37567 exec-out screencap -p > /tmp/ble-watch-far.png\n\
                    [outside the sandbox: ¿Permites guardar la medición con la pulsera alejada?]";
        for (prefix, summary) in [
            ("adb", shot),
            ("adb exec-out", shot),
            ("adb -s 192.0.2.7:37567", shot),
            ("adb", "adb devices"),
            ("adb shell", "adb -s x shell 'pm list; echo $HOME'"),
            ("adb", "adb logcat -d 2>&1"),
            ("adb", "adb logcat -d 2>/dev/null"),
            ("git status", "git -C /srv/x status --short"),
            ("cargo test", "cargo test -p koine \"a b\""),
        ] {
            assert_eq!(covers(prefix, &request(summary)), Ok(()), "{summary}");
        }
        assert_eq!(suggest(&request(shot)).as_deref(), Ok("adb"));
        let git = request("git -C /srv/x status --short");
        assert_eq!(suggest(&git).as_deref(), Ok("git status"));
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
            ("adb devices > /srv/.profile", Files),
            ("adb devices > /tmp/../srv/x", Files),
            ("adb devices > ~/.profile", Unclear),
            ("adb devices >& /srv/x", Unclear),
            ("adb devices &> /srv/x", Several),
            ("adb devices > /tmp/a > /srv/x", Files),
            ("adb devices > '/srv/x'", Files),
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
            assert_eq!(covers("adb", &request(summary)), Err(why), "{summary}");
        }
        for change in [
            |r: &mut ApprovalRequest| r.tool = "write_file".into(),
            |r: &mut ApprovalRequest| r.truncated = true,
            |r: &mut ApprovalRequest| r.detail = Some("adb devices; rm x".into()),
        ] {
            let mut r = request("adb devices");
            change(&mut r);
            assert_eq!(covers("adb", &r), Err(NotACommand));
        }
    }

    #[test]
    fn no_rule_approves_everything() {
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
            ("rm -f x", Anything),
            ("sudo adb", Anything),
            ("bash -c", Anything),
            ("python3.12 x.py", Anything),
            ("env adb", Anything),
            ("git", NeedsAction),
            ("git -C /x", NeedsAction),
            ("git -c a=b status", NeedsAction),
            ("npm", NeedsAction),
        ] {
            assert_eq!(parse_prefix(prefix), Err(why), "{prefix:?}");
        }
        // `-c` can run anything: it is not passed over.
        let alias = request("git -c core.pager=x status");
        assert_eq!(covers("git status", &alias), Err(OtherStart));
        assert_eq!(suggest(&request("python3 x.py")), Err(Anything));
    }
}
