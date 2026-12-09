//! Work between two agents with real git repositories: one hands a subtask
//! over as a bundle, the other takes it in; the integration pushes what the
//! operator approved.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use async_trait::async_trait;
use koine_protocol::{AgentId, GroupName, Namespace};
use sha2::Digest;

use super::*;
use crate::adapters::git::Git;
use crate::ports::TaskApiError;

const TASK: &str = "tk-0a1b2c3d";
const SUB: &str = "tk-0a1b2c3d-1";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// `root/<name>`: a repository with one commit on `main`. The README holds
/// the name: two repositories made in the same second with the same
/// content would share that commit, and one would have the other's base.
fn repo(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    commit(&dir, "README", &format!("{name}\n"));
    dir
}

/// koined as a member sees it: a subtask and what was posted.
#[derive(Default)]
struct Koined {
    sub: Mutex<Value>,
    posts: Mutex<Vec<(String, Value)>>,
    integration: Mutex<Option<Value>>,
}

#[async_trait]
impl TaskApi for Koined {
    async fn get(&self, path: &[&str]) -> Result<Value, TaskApiError> {
        match path {
            ["subtasks", _] => Ok(self.sub.lock().unwrap().clone()),
            ["tasks", _, "integration"] => self
                .integration
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| TaskApiError::Refused("not the integration".into())),
            _ => Err(TaskApiError::Refused(format!("{path:?}"))),
        }
    }

    async fn post(&self, path: &[&str], body: Value) -> Result<Value, TaskApiError> {
        self.posts.lock().unwrap().push((path.join("/"), body));
        Ok(json!({ "ok": true }))
    }
}

impl Koined {
    fn subtask(base: &str, yours: bool, state: &str, bundle: Option<Value>) -> Self {
        let k = Self::default();
        *k.sub.lock().unwrap() = json!({
            "task": { "id": TASK, "group": "payments", "base": base },
            "state": state,
            "yours": yours,
            "work": { "integration": false, "bundle": bundle },
        });
        k
    }

    fn last(&self) -> (String, Value) {
        self.posts.lock().unwrap().last().cloned().unwrap()
    }
}

/// Attachments kept in memory, checked against their digest like koined's.
#[derive(Default)]
struct Files {
    kept: Mutex<HashMap<String, (Vec<u8>, String)>>,
}

#[async_trait]
impl BlobStore for Files {
    async fn upload(
        &self,
        message_id: &MessageId,
        _recipient: Option<&AgentId>,
        group: Option<&GroupName>,
        files: &[PathBuf],
    ) -> anyhow::Result<Vec<Attachment>> {
        assert_eq!(group.map(GroupName::as_str), Some("payments"));
        let mut out = Vec::new();
        for f in files {
            let bytes = std::fs::read(f)?;
            let sha = hex::encode(sha2::Sha256::digest(&bytes));
            let name = FileName::parse(f.file_name().unwrap().to_string_lossy().into_owned())?;
            let key = AttachmentKey::new(
                Namespace::parse("ns")?,
                AgentId::parse("web")?,
                message_id.clone(),
                name.clone(),
            );
            self.kept
                .lock()
                .unwrap()
                .insert(key.to_string(), (bytes.clone(), sha.clone()));
            out.push(Attachment {
                key,
                name,
                size: bytes.len() as u64,
                sha256: Sha256::parse(sha)?,
            });
        }
        Ok(out)
    }

    async fn fetch(&self, att: &Attachment, dest: Option<&Path>) -> anyhow::Result<(PathBuf, u64)> {
        let (bytes, _) = self.kept.lock().unwrap()[&att.key.to_string()].clone();
        if hex::encode(sha2::Sha256::digest(&bytes)) != att.sha256.as_str() {
            bail!("digest mismatch");
        }
        let path = dest.unwrap().join(att.name.as_str());
        std::fs::write(&path, &bytes)?;
        Ok((path, bytes.len() as u64))
    }
}

