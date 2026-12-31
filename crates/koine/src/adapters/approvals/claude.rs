//! Claude Code's PermissionRequest hook. Measured with 2.1.358: the prompt
//! and the hook live at once and the first answer wins; a No in the terminal
//! ends the hook's process, a Yes does not, but the session says that it no
//! longer waits. A subagent's prompt shows only when the hook ends.

use std::io::{Seek, SeekFrom};

use koine_protocol::approval::{
    Choice, MAX_DETAIL, MAX_PROMPT_SECONDS, PLAN_TOOL, QUESTION_TOOL, Question,
};
use koine_protocol::confirmation;
use serde_json::{Value, json};

use super::super::approval_client::{Decision, More};
use super::super::processes;
use super::*;

/// How often the hook looks whether the terminal answered.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// How long whoever sits at the terminal has before the devices ring.
const RING_AFTER: chrono::Duration = chrono::Duration::seconds(30);
/// Before trying again a request that was lost on the way: twice as long
/// each time, up to a minute.
const AGAIN: Duration = Duration::from_secs(2);
const AGAIN_AT_MOST: Duration = Duration::from_secs(60);

/// What a prompt of Claude Code adds to its request.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Extra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    questions: Vec<Question>,
    /// The prompt is in the terminal meanwhile.
    in_terminal: bool,
}

#[derive(Deserialize)]
struct HookInput {
    hook_event_name: String,
    session_id: String,
    #[serde(default)]
    transcript_path: PathBuf,
    cwd: String,
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
    #[serde(default)]
    agent_id: Option<String>,
}

/// The directory a bridge started by the Claude Code process `client`
/// shares with that session's hooks: several sessions may share a project.
pub(super) fn socket_dir(state: &Path, client: u32) -> PathBuf {
    state.join("approvals/claude").join(client.to_string())
}

