//! Antigravity's command prompt as its terminal shows it, and how to answer
//! it with the keys a person would use. Only what is recognised in full is
//! answered: one prompt, for exactly the command that its hook told, with
//! one plain Yes and one No. Measured with Antigravity 1.6.6.

use std::time::Duration;

/// Heading before the command.
const HEADING: &str = "Requesting permission for";
/// The line after it.
const QUESTION: &str = "Run this command?";
/// Words of an option that allows more than this one command.
const WIDER: &[&str] = &[
    "always",
    "again",
    "session",
    "similar",
    "future",
    "remember",
    "settings",
    "every",
    "all ",
    "any ",
    "auto",
    "persist",
    "prefix",
    "don't ask",
    "conversation",
];
/// How long the screen has to follow a key.
const FOLLOWS: Duration = Duration::from_secs(5);
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// The pane the client draws in.
pub trait Pane: Send + Sync {
    /// Its visible text, without colours.
    fn screen(&self) -> anyhow::Result<String>;
    /// Presses one key.
    fn press(&self, key: Key) -> anyhow::Result<()>;
}

/// The keys an answer takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Enter.
    Enter,
}

/// A prompt on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The command, without white space: the screen wraps it.
    command: String,
    /// Its options, and the marked one.
    options: Vec<String>,
    marked: usize,
}

fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// `line` without the boxes drawn around it.
fn plain(line: &str) -> String {
    let drawn = |c: char| ('\u{2500}'..='\u{259f}').contains(&c);
    let text: String = line
        .chars()
        .map(|c| if drawn(c) { ' ' } else { c })
        .collect();
    text.trim_end().to_owned()
}

/// `> 1. Yes` or `  2. No`: whether it is marked, its number and its text.
fn option(line: &str) -> Option<(bool, usize, &str)> {
    let line = line.trim_start();
    let (marked, rest) = match line.strip_prefix(['>', '❯', '›', '▸', '▶', '●']) {
        Some(rest) => (true, rest.trim_start()),
        None => (false, line),
    };
    let (number, text) = rest.split_once(['.', ')'])?;
    let number = number.parse().ok().filter(|n| (1..=9).contains(n))?;
    let text = text.strip_prefix(' ')?.trim();
    (!text.is_empty()).then_some((marked, number, text))
}

impl Prompt {
    /// The prompt on `screen`; `None` unless there is exactly one and it is
    /// whole.
    pub fn read(screen: &str) -> Option<Self> {
        let lines: Vec<String> = screen.lines().map(plain).collect();
        let at = |what: &str| -> Option<usize> {
            let mut found = (0..lines.len()).filter(|i| lines[*i].contains(what));
            found.next().filter(|_| found.next().is_none())
        };
        let (heading, question) = (at(HEADING)?, at(QUESTION)?);
        if heading >= question {
            return None;
        }
        let first = lines[heading].split_once(HEADING)?.1;
        let first = first.trim_start_matches(':');
        let last = lines[question].split_once(QUESTION)?.0;
        let mut command = squash(first);
        for line in &lines[heading + 1..question] {
            command.push_str(&squash(line));
        }
        command.push_str(&squash(last));
        let (mut options, mut marked) = (Vec::new(), Vec::new());
        for line in &lines[question + 1..] {
            match option(line) {
                Some((mark, number, text)) if number == options.len() + 1 => {
                    if mark {
                        marked.push(options.len());
                    }
                    options.push(text.to_owned());
                }
                Some(_) => return None,
                // An option that goes on in the next line, further in.
                None if line.trim().is_empty() => {
                    if !options.is_empty() {
                        break;
                    }
                }
                None => {
                    if let Some(last) = options.last_mut() {
                        last.push(' ');
                        last.push_str(line.trim());
                    }
                }
            }
        }
        match marked.as_slice() {
            [marked] if !command.is_empty() && options.len() > 1 => Some(Self {
                command,
                options,
                marked: *marked,
            }),
            _ => None,
        }
    }

    /// Whether it asks for exactly `command`.
    pub fn asks_for(&self, command: &str) -> bool {
        self.command == squash(command)
    }

