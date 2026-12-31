use super::*;
use crate::testing::{FakeBus, FakeTarget, card, inbound};

/// koined with the norms of some groups; `None` does not answer.
#[derive(Default)]
struct Koined {
    norms: Mutex<Option<Value>>,
    unsupported: bool,
    asked: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl TaskApi for Koined {
    async fn get(&self, path: &[&str]) -> Result<Value, TaskApiError> {
        assert_eq!(path, ["norms"]);
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.unsupported {
            return Err(TaskApiError::Unsupported);
        }
        let norms = self.norms.lock().unwrap().clone();
        norms.ok_or_else(|| TaskApiError::Failed("down".into()))
    }
    async fn post(&self, _: &[&str], _: Value) -> Result<Value, TaskApiError> {
        unreachable!()
    }
}

struct World {
    bus: Arc<FakeBus>,
    koined: Arc<Koined>,
    norms: MyNorms,
    lists: BTreeMap<&'static str, (u64, Vec<String>, bool)>,
}

impl World {
    fn new(koined: Koined) -> Self {
        let bus = Arc::new(FakeBus::new("me", vec![card("me")]));
        let koined = Arc::new(koined);
        Self {
            norms: MyNorms::new(bus.clone(), koined.clone()),
            bus,
            koined,
            lists: BTreeMap::new(),
        }
    }

    fn publish(&self) {
        let groups: Vec<Value> = self
            .lists
            .iter()
            .map(|(name, (version, _, member))| {
                let members = if *member { vec!["me"] } else { vec!["bob"] };
                json!({"name": name, "members": members, "norms": version})
            })
            .collect();
        *self.bus.groups.lock().unwrap() =
            serde_json::from_value(json!({ "groups": groups })).unwrap();
    }