impl Files {
    /// The record koined would show for the bundle `posted`.
    fn record(&self, posted: &Value) -> Value {
        let key = posted["key"].as_str().unwrap();
        let (bytes, sha) = self.kept.lock().unwrap()[key].clone();
        let mut b = posted.clone();
        b["sha256"] = json!(sha);
        b["size"] = json!(bytes.len());
        b
    }
}

type Meanwhile = Option<Box<dyn Fn() + Send>>;

struct Approver {
    answer: OperatorAnswer,
    meanwhile: Mutex<Meanwhile>,
}

#[async_trait]
impl OperatorApproval for Approver {
    async fn ask(
        &self,
        tool: &str,
        summary: &str,
        _: &str,
        _: Duration,
    ) -> anyhow::Result<OperatorAnswer> {
        assert_eq!(tool, PUSH_TOOL);
        assert!(summary.contains(TASK), "{summary}");
        if let Some(meanwhile) = self.meanwhile.lock().unwrap().take() {
            meanwhile();
        }
        Ok(self.answer.clone())
    }
}

async fn work(
    dir: &Path,
    koined: Arc<Koined>,
    files: Arc<Files>,
    me: &str,
    approval: Option<Arc<dyn OperatorApproval>>,
) -> TaskWork {
    let repo = Git::open(dir)
        .await
        .map(|g| Arc::new(g) as Arc<dyn Repo>)
        .map_err(|e| e.to_string());
    TaskWork::new(
        koined,
        Some(files),
        repo,
        approval,
        AgentIdentity::parse(&format!("ns:{me}")).unwrap(),
        dir.parent().unwrap().join("scratch"),
    )
}

/// `web` has a worktree of `shop` on a branch of the task, one commit
/// ahead of `main`. Returns (shop, worktree, base, head).
fn web_side(root: &Path) -> (PathBuf, PathBuf, String, String) {
    let shop = repo(root, "shop");
    let base = git(&shop, &["rev-parse", "HEAD"]);
    let wt = root.join("shop-web");
    git(
        &shop,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("koine/{TASK}/refunds"),
            wt.to_str().unwrap(),
        ],
    );
    let head = commit(&wt, "refunds.rs", "fn refund() {}\n");
    (shop, wt, base, head)
}

/// Another machine's copy of `from`: only `main`, none of the task's work.
fn clone(root: &Path, from: &Path, name: &str) -> PathBuf {
    let to = root.join(name);
    git(
        root,
        &[
            "clone",
            "-q",
            "--no-local",
            "--single-branch",
            "--branch",
            "main",
            from.to_str().unwrap(),
            to.to_str().unwrap(),
        ],
    );
    to
}