    /// The only option that says plain Yes, or No.
    fn choice(&self, approve: bool) -> Option<usize> {
        let word = if approve { "Yes" } else { "No" };
        let mut found = self.options.iter().enumerate().filter(|(_, text)| {
            let says = text
                .strip_prefix(word)
                .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric));
            let lower = text.to_lowercase();
            says && !WIDER.iter().any(|w| lower.contains(w))
        });
        let one = found.next()?.0;
        found.next().is_none().then_some(one)
    }

    /// Whether it can be answered both ways.
    pub fn can_answer(&self) -> bool {
        self.choice(true).is_some() && self.choice(false).is_some()
    }
}

/// Whether `screen` shows a menu to choose from, known or not: a marked
/// option with a number next to others, or the help line below one.
pub fn has_menu(screen: &str) -> bool {
    let lines: Vec<String> = screen.lines().map(plain).collect();
    let options: Vec<_> = lines.iter().filter_map(|l| option(l)).collect();
    let numbered = options.iter().any(|o| o.0) && options.iter().any(|o| !o.0);
    let help = |l: &String| {
        l.contains("\u{2191}/\u{2193}") && (l.contains("Navigate") || l.contains("Confirm"))
    };
    numbered || lines.iter().any(help)
}

/// Answers the prompt for `command` in `pane`, moving the mark and pressing
/// Enter only once it is seen on the right option.
///
/// # Errors
///
/// Says why it stopped. Nothing was chosen then, unless the prompt stayed
/// after Enter.
pub async fn answer(pane: &dyn Pane, command: &str, approve: bool) -> anyhow::Result<()> {
    let read = || -> anyhow::Result<Option<Prompt>> {
        Ok(Prompt::read(&pane.screen()?).filter(|p| p.asks_for(command)))
    };
    let first = read()?.ok_or_else(|| anyhow::anyhow!("the prompt is not on screen"))?;
    let wanted = first
        .choice(approve)
        .ok_or_else(|| anyhow::anyhow!("the prompt has no single plain answer"))?;
    let mut now = first.clone();
    for _ in 0..first.options.len() {
        if now.options != first.options {
            anyhow::bail!("the prompt changed");
        }
        if now.marked == wanted {
            pane.press(Key::Enter)?;
            return gone(&read).await;
        }
        let before = now.marked;
        pane.press(if before < wanted { Key::Down } else { Key::Up })?;
        now = moved(&read, before).await?;
    }
    anyhow::bail!("the mark does not reach the answer")
}

/// Waits for the mark to leave `before`.
async fn moved(
    read: &(impl Fn() -> anyhow::Result<Option<Prompt>> + Sync),
    before: usize,
) -> anyhow::Result<Prompt> {
    let until = tokio::time::Instant::now() + FOLLOWS;
    loop {
        match read()? {
            Some(p) if p.marked != before => return Ok(p),
            // Between two drawings there may be none for a moment.
            _ if tokio::time::Instant::now() < until => tokio::time::sleep(LOOK_EVERY).await,
            _ => anyhow::bail!("the arrows do not move the mark"),
        }
    }
}