/// Removes the directories of sessions that ended.
pub(super) fn forget_ended(state: &Path) {
    let Some(alive) = processes::alive() else {
        return;
    };
    let entries = std::fs::read_dir(state.join("approvals/claude"));
    for entry in entries.into_iter().flatten().flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.parse::<u32>().ok());
        if pid.is_some_and(|pid| !alive.contains(&pid)) {
            for file in [SOCKET, "approvals.lock"] {
                let _ = std::fs::remove_file(entry.path().join(file));
            }
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

/// The Claude Code process this hook runs for, if a bridge serves it.
fn client(state: &Path) -> Option<u32> {
    if !state.join("approvals/claude").is_dir() {
        return None;
    }
    let served = |pid: &u32| !is_absent(&socket_dir(state, *pid).join(SOCKET));
    let parent = std::os::unix::process::parent_id();
    Some(parent)
        .filter(served)
        .or_else(|| processes::above_shells(parent).filter(served))
}

/// The questions as they are asked, or `None` if a secret in one of them, or
/// two alike, would make an answer to it unclear.
fn questions(input: &Value) -> Option<Vec<Question>> {
    let plain = |v: &Value| -> Option<String> {
        let text = v.as_str()?;
        (!text.is_empty() && confirmation::cover_prose(text) == text).then(|| text.to_owned())
    };
    let mut out: Vec<Question> = Vec::new();
    for q in input["questions"].as_array()? {
        let question = plain(&q["question"])?;
        if out.iter().any(|x| x.question == question) {
            return None;
        }
        let options = q["options"].as_array()?.iter().map(|o| {
            Some(Choice {
                label: plain(&o["label"])?,
                description: confirmation::cover_prose(
                    o["description"].as_str().unwrap_or_default(),
                ),
            })
        });
        out.push(Question {
            question,
            options: options.collect::<Option<_>>()?,
            multiple: q["multiSelect"] == true,
        });
    }
    (!out.is_empty()).then_some(out)
}

fn cut(text: &str, max: usize) -> String {
    text[..text.floor_char_boundary(max)].to_owned()
}

impl HookInput {
    /// The request for the panel, or why it stays in the terminal.
    fn request(&self, wait_seconds: u64) -> Result<LocalRequest, &'static str> {
        let input = &self.tool_input;
        let mut asked = Vec::new();
        // What to read, and whether the summary is enough to know it all.
        let (summary, whole) = match self.tool_name.as_str() {
            PLAN_TOOL => {
                let plan = input["plan"]
                    .as_str()
                    .filter(|p| !p.trim().is_empty())
                    .ok_or("a plan with no text")?;
                let first = plan.lines().find(|l| !l.trim().is_empty());
                let title = first.unwrap_or_default().trim_start_matches(['#', ' ']);
                let title = confirmation::cover_prose(title);
                (cut(&title, 200), Some(confirmation::cover_prose(plan)))
            }
            QUESTION_TOOL => {
                asked = questions(input).ok_or("questions that cannot be shown as they are")?;
                let all: Vec<&str> = asked.iter().map(|q| q.question.as_str()).collect();
                (cut(&all.join("\n"), MAX_SUMMARY), None)
            }
            tool => {
                let path = ["file_path", "notebook_path"]
                    .iter()
                    .find_map(|k| input[*k].as_str());
                let text = match (input["command"].as_str(), path) {
                    (Some(command), _) => command.to_owned(),
                    // Where, not the contents, as with every client.
                    (None, Some(path)) => path.to_owned(),
                    (None, None) if tool == "WebFetch" => {
                        input["url"].as_str().unwrap_or_default().to_owned()
                    }
                    (None, None) => input.to_string(),
                };
                let (text, was_cut) = confirmation::cover_whole(&text, MAX_DETAIL);
                if was_cut || text.trim().is_empty() {
                    return Err("too long to be read whole, or empty");
                }
                if text.len() > MAX_SUMMARY {
                    (cut(&text, MAX_SUMMARY), Some(text))
                } else {
                    (text, None)
                }
            }
        };
        let request = LocalRequest {
            tool: self.tool_name.clone(),
            conversation: self.session_id.clone(),
            summary,
            truncated: false,
            cwd: self.cwd.clone(),
            wait_seconds,
            codex: None,
            claude: Some(Extra {
                detail: whole,
                questions: asked,
                in_terminal: self.agent_id.is_none(),
            }),
            why: Why::Unknown,
            left: None,
            call: None,
        };
        let fits = request.valid()
            && request.claude.as_ref().is_some_and(|c| {
                let questions = serde_json::to_string(&c.questions).map_or(0, |q| q.len());
                c.detail.as_ref().map_or(0, String::len) + questions <= MAX_DETAIL
            });
        fits.then_some(request)
            .ok_or("too long to be read whole, or malformed")
    }

    /// What Claude Code reads. `None` leaves it to the terminal.
    fn response(&self, decision: HookDecision) -> Option<Value> {
        let decision = match decision {
            HookDecision::AutoApprove if self.tool_name == QUESTION_TOOL => return None,
            // A plan is approved only with its own input given back.
            HookDecision::AutoApprove if self.tool_name == PLAN_TOOL => {
                json!({"behavior": "allow", "updatedInput": self.tool_input})
            }
            HookDecision::AutoApprove => json!({"behavior": "allow"}),
            HookDecision::Answered { answers } => {
                let mut input = self.tool_input.clone();
                input["answers"] = json!(answers);
                json!({"behavior": "allow", "updatedInput": input})
            }
            HookDecision::Deny { reason } => json!({"behavior": "deny", "message": reason}),
            HookDecision::Ask => return None,
        };
        Some(json!({"hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": decision,
        }}))
    }
}

/// Whether the terminal answered, from what Claude Code writes of the
/// session: its state, and a line in the transcript when a call starts.
struct Terminal {
    session: PathBuf,
    transcript: PathBuf,
    read: u64,
    tool: String,
    input: Value,
    was_waiting: bool,
    not_waiting: u8,
}

impl Terminal {
    fn new(config: &Path, client: u32, input: &HookInput) -> Self {
        let transcript = input.transcript_path.clone();
        Self {
            session: config.join(format!("sessions/{client}.json")),
            read: std::fs::metadata(&transcript).map_or(0, |m| m.len()),
            transcript,
            tool: input.tool_name.clone(),
            input: input.tool_input.clone(),
            was_waiting: false,
            not_waiting: 0,
        }
    }

