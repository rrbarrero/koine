//! What the client that started this bridge is running, read with `ps`:
//! only numbers, ages and names, never arguments.

use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::app::calls::Processes;

/// A process started this much before its call was told is still of it.
const SLACK: Duration = Duration::from_secs(2);

struct Process {
    pid: u32,
    parent: u32,
    age: Duration,
    name: String,
}

/// `[[days-]hours:]minutes:seconds`, as every `ps` writes `etime`.
fn age(text: &str) -> Option<Duration> {
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) => (days.parse::<u64>().ok()?, rest),
        None => (0, text),
    };
    let mut seconds = 0;
    let parts: Vec<&str> = rest.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    for part in parts {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(days * 86_400 + seconds))
}

/// The lines of `ps -A -o pid= -o ppid= -o etime= -o comm=`. On macOS the
/// name is a path and may have spaces.
fn parse(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let parent = words.next()?.parse().ok()?;
            let age = age(words.next()?)?;
            let path = words.collect::<Vec<_>>().join(" ");
            let name = path.rsplit('/').next().unwrap_or_default().to_owned();
            Some(Process {
                pid,
                parent,
                age,
                name,
            })
        })
        .collect()
}

/// Whether `client` has a descendant younger than `limit`, leaving out
/// `me`, what I started and koine's hooks. `None` if `client` is not
/// Antigravity. Measured with 1.6.6: at rest its only child is the bridge; a
/// command adds one, inside the sandbox under a wrapper of its own.
fn runs(all: &[Process], client: u32, me: u32, limit: Duration) -> Option<bool> {
    let name = &all.iter().find(|p| p.pid == client)?.name;
    if !name.starts_with("agy") && !name.to_ascii_lowercase().contains("antigravity") {
        return None;
    }
    let mut children: HashMap<u32, Vec<&Process>> = HashMap::new();
    for p in all {
        children.entry(p.parent).or_default().push(p);
    }
    let (mut next, mut seen) = (vec![client], HashSet::from([me]));
    while let Some(pid) = next.pop() {
        for p in children.get(&pid).into_iter().flatten() {
            if !seen.insert(p.pid) || p.name == "koine" {
                continue;
            }
            if p.age <= limit {
                return Some(true);
            }
            next.push(p.pid);
        }
    }
    Some(false)
}

/// The processes of the client that started this bridge.
pub struct ClientProcesses;

fn read() -> Option<Vec<Process>> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "etime=", "-o"])
        .arg("comm=")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(parse(&String::from_utf8_lossy(&output.stdout)))
}

/// `from` and the processes it hangs from, nearest first.
fn line(all: &[Process], from: u32) -> Vec<u32> {
    let mut up = vec![from];
    while let Some(p) = all.iter().find(|p| Some(&p.pid) == up.last()) {
        if p.parent <= 1 || up.contains(&p.parent) {
            break;
        }
        up.push(p.parent);
    }
    up
}

/// The processes this bridge hangs from: its client, and what started it.
pub fn ancestors() -> Vec<u32> {
    let client = std::os::unix::process::parent_id();
    read().map_or_else(|| vec![client], |all| line(&all, client))
}

/// A process, as others may look at it.
pub struct Named {
    /// Its number.
    pub pid: u32,
    /// Its parent's.
    pub parent: u32,
    /// The file it runs, without its folder.
    pub name: String,
}

/// The processes there are.
pub fn named() -> Option<Vec<Named>> {
    let all = read()?.into_iter().map(|p| Named {
        pid: p.pid,
        parent: p.parent,
        name: p.name,
    });
    Some(all.collect())
}

/// Every process alive.
pub fn alive() -> Option<HashSet<u32>> {
    Some(read()?.iter().map(|p| p.pid).collect())
}

/// The first of `from` and the processes above it that is not a shell.
fn first_not_shell(all: &[Process], from: u32) -> Option<u32> {
    line(all, from).into_iter().find(|pid| {
        all.iter().find(|p| p.pid == *pid).is_some_and(|p| {
            // A login shell has a dash before its name.
            let name = p.name.trim_start_matches('-');
            !["sh", "bash", "dash", "zsh", "ksh", "fish"].contains(&name)
        })
    })
}

/// [`first_not_shell`] of the processes there are now.
pub fn above_shells(from: u32) -> Option<u32> {
    first_not_shell(&read()?, from)
}

impl Processes for ClientProcesses {
    fn started_within(&self, age: Duration) -> Option<bool> {
        runs(
            &read()?,
            std::os::unix::process::parent_id(),
            std::process::id(),
            age + SLACK,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: &str = "\
      1       0 12-03:04:05 systemd
    100       1    02:00:00 agy
    110     100    01:59:58 koine
    111     110       00:00 ps
    120     100    01:59:50 node
    200       1       00:05 cron
";

    const MACOS: &str = "\
    1     0 03-01:02:03 /sbin/launchd
  100     1    02:00:00 /Applications/Some App/agy
  110   100       59:58 /opt/koine/bin/koine
";

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn ages_are_read_in_every_form() {
        assert_eq!(age("00:07"), Some(secs(7)));
        assert_eq!(age("59:58"), Some(secs(3598)));
        assert_eq!(age("02:00:00"), Some(secs(7200)));
        assert_eq!(age("12-03:04:05"), Some(secs(12 * 86_400 + 11_045)));
        for odd in ["", "7", "a:b", "1:2:3:4"] {
            assert_eq!(age(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_command_shows_as_a_young_process_of_the_client() {
        let at_rest = parse(LINUX);
        // Its servers are older, `ps` is mine and cron is not its.
        assert_eq!(runs(&at_rest, 100, 110, secs(30)), Some(false));
        let busy = parse(&format!(
            "{LINUX}    300     120       00:21 bash\n    301     300       00:20 sleep\n"
        ));
        assert_eq!(runs(&busy, 100, 110, secs(30)), Some(true));
        assert_eq!(runs(&busy, 100, 110, secs(10)), Some(false), "an older one");
    }

    #[test]
    fn macos_gives_paths_with_spaces() {
        let all = parse(MACOS);
        assert_eq!(all[1].name, "agy");
        assert_eq!(runs(&all, 100, 110, secs(30)), Some(false));
    }

    #[test]
    fn a_process_hangs_from_the_ones_above_it() {
        assert_eq!(line(&parse(LINUX), 120), [120, 100]);
        assert_eq!(line(&parse(LINUX), 999), [999]);
    }

    #[test]
    fn another_parent_says_nothing() {
        assert_eq!(runs(&parse(LINUX), 1, 110, secs(30)), None);
        assert_eq!(runs(&parse(LINUX), 999, 110, secs(30)), None);
    }

    #[test]
    fn this_machines_ps_is_understood() {
        let output = Command::new("ps")
            .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "etime=", "-o"])
            .arg("comm=")
            .output()
            .unwrap();
        let all = parse(&String::from_utf8_lossy(&output.stdout));
        let me = all.iter().find(|p| p.pid == std::process::id()).unwrap();
        assert_eq!(me.parent, std::os::unix::process::parent_id());
        assert!(me.age < Duration::from_secs(3600));
    }
}