    /// koined answers with what there is.
    fn answers(&self) {
        let groups: BTreeMap<_, _> = self
            .lists
            .iter()
            .map(|(name, (version, texts, _))| {
                let norms: Vec<Value> = texts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        json!({"id": format!("n-{i}"), "text": t,
                               "confirmed_at": format!("2026-12-{:02}T10:00:00Z", i + 1)})
                    })
                    .collect();
                (name, json!({"norms_version": version, "norms": norms}))
            })
            .collect();
        *self.koined.norms.lock().unwrap() = Some(json!({ "groups": groups }));
    }

    /// The user leaves `group` with these norms, and everybody hears.
    fn set(&mut self, group: &'static str, texts: &[&str]) {
        let entry = self.lists.entry(group).or_insert((0, Vec::new(), true));
        entry.0 += 1;
        entry.1 = texts.iter().map(|t| (*t).to_owned()).collect();
        self.publish();
        self.answers();
    }

    async fn starts(&self, room: usize) -> String {
        self.norms.load(Duration::from_millis(50)).await;
        self.norms.instructions(room)
    }

    fn asked(&self) -> usize {
        self.koined.asked.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn an_agent_starts_with_the_norms_and_hears_of_each_change_once() {
    let mut w = World::new(Koined::default());
    w.set("ops", &["Ask before a deploy", "Commits in English"]);
    let text = w.starts(2000).await;
    assert!(
        text.contains("\n`ops`:\n- Commits in English\n- Ask before a deploy"),
        "{text}"
    );
    assert!(text.contains("If the user now says otherwise, do that"));
    assert_eq!((w.norms.news().await, w.asked()), (None, 1), "nothing new");

    // The list replaces the one before, it is not added to it.
    w.set("ops", &["Ask before a deploy", "Tests first"]);
    let news = w.norms.news().await.unwrap();
    assert!(news.contains("they replace the ones before:\n- Ask before a deploy\n- Tests first"));
    assert!(!news.contains("English"), "{news}");
    assert_eq!(w.norms.news().await, None, "told once");

    // Saved and undone before the agent called: nothing to say.
    w.set("ops", &["Ask before a deploy", "Tests first", "Oops"]);
    w.set("ops", &["Ask before a deploy", "Tests first"]);
    assert_eq!(w.norms.news().await, None);
    // Saved, told and undone: told again, without it.
    w.set("ops", &["Ask before a deploy", "Tests first", "Oops"]);
    assert!(w.norms.news().await.unwrap().contains("Oops"));
    w.set("ops", &["Ask before a deploy", "Tests first"]);
    let news = w.norms.news().await.unwrap();
    assert!(news.contains("replace") && !news.contains("Oops"), "{news}");

    w.set("ops", &[]);
    let news = w.norms.news().await.unwrap();
    assert!(news.contains("removed the norms of `ops`"), "{news}");
}

#[tokio::test]
async fn an_agent_out_of_a_group_is_told_its_norms_no_longer_apply_and_no_more() {
    let mut w = World::new(Koined::default());
    w.set("ops", &["Tests first"]);
    w.set("web", &["Small commits"]);
    w.starts(2000).await;
    w.lists.get_mut("ops").unwrap().2 = false;
    w.publish();
    let news = w.norms.news().await.unwrap();
    assert_eq!(news, "[koine] The norms of `ops` no longer apply to you.");
    w.set("ops", &["Something else"]);
    assert_eq!(w.norms.news().await, None);
    assert_eq!(w.norms.pointer().await, None);
    // Back in it.
    w.lists.get_mut("ops").unwrap().2 = true;
    w.publish();
    assert!(w.norms.news().await.unwrap().contains("Something else"));
}

#[tokio::test]
async fn without_koined_at_the_start_the_agent_knows_and_gets_them_later() {
    let mut w = World::new(Koined::default());
    w.set("ops", &["Tests first"]);
    *w.koined.norms.lock().unwrap() = None;
    let text = w.starts(2000).await;
    assert_eq!(text, NONE_FIT);
    // Still down: no wait at each answer.
    assert_eq!(w.norms.news().await, None);
    assert_eq!(w.norms.news().await, None);
    assert_eq!(w.asked(), 1);
    assert!(w.norms.pointer().await.unwrap().contains("`ops`"));
    w.answers();
    w.norms.state().failed = None; // A minute goes by.
    let news = w.norms.news().await.unwrap();
    assert!(news.contains("set by the user") && news.contains("- Tests first"));
    assert_eq!(
        (w.norms.news().await, w.norms.pointer().await),
        (None, None)
    );
}

#[tokio::test]
async fn what_does_not_fit_comes_whole_with_the_first_answer() {
    let mut w = World::new(Koined::default());
    let long: Vec<String> = (0..6).map(|i| format!("{i}{}", "ñ".repeat(119))).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    w.set("ops", &long);
    w.set("web", &["Small commits"]);
    for room in (0..1200).step_by(13) {
        let text = w.starts(room).await;
        assert!(units(&text) <= room, "{room}: {}", units(&text));
        let whole = long.iter().filter(|n| text.contains(**n)).count();
        let begun = text.matches("ñññ\n").count() + usize::from(text.ends_with("ñ"));
        assert_eq!(whole, begun, "a norm is never cut: {text}");
        if whole < 6 && text.contains("Norms the user set") {
            assert!(text.contains(&format!("{} of `ops`", 6 - whole)), "{text}");
        }
        let news = w.norms.news().await.unwrap_or_default();
        for (norm, group) in long
            .iter()
            .map(|n| (*n, "ops"))
            .chain([("Small commits", "web")])
        {
            assert!(
                text.contains(norm) || news.contains(norm),
                "{room}: {group} lost {norm}"
            );
        }
        if whole < 6 {
            assert!(long.iter().all(|n| news.contains(*n)), "whole: {news}");
        }
        assert_eq!(w.norms.news().await, None);
    }
    // The last confirmed goes first, and every group has its turn.
    let text = w.starts(500).await;
    assert!(
        text.contains(long[5]) && text.contains("Small commits"),
        "{text}"
    );
}

#[tokio::test]
async fn an_older_koined_has_none() {
    let koined = Koined {
        unsupported: true,
        ..Koined::default()
    };
    let mut w = World::new(koined);
    w.lists.insert("ops", (0, Vec::new(), true));
    w.publish();
    assert_eq!(w.starts(2000).await, "");
    assert!(!w.norms.supported());
    assert!(w.norms.all().await.is_empty());
    assert_eq!(
        (w.norms.news().await, w.norms.pointer().await),
        (None, None)
    );
}

#[tokio::test]
async fn reading_the_groups_is_being_told() {
    let mut w = World::new(Koined::default());
    w.set("ops", &["Tests first"]);
    w.starts(2000).await;
    w.set("ops", &["Tests last"]);
    let all = w.norms.all().await;
    assert_eq!(all["ops"]["norms"][0]["text"], "Tests last");
    assert_eq!(all["ops"]["norms_version"], 2);
    assert_eq!(w.norms.news().await, None);
}

#[tokio::test]
async fn a_pushed_message_points_to_the_norms_and_never_has_them() {
    let mut w = World::new(Koined::default());
    w.set("ops", &["Tests first"]);
    w.starts(2000).await;
    let target = Arc::new(FakeTarget::push(Vec::new()));
    let inbox = crate::app::inbox::Inbox::new(target.clone(), None, Some("s1".into()));
    let (bus, koined) = (w.bus.clone(), w.koined.clone());
    let norms = Arc::new(MyNorms::new(bus, koined));
    norms.load(Duration::from_millis(50)).await;
    norms.instructions(2000);
    inbox.set_norms(norms.clone());
    inbox.receive(inbound("m1", "bob", None)).await;
    w.set("ops", &["Tests last"]);
    inbox.receive(inbound("m2", "bob", None)).await;
    assert!(norms.news().await.is_some());
    inbox.receive(inbound("m3", "bob", None)).await;
    let notes: Vec<Option<String>> = target.pushed().into_iter().map(|m| m.note).collect();
    let [None, Some(note), None] = notes.as_slice() else {
        panic!("{notes:?}");
    };
    assert!(note.contains("`ops`") && note.contains("list_groups"));
    assert!(!note.contains("Tests"), "{note}");
}