    /// The session's state, if this version of Claude Code says it.
    fn state(&self) -> Option<String> {
        let text = std::fs::read(&self.session).ok()?;
        let session: Value = serde_json::from_slice(&text).ok()?;
        session["status"].as_str().map(str::to_owned)
    }

    fn started(&mut self) -> bool {
        let new = (|| {
            let mut file = File::open(&self.transcript).ok()?;
            file.seek(SeekFrom::Start(self.read)).ok()?;
            let mut bytes = Vec::new();
            file.take(MAX_HOOK_BYTES).read_to_end(&mut bytes).ok()?;
            Some(bytes)
        })()
        .unwrap_or_default();
        // A line half written is read whole the next time.
        let whole = match new.iter().rposition(|b| *b == b'\n') {
            Some(at) => at + 1,
            None if new.len() as u64 == MAX_HOOK_BYTES => new.len(),
            None => 0,
        };
        self.read += whole as u64;
        new[..whole].split(|b| *b == b'\n').any(|line| {
            serde_json::from_slice::<Value>(line).is_ok_and(|line| {
                line["type"] == "call-started"
                    && line["name"] == self.tool.as_str()
                    && line["input"] == self.input
            })
        })
    }

    /// Whether the prompt is over.
    fn answered(&mut self) -> bool {
        match self.state().as_deref() {
            Some("waiting") => (self.was_waiting, self.not_waiting) = (true, 0),
            Some(_) if self.was_waiting => self.not_waiting += 1,
            _ => {}
        }
        self.not_waiting >= 2 || self.started()
    }

    async fn wait(mut self) {
        while !self.answered() {
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }
}

/// Until the shell that runs this hook is gone, for a client that ends only
/// that one.
async fn orphaned() {
    let parent = std::os::unix::process::parent_id();
    while std::os::unix::process::parent_id() == parent {
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

/// The bridge's answer. The connection stays open both ways: the bridge
/// takes its end as the end of the prompt.
async fn exchange_open(dir: &Path, request: &LocalRequest) -> anyhow::Result<Option<HookDecision>> {
    check_directory(dir)?;
    let mut stream = UnixStream::connect(dir.join(SOCKET)).await?;
    let mut bytes = serde_json::to_vec(request)?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await?;
    let mut answer = Vec::new();
    (&mut stream)
        .take(MAX_SOCKET_BYTES)
        .read_to_end(&mut answer)
        .await?;
    Ok(serde_json::from_slice(&answer).ok())
}

/// Handles one `PermissionRequest`. Without an answer it prints nothing, and
/// Claude Code goes on as if the hook were not there. Where a bridge serves
/// the session it leaves one line in `<state>/logs/hooks/claude.log`.
pub async fn hook() {
    let mut bytes = Vec::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_HOOK_BYTES)
        .read_to_end(&mut bytes);
    let Some(state) = crate::adapters::quota::default_state_dir() else {
        return;
    };
    let Some(client) = client(&state) else {
        return;
    };
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".claude")))
        .unwrap_or_default();
    let log = |line: &str| client_hook_log(Some(&state), "claude", line);
    let input = match serde_json::from_slice::<HookInput>(&bytes) {
        Ok(input) if input.hook_event_name == "PermissionRequest" => input,
        Ok(_) => return,
        Err(e) => {
            log(&format!(
                "unreadable payload ({e}); fields: {}",
                payload_fields(&bytes)
            ));
            return;
        }
    };
    let (answer, why) = answer(&input, &socket_dir(&state, client), &config, client).await;
    log(&format!(
        "{} conversation {}: {why}",
        input.tool_name, input.session_id
    ));
    if let Some(answer) = answer {
        let _ = serde_json::to_writer(io::stdout().lock(), &answer);
        let _ = io::stdout().write_all(b"\n");
    }
}