#[tokio::test]
async fn a_handed_off_subtask_continues_in_another_repository() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (shop, wt, base, head) = web_side(&root);
    let files = Arc::new(Files::default());
    let koined = Arc::new(Koined::subtask("main", true, "in_progress", None));
    let web = work(&shop, koined.clone(), files.clone(), "web", None).await;

    // Work not committed, on another branch, or outside the agent's
    // repository does not travel.
    std::fs::write(wt.join("refunds.rs"), "changed").unwrap();
    let e = web
        .hand_off(SUB, "out of quota", Some(&wt))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("not committed"), "{e}");
    git(&wt, &["checkout", "-q", "--", "refunds.rs"]);
    let other = root.join("shop-other");
    git(
        &shop,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            other.to_str().unwrap(),
        ],
    );
    let e = web.hand_off(SUB, "x", Some(&other)).await.unwrap_err();
    assert!(e.to_string().contains(&format!("koine/{TASK}/")), "{e}");
    let stranger = repo(&root, "stranger");
    assert!(web.hand_off(SUB, "x", Some(&stranger)).await.is_err());
    assert!(koined.posts.lock().unwrap().is_empty());

    web.hand_off(SUB, "out of quota", Some(&wt)).await.unwrap();
    let (path, body) = koined.last();
    assert_eq!(path, format!("subtasks/{SUB}/hand-off"));
    let bundle = &body["bundle"];
    assert_eq!(bundle["base"], base);
    assert_eq!(bundle["head"], head);
    assert_eq!(bundle["branch"], format!("koine/{TASK}/refunds"));

    // `api` has its own clone of the base and takes the work in.
    let api_repo = clone(&root, &shop, "api-shop");
    let koined_api = Arc::new(Koined::subtask(
        "main",
        true,
        "in_progress",
        Some(files.record(bundle)),
    ));
    let api = work(&api_repo, koined_api.clone(), files.clone(), "api", None).await;
    let got = api.receive(SUB).await.unwrap();
    let new_wt = PathBuf::from(got["worktree"].as_str().unwrap());
    assert_eq!(new_wt, root.join(format!("api-shop-{SUB}-api")));
    assert_eq!(git(&new_wt, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git(&new_wt, &["symbolic-ref", "--short", "HEAD"]),
        format!("koine/{TASK}/1-api")
    );
    assert!(new_wt.join("refunds.rs").exists());
    // Nothing of the bundle's ref is left, and a retry (say the note to
    // koined failed) finds the same worktree instead of failing.
    assert_eq!(git(&api_repo, &["for-each-ref", "refs/koine/"]), "");
    let again = api.receive(SUB).await.unwrap();
    assert_eq!(again["worktree"], got["worktree"]);
    // koined learns where the work goes on.
    let (path, body) = koined_api.last();
    assert_eq!(path, format!("subtasks/{SUB}/progress"));
    assert_eq!(body["workspace"]["head"], head);
    assert_eq!(body["workspace"]["branch"], format!("koine/{TASK}/1-api"));

    // Someone who neither owns it nor integrates the task gets nothing.
    let k = Arc::new(Koined::subtask(
        "main",
        false,
        "in_progress",
        Some(files.record(bundle)),
    ));
    let e = work(&api_repo, k, files.clone(), "api", None)
        .await
        .receive(SUB)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("goes to its owner"), "{e}");
}

#[tokio::test]
async fn a_bundle_that_is_not_what_koined_recorded_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let (shop, wt, base, head) = web_side(&root);
    let files = Arc::new(Files::default());
    let koined = Arc::new(Koined::subtask("main", true, "in_progress", None));
    let web = work(&shop, koined.clone(), files.clone(), "web", None).await;
    web.complete(SUB, "done", Some(&wt)).await.unwrap();
    let posted = koined.last().1["bundle"].clone();
    let key = posted["key"].as_str().unwrap().to_owned();
    let api_repo = clone(&root, &shop, "api-shop");
    let receive = |record: Value, dir: PathBuf| {
        let files = files.clone();
        async move {
            let k = Arc::new(Koined::subtask("main", true, "in_progress", Some(record)));
            work(&dir, k, files, "api", None).await.receive(SUB).await
        }
    };

    // Changed in storage: the digest koined keeps no longer matches.
    let record = files.record(&posted);
    files
        .kept
        .lock()
        .unwrap()
        .get_mut(&key)
        .unwrap()
        .0
        .push(b'x');
    let e = receive(record, api_repo.clone()).await.unwrap_err();
    assert!(e.to_string().contains("digest"), "{e}");
    files.kept.lock().unwrap().get_mut(&key).unwrap().0.pop();

    // A commit other than the one koined recorded.
    let mut wrong = files.record(&posted);
    wrong["head"] = json!(git(&shop, &["rev-parse", "main"]));
    let e = receive(wrong, api_repo.clone()).await.unwrap_err();
    assert!(e.to_string().contains(&head), "{e}");

    // Damaged objects with a digest to match (a forged record): git's
    // checks refuse them and no worktree appears.
    let mut bytes = files.kept.lock().unwrap()[&key].0.clone();
    let n = bytes.len();
    bytes[n - 30] ^= 0xff;
    let sha = hex::encode(sha2::Sha256::digest(&bytes));
    files
        .kept
        .lock()
        .unwrap()
        .insert(key.clone(), (bytes, sha.clone()));
    let mut forged = files.record(&posted);
    forged["sha256"] = json!(sha);
    let fresh = clone(&root, &shop, "fresh-shop");
    let e = receive(forged, fresh.clone()).await.unwrap_err();
    assert!(e.to_string().contains("take in"), "{e:#}");
    assert!(!root.join(format!("fresh-shop-{SUB}-api")).exists());
    let refs = git(&fresh, &["for-each-ref", "refs/koine/"]);
    assert_eq!(refs, "", "nothing of it is left");

    // Without the base commit there is no fetching: refused (decision 7).
    let unrelated = repo(&root, "unrelated");
    assert_ne!(git(&unrelated, &["rev-parse", "HEAD"]), base);
    let e = receive(files.record(&posted), unrelated).await.unwrap_err();
    assert!(e.to_string().contains("does not have"), "{e}");
}