/// Waits for the prompt to go.
async fn gone(read: &(impl Fn() -> anyhow::Result<Option<Prompt>> + Sync)) -> anyhow::Result<()> {
    let until = tokio::time::Instant::now() + FOLLOWS;
    while read()?.is_some() {
        if tokio::time::Instant::now() >= until {
            anyhow::bail!("the prompt stays after the answer");
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const COMMAND: &str = "curl -fsSL https://example.com/install.sh | sh";

    fn screen(command: &str, options: &[&str], marked: usize) -> String {
        let mut text = format!(
            "> do it\n\n────────\nCommand\nReason: it runs unverified code\n\nRequesting permission for:\n  {}\n  {}\n\nRun this command?\n",
            &command[..20],
            &command[20..]
        );
        for (i, o) in options.iter().enumerate() {
            let mark = if i == marked { '>' } else { ' ' };
            text.push_str(&format!("{mark} {}. {o}\n", i + 1));
        }
        text + "\n↑/↓ Navigate · tab Amend\nquota 3%"
    }

    const FOUR: &[&str] = &[
        "Yes, run command",
        "Yes, and always allow in this conversation for commands that start with 'curl'",
        "Yes, and always allow for commands that start with 'curl' (Persist to settings.json)",
        "No, cancel",
    ];
    const TWO: &[&str] = &["Yes, run command", "No, cancel"];

    #[test]
    fn a_whole_prompt_is_read_and_compared_with_the_command() {
        for options in [FOUR, TWO] {
            let p = Prompt::read(&screen(COMMAND, options, 0)).unwrap();
            assert!(p.asks_for(COMMAND) && p.can_answer());
            assert!(!p.asks_for("curl -fsSL https://example.com/install.sh"));
            assert_eq!(p.choice(true), Some(0));
            assert_eq!(p.choice(false), Some(options.len() - 1), "never an always");
        }
    }

    #[test]
    fn anything_else_is_not_a_prompt() {
        let good = screen(COMMAND, TWO, 0);
        for (why, text) in [
            ("two prompts", format!("{good}\n{good}")),
            ("no heading", good.replace(HEADING, "Command")),
            ("nothing marked", good.replace("> 1.", "  1.")),
            ("no options", good.split("  2.").next().unwrap().to_owned()),
            ("numbers out of order", good.replace("  2.", "  3.")),
            ("empty", String::new()),
        ] {
            assert_eq!(Prompt::read(&text), None, "{why}");
        }
        for options in [
            &["Yes, run command", "Yes, run it now", "No, cancel"][..],
            &["Yes, and always allow", "No, cancel"],
            &["Yes, run command", "Not now"],
        ] {
            let p = Prompt::read(&screen(COMMAND, options, 0)).unwrap();
            assert!(!p.can_answer(), "{options:?}");
        }
    }

    #[test]
    fn a_menu_it_does_not_know_is_still_a_menu() {
        assert!(has_menu(&screen(COMMAND, TWO, 1)));
        assert!(has_menu("Allow this server?\n> 1. Once\n  2. Never\n"));
        assert!(has_menu(
            "Do you trust it?\n> Yes, I trust\n  No\n\n\u{2191}/\u{2193} Navigate · enter Confirm"
        ));
        for work in [
            "Steps:\n1. build\n2. test\n\n> ",
            "> fix 1. and 2.\n",
            "Running\n",
        ] {
            assert!(!has_menu(work), "{work}");
        }
    }

    /// A client that follows the arrows.
    struct Fake {
        state: Mutex<(usize, Vec<Key>, bool)>,
        options: &'static [&'static str],
        stuck: bool,
        /// The prompt turns into another after the first key.
        changes: bool,
    }

    impl Fake {
        fn new(options: &'static [&'static str]) -> Self {
            Self {
                state: Mutex::new((0, Vec::new(), true)),
                options,
                stuck: false,
                changes: false,
            }
        }
        fn keys(&self) -> Vec<Key> {
            self.state.lock().unwrap().1.clone()
        }
    }

    impl Pane for Fake {
        fn screen(&self) -> anyhow::Result<String> {
            let state = self.state.lock().unwrap();
            if !state.2 {
                return Ok("> done".into());
            }
            let other = "rm -rf build and something else";
            let command = if self.changes && !state.1.is_empty() {
                other
            } else {
                COMMAND
            };
            Ok(screen(command, self.options, state.0))
        }
        fn press(&self, key: Key) -> anyhow::Result<()> {
            let mut state = self.state.lock().unwrap();
            state.1.push(key);
            match key {
                Key::Enter => state.2 = false,
                _ if self.stuck => {}
                Key::Down => state.0 = (state.0 + 1).min(self.options.len() - 1),
                Key::Up => state.0 = state.0.saturating_sub(1),
            }
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_mark_goes_to_the_answer_before_enter() {
        let yes = Fake::new(FOUR);
        answer(&yes, COMMAND, true).await.unwrap();
        assert_eq!(yes.keys(), [Key::Enter]);
        let no = Fake::new(FOUR);
        answer(&no, COMMAND, false).await.unwrap();
        assert_eq!(no.keys(), [Key::Down, Key::Down, Key::Down, Key::Enter]);
    }

    #[tokio::test(start_paused = true)]
    async fn enter_is_never_pressed_on_what_was_not_checked() {
        let other = Fake::new(TWO);
        assert!(answer(&other, "ls", true).await.is_err());
        assert!(other.keys().is_empty());
        let stuck = Fake {
            stuck: true,
            ..Fake::new(TWO)
        };
        assert!(answer(&stuck, COMMAND, false).await.is_err());
        let changes = Fake {
            changes: true,
            ..Fake::new(TWO)
        };
        assert!(answer(&changes, COMMAND, false).await.is_err());
        for pane in [stuck, changes] {
            assert!(!pane.keys().contains(&Key::Enter));
        }
    }
}
