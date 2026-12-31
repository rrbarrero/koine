# Seeds a koined database with a week as it really is: ~1,500 requests of
# 8 agents, bluff several hundred, long and repeated commands, some nobody
# answered, a few waiting now. Usage: seed.py DB [--clear-days-ago N]
import json, random, sqlite3, sys, uuid
from datetime import datetime, timedelta, timezone

random.seed(7)
db = sys.argv[1]
clear_ago = float(sys.argv[3]) if len(sys.argv) > 3 and sys.argv[2] == "--clear-days-ago" else None
now = datetime.now(timezone.utc)
c = sqlite3.connect(db)
c.execute("INSERT OR IGNORE INTO namespaces (name, description, created_at) VALUES ('team', '', ?)", (now.isoformat(),))
AGENTS = {  # id: (client, host, cwd, share, managed_since_hours or None)
    "bluff": ("antigravity", "thinkpad", "/srv/work/bluff", 500, 10),
    "lamp": ("antigravity", "ser5", "/srv/work/koine", 250, None),
    "isle": ("codex", "station", "/srv/work/devel/rust/koine", 200, None),
    "prism": ("opencode", "thinkpad", "/srv/work/koine-wt-proposals", 150, None),
    "reef": ("codex", "station", "/srv/work/devel/rust/koine", 150, None),
    "clay": ("antigravity", "thinkpad", "/srv/work/clay", 100, None),
    "mesa": ("codex", "station", "/srv/work/devel/web/mesa", 80, None),
    "dune": ("opencode", "ser5", "/srv/work/dune", 70, None),
}
for a in AGENTS:
    c.execute("INSERT OR IGNORE INTO agents (id, namespace, agent_id, token_id, token_hash, created_at, enabled) VALUES (?, 'team', ?, ?, 'h', ?, 1)",
              (f"team:{a}", a, f"t-{a}", now.isoformat()))
LONG_TAIL = " ".join(f"the_test_number_{i}_with_a_long_descriptive_name" for i in range(30))
POOL = {
    "bluff": ["npm run build", "npm test -- --watch=false", "git status", "git diff --stat", "ls -la src/components",
              "cat package.json", "npx prettier --check src", "rg -n 'useEffect' src", "npm run lint -- --fix",
              "curl -s http://localhost:5173/health", "docker compose logs --tail 100 web",
              "cat > src/config/local.ts <<'EOF'\nexport const API = 'http://localhost:8080';\nexport const TOKEN = '[hidden]';\nEOF",
              "find . -name '*.test.ts' | xargs wc -l | sort -n | tail -20",
              "npx playwright test --project=chromium " + LONG_TAIL],
    "lamp": ["docker logs --tail 200 koine-koined-1", "docker compose ps --format json", "df -h /var/lib/docker",
             "journalctl -u koined --since today | grep -i error | tail -50", "docker stats --no-stream koine-koined-1",
             "docker exec koine-koined-1 sqlite3 /data/koined.db 'select count(*) from confirmations'"],
    "isle": ["cargo test -q -p koine --lib update -- --test-threads=4", "cargo fmt -p koine", "git diff --stat HEAD~2",
             "rg -n 'fn refresh_hooks' crates/", "cargo clippy -q -p koine --all-targets -- -D warnings",
             "cargo test --locked -p koine-e2e --test e2e -- --ignored --test-threads=1 " + LONG_TAIL],
    "prism": ["make test-e2e", "git fetch origin release/v0.33.1", "cargo build --release -p koined --target aarch64-unknown-linux-musl",
              "cd /srv/work/koine-wt-proposals && cargo clippy --all-targets -- -D warnings"],
    "reef": ["gh run list --limit 5", "git log --oneline release/v0.33.1..HEAD", "make check-css", "make check-public",
             "git bundle create /tmp/next.bundle next/v0.34.0"],
    "clay": ["systemctl --user status koine-launcher", "journalctl --user -u koine-launcher -n 50 --no-pager", "koine status",
             "python3 deploy/scripts/deploy-release.py --check 0.33.2"],
    "mesa": ["pnpm install", "pnpm test", "git pull --rebase", "pnpm exec tsc --noEmit"],
    "dune": ["go test ./...", "go vet ./...", "git status", "make lint"],
}
TOOL = {"antigravity": "run_command", "codex": "Bash", "opencode": "bash"}
rows = []
for a, (client, host, cwd, share, managed_h) in AGENTS.items():
    pool = POOL[a]
    weights = [1 / (i + 1) ** 1.1 for i in range(len(pool))]
    for _ in range(share):
        # Work hours weigh more; bluff also runs at night.
        while True:
            at = now - timedelta(seconds=random.uniform(60, 7 * 86400))
            h = at.astimezone().hour
            if 8 <= h <= 23 or (a == "bluff" and random.random() < 0.6) or random.random() < 0.15:
                break
        cmd = random.choices(pool, weights)[0]
        managed = managed_h is None or at > now - timedelta(hours=managed_h)
        r = random.random()
        doc = {"id": f"cf-{uuid.uuid4().hex}", "agent": f"team:{a}", "at": at.isoformat(), "client": client, "host": host,
               "cwd": cwd, "tool": TOOL[client], "command": cmd, "group": " ".join(cmd.split()[:2]),
               "forms": (["several_lines", "embedded_text", "redirected"] if "\n" in cmd else ["piped"] if "|" in cmd else []),
               "risky": False, "why": random.choice(["no_rule", "no_rule", "client_settings", "broken_by_form"])}
        if not managed:
            doc.update(outcome="in_client", left="not_managed")
        elif r < 0.62:
            doc.update(outcome="approved", decided_by="admin", ended_at=(at + timedelta(seconds=random.randint(2, 40))).isoformat(),
                       expires_at=(at + timedelta(minutes=5)).isoformat())
        elif r < 0.67:
            doc.update(outcome="denied", decided_by="admin", ended_at=(at + timedelta(seconds=random.randint(5, 60))).isoformat(),
                       expires_at=(at + timedelta(minutes=5)).isoformat())
        elif r < 0.85:
            # Managed: stayed in its client for another reason.
            doc.update(outcome="in_client", left=random.choice(["not_reviewed", "too_long", "unavailable"]))
        else:
            # Nobody answered: still recorded as waiting, its time over.
            doc.update(outcome="waiting", expires_at=(at + timedelta(minutes=5)).isoformat(), not_run=random.random() < 0.5)
        rows.append(doc)