async fn answer(
    input: &HookInput,
    dir: &Path,
    config: &Path,
    client: u32,
) -> (Option<Value>, String) {
    let terminal = Terminal::new(config, client, input);
    // Longer than the others only where its end can be seen.
    let wait = if input.agent_id.is_none() && terminal.state().is_some() {
        MAX_PROMPT_SECONDS
    } else {
        MAX_WAIT_SECONDS
    };
    let request = match input.request(wait) {
        Ok(request) => request,
        Err(why) => return (None, format!("{why}: left to the terminal")),
    };
    let ended = async {
        if input.agent_id.is_none() {
            terminal.wait().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let limit = Duration::from_secs(wait) + HOOK_EXTRA;
    tokio::select! {
        answer = timeout(limit, exchange_open(dir, &request)) => match answer {
            Ok(Ok(Some(decision))) => {
                let why = match &decision {
                    HookDecision::AutoApprove | HookDecision::Answered { .. } => {
                        "answered in the panel"
                    }
                    HookDecision::Deny { .. } => "denied in the panel",
                    HookDecision::Ask => "nobody answered in the panel: left to the terminal",
                };
                (input.response(decision), why.into())
            }
            Ok(Ok(None)) => (
                None,
                "not managed, or the panel is away (see the bridge's log): left to the terminal"
                    .into(),
            ),
            Ok(Err(e)) => (None, format!("no bridge ({e:#}): left to the terminal")),
            Err(_) => (None, "no answer in time: left to the terminal".into()),
        },
        () = ended => (None, "answered in the terminal".into()),
        () = orphaned() => (None, "ended by the client".into()),
    }
}

/// Until the hook is gone: it writes nothing after its request.
async fn closed(stream: &mut UnixStream) {
    let mut byte = [0];
    while matches!(stream.read(&mut byte).await, Ok(n) if n > 0) {}
}

impl ApprovalBridge {
    /// Asks the operator about a prompt that Claude Code shows, for as long as
    /// its hook holds `stream`. `None` leaves it to the terminal.
    pub(super) async fn ask_claude(
        &self,
        request: &LocalRequest,
        extra: &Extra,
        stream: &mut UnixStream,
    ) -> Option<HookDecision> {
        let asked_at = Utc::now();
        let expires_at = asked_at + chrono::Duration::seconds(request.wait_seconds as i64);
        let ring_at = if extra.in_terminal {
            asked_at + RING_AFTER
        } else {
            asked_at
        };
        let mut again = AGAIN;
        loop {
            let mut review = request.review(expires_at);
            review.more = More {
                detail: extra.detail.clone(),
                questions: extra.questions.clone(),
                asked_at: Some(asked_at),
                ring_at: Some(ring_at),
            };
            let submitted = tokio::select! {
                // If koined got it, it drops what no bridge follows.
                () = closed(stream) => return None,
                sent = self.client.submit_prompt(review) => sent,
            };
            let why = match submitted {
                Ok(None) => return None,
                Ok(Some(submitted)) => {
                    let left = (expires_at - Utc::now()).to_std().unwrap_or_default();
                    let answer = tokio::select! {
                        () = closed(stream) => {
                            if let Err(e) = self.client.cancel(&submitted).await {
                                tracing::info!("an answered prompt was not withdrawn: {e:#}");
                            }
                            return None;
                        }
                        answer = timeout(left, self.client.decision(&submitted)) => answer,
                    };
                    match answer {
                        Ok(Ok(decision)) => return Some(verdict(decision)),
                        Err(_) => {
                            self.client.unanswered(&submitted, Unanswered::LeftToClient);
                            return Some(HookDecision::Ask);
                        }
                        Ok(Err(e)) => e,
                    }
                }
                Err(e) => e,
            };
            // koined was away for a while, or no longer manages it: the next
            // try says which. A subagent's prompt goes to the terminal now.
            tracing::info!("a prompt did not reach the panel: {why:#}");
            if !extra.in_terminal || Utc::now() >= expires_at {
                return None;
            }
            tokio::select! {
                () = closed(stream) => return None,
                () = tokio::time::sleep(again) => {}
            }
            again = (again * 2).min(AGAIN_AT_MOST);
        }
    }
}

fn verdict(decision: Decision) -> HookDecision {
    match decision {
        Decision {
            approved: false,
            reason,
            ..
        } => HookDecision::Deny {
            reason: reason.unwrap_or_else(|| "Denied by the Koine operator".into()),
        },
        Decision { answers, .. } if !answers.is_empty() => HookDecision::Answered { answers },
        _ => HookDecision::AutoApprove,
    }
}

#[cfg(test)]
mod tests;