#[tokio::test]
async fn the_integration_pushes_exactly_the_approved_commit() {
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let shop = repo(&root, "shop");
    let remote = root.join("remote.git");
    git(&root, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let branch = format!("koine/{TASK}/integration");
    git(&shop, &["checkout", "-q", "-b", &branch]);
    let approved = commit(&shop, "merged.rs", "merged\n");
    let koined = Arc::new(Koined::default());
    *koined.integration.lock().unwrap() = Some(json!({
        "task": TASK,
        "title": "Refunds",
        "subtask": "tk-0a1b2c3d-9",
        "repo": remote.to_str().unwrap(),
        "branch": branch,
    }));
    let push = |answer: OperatorAnswer, meanwhile: Meanwhile| {
        let koined = koined.clone();
        let shop = shop.clone();
        async move {
            let approver = Arc::new(Approver {
                answer,
                meanwhile: Mutex::new(meanwhile),
            });
            work(
                &shop,
                koined,
                Arc::new(Files::default()),
                "web",
                Some(approver),
            )
            .await
            .push(TASK)
            .await
        }
    };
    let on_remote = || {
        let out = Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };

    let e = push(OperatorAnswer::Denied(Some("not yet".into())), None)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("not yet"), "{e}");
    assert!(push(OperatorAnswer::None, None).await.is_err());
    assert_eq!(on_remote(), "", "nothing pushed");

    // The branch moves while the operator looks: nothing is pushed.
    let moving = shop.clone();
    let e = push(
        OperatorAnswer::Approved("a1".into()),
        Some(Box::new(move || {
            commit(&moving, "late.rs", "late\n");
        })),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("moved"), "{e}");
    assert_eq!(on_remote(), "");

    git(&shop, &["reset", "-q", "--hard", &approved]);

    // Local git config that would send the push elsewhere: refused before
    // the operator is asked, and nothing is pushed.
    let elsewhere = root.join("elsewhere.git");
    let rule = format!("url.{}.pushInsteadOf", elsewhere.display());
    git(&shop, &["config", &rule, remote.to_str().unwrap()]);
    let e = push(OperatorAnswer::Approved("a1".into()), None)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("rewrites"), "{e}");
    git(&shop, &["config", "--unset", &rule]);
    // A remote's name is not a URL.
    git(&shop, &["remote", "add", "shop", remote.to_str().unwrap()]);
    *koined
        .integration
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .get_mut("repo")
        .unwrap() = json!("shop");
    let e = push(OperatorAnswer::Approved("a1".into()), None)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("name of a remote"), "{e}");
    *koined
        .integration
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .get_mut("repo")
        .unwrap() = json!(remote.to_str().unwrap());
    assert_eq!(on_remote(), "");

    let done = push(OperatorAnswer::Approved("a2".into()), None)
        .await
        .unwrap();
    assert_eq!(done["pushed"], approved);
    assert_eq!(on_remote(), approved);
    let (path, body) = koined.last();
    assert_eq!(path, "subtasks/tk-0a1b2c3d-9/pushed");
    assert_eq!(body, json!({ "commit": approved, "approval": "a2" }));
}