# Three waiting right now.
for a, cmd in [("bluff", "rm -rf node_modules && npm ci"), ("isle", "git push origin feat/update-and-check"), ("lamp", "docker compose up -d --no-deps koined")]:
    client, host, cwd = AGENTS[a][:3]
    at = now - timedelta(seconds=random.randint(10, 90))
    rows.append({"id": f"cf-{uuid.uuid4().hex}", "agent": f"team:{a}", "at": at.isoformat(), "client": client, "host": host, "cwd": cwd,
                 "tool": TOOL[client], "command": cmd, "group": " ".join(cmd.split()[:2]), "forms": [], "risky": False, "why": "no_rule",
                 "outcome": "waiting", "expires_at": (now + timedelta(minutes=4)).isoformat()})
rows.sort(key=lambda d: d["at"])
for d in rows:
    c.execute("INSERT INTO confirmations (id, agent, at, not_managed, doc) VALUES (?, ?, ?, ?, ?)",
              (d["id"], d["agent"], d["at"], d.get("left") == "not_managed", json.dumps(d)))
# Sessions opened from the panel over three weeks, and the agents seen in
# them. No broker runs here, so their launchers show as not connected.
OPENED = [  # launcher, host, client, project, times, agent with alias
    ("team:station-launcher", "station", "codex", "/srv/work/devel/rust/koine", 24, "isle"),
    ("team:thinkpad-launcher", "thinkpad", "antigravity", "/srv/work/bluff", 15, "bluff"),
    ("team:ser5-launcher", "ser5", "antigravity", "/srv/work/koine", 9, "lamp"),
    ("team:thinkpad-launcher", "thinkpad", "opencode", "/srv/work/koine-wt-proposals", 6, "prism"),
    ("team:station-launcher", "station", "codex", "/srv/work/devel/web/mesa", 4, None),
    ("team:station-launcher", "station", "codex", "/srv/work/devel/rust/koine-wt-old", 2, None),
]
try:
    for launcher, host, client, project, times, agent in OPENED:
        for _ in range(times):
            at = now - timedelta(seconds=random.uniform(3600, 21 * 86400))
            c.execute("INSERT INTO session_launches (launcher, host, client, project, at) VALUES (?, ?, ?, ?, ?)",
                      (launcher, host, client, project, at.isoformat()))
        if agent:
            c.execute("INSERT INTO session_spots (launcher, client, project, agent, alias) VALUES (?, ?, ?, ?, ?)",
                      (launcher, client, project, f"team:{agent}", agent))
except sqlite3.OperationalError:
    pass  # a koined without them
if clear_ago is not None:
    cut = now - timedelta(days=clear_ago)
    mark = c.execute("SELECT MAX(rowid) FROM confirmations WHERE at <= ?", (cut.isoformat(),)).fetchone()[0]
    clear = {"id": "cc-seeded", "at": cut.isoformat(), "by": "admin", "painted": cut.isoformat(), "mark": mark}
    c.execute("INSERT INTO confirmation_clears (id, at, doc) VALUES (?, ?, ?)", (clear["id"], clear["at"], json.dumps(clear)))
c.commit()
print(len(rows), "requests;", sum(1 for d in rows if d["outcome"] == "waiting" and d["expires_at"] < now.isoformat()), "unanswered;",
      sum(1 for d in rows if d["outcome"] == "waiting" and d["expires_at"] > now.isoformat()), "waiting")
