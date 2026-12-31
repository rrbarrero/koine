// "Open again" in the panel with a real launcher: the dev stack's koined
// (make dev-up), a launcher of this tree in tmux with a pretend
// Antigravity, and headless Chrome at phone size on the stack's own panel.
// From Chats: Agents, then the row; Close it closes what that tap opened;
// a second tap opens the session's terminal.
//
//   make dev-up && cargo build -p koine && node scripts/panel-week/live.mjs [--out DIR]
//
// Needs tmux and python3. Everything it starts goes with it.
import { createHmac } from "node:crypto";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, chmodSync, realpathSync } from "node:fs";
import { spawn, execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import https from "node:https";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const args = process.argv.slice(2);
const OUT = args.includes("--out") ? args[args.indexOf("--out") + 1] : mkdtempSync(`${tmpdir()}/panel-live-`);
mkdirSync(OUT, { recursive: true });
const PORT = process.env.KOINE_E2E_PORT || "18443";
const API = `https://localhost:${PORT}`;
const CA = readFileSync(`${ROOT}deploy/.dev-certs/ca.pem`);
const KOINE = `${process.env.CARGO_TARGET_DIR || `${ROOT}target`}/debug/koine`;
const sleep = (ms) => new Promise((z) => setTimeout(z, ms));
const children = [];
let home;
const cleanup = () => {
  for (const c of children) try { c.kill(); } catch {}
  if (home) try { execFileSync("tmux", ["kill-server"], { env: { ...process.env, TMUX_TMPDIR: `${home}/tmux` }, stdio: "ignore" }); } catch {}
};
process.on("exit", cleanup);

function totp() {
  const a = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"; let bits = "";
  for (const ch of "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP") bits += a.indexOf(ch).toString(2).padStart(5, "0");
  const msg = Buffer.alloc(8); msg.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const h = createHmac("sha1", Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)))).update(msg).digest(); const o = h[19] & 15;
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, "0");
}
// The API from here, for the set-up.
let cookie = "", csrf = "";
function call(method, path, body) {
  return new Promise((ok, no) => {
    const q = https.request(`${API}${path}`, { method, ca: CA, headers: { "content-type": "application/json", cookie, "x-koine-csrf": csrf } }, (r) => {
      let d = ""; r.on("data", (c) => { d += c; });
      r.on("end", () => { const sc = r.headers["set-cookie"]; if (sc) cookie = sc[0].split(";")[0]; let v = null; try { v = JSON.parse(d); } catch {} ok({ status: r.statusCode, body: v }); });
    });
    q.on("error", no); if (body !== undefined) q.write(JSON.stringify(body)); q.end();
  });
}
for (let i = 0; ; i++) {
  const t = (await call("POST", "/api/v1/auth/login", { username: "admin", password: "dev-admin-password" })).body;
  const r = await call("POST", "/api/v1/auth/totp", { ticket: t.ticket, code: totp() });
  if (r.status === 200) { csrf = r.body.csrf; break; }
  if (i === 2) throw new Error(`cannot sign in: ${r.status}`);
  await sleep(31000 - (Date.now() % 30000));
}

// A host of its own: home, tmux, a pretend Antigravity, a launcher.
home = realpathSync(mkdtempSync(`${tmpdir()}/panel-live-host-`));
for (const d of ["home/.gemini/antigravity-cli", "bin", "tmux", "state", "projects/shop/.do"]) mkdirSync(`${home}/${d}`, { recursive: true });
chmodSync(`${home}/tmux`, 0o700);
execFileSync("git", ["init", "-q", `${home}/projects/shop`]);
const python = execFileSync("python3", ["-c", "import sys; print(sys.executable)"]).toString().trim();
writeFileSync(`${home}/bin/agy`, `#!${python}\n${readFileSync(`${ROOT}crates/koine-e2e/tests/common/pretend_agy.py`)}`);
chmodSync(`${home}/bin/agy`, 0o755);
writeFileSync(`${home}/home/.gemini/antigravity-cli/settings.json`, JSON.stringify({ permissions: { allow: ["command(touch)"] } }));
const env = { ...process.env, HOME: `${home}/home`, PATH: `${home}/bin:${KOINE.replace(/\/koine$/, "")}:${process.env.PATH}`,
  KOINE_CONFIG_DIR: `${home}/config`, KOINE_STATE_DIR: `${home}/state`, KOINE_NO_QUOTA: "true", LC_ALL: "C", TMUX_TMPDIR: `${home}/tmux` };
delete env.TMUX; delete env.TMUX_PANE;
const ns = `e2e-${Math.random().toString(16).slice(2, 10)}`;
await call("POST", "/api/v1/admin/namespaces", { name: ns });
const invite = (await call("POST", "/api/v1/admin/invites", { namespace: ns })).body;
execFileSync(KOINE, ["init", "--name", "host", "--url", API, "--ca-cert", `${ROOT}deploy/.dev-certs/ca.pem`], { env: { ...env, KOINE_INVITE_TOKEN: invite.token }, stdio: "ignore" });
execFileSync(KOINE, ["configure", "--target", "antigravity", "--approvals-hook"], { env, stdio: "ignore" });
children.push(spawn(KOINE, ["launcher", "--terminal", "control", "--refresh-secs", "5", "--root", `${home}/projects`], { env, stdio: "ignore" }));
const project = `${home}/projects/shop`;
let launcher;
for (let i = 0; i < 80 && !launcher; i++) {
  const all = (await call("GET", "/api/v1/admin/launchers")).body || [];
  launcher = all.find((l) => (l.projects || []).includes(project))?.id;
  if (!launcher) await sleep(500);
}
if (!launcher) throw new Error("the launcher did not come");
// One opening before, so that the row exists; then closed.
const sessions = async () => ((await call("GET", "/api/v1/admin/launchers")).body || []).find((l) => l.id === launcher)?.sessions || [];
await call("POST", `/api/v1/admin/launchers/${encodeURIComponent(launcher)}/sessions`, { client: "antigravity", project });
for (let i = 0; i < 60 && !(await sessions()).length; i++) await sleep(500);
await sleep(8000); // its agent connects, so the row learns its name
for (const s of await sessions()) await call("DELETE", `/api/v1/admin/launchers/${encodeURIComponent(launcher)}/sessions/${encodeURIComponent(s.name)}`);
for (let i = 0; i < 60 && (await sessions()).length; i++) await sleep(500);
// Other runs leave rows in this stack: taken off, and this one pinned.
for (const other of ((await call("GET", "/api/v1/admin/launchers/frequent")).body?.spots || []).filter((x) => x.launcher !== launcher)) {
  await call("PUT", "/api/v1/admin/launchers/frequent", { launcher: other.launcher, client: other.client, project: other.project, hidden: true });
}
await call("PUT", "/api/v1/admin/launchers/frequent", { launcher, client: "antigravity", project, pinned: true });

// The panel, as Roberto's phone.
const chromePath = process.env.CHROME || (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "google-chrome");
const chrome = spawn(chromePath, ["--headless=new", "--remote-debugging-port=0", "--ignore-certificate-errors", `--user-data-dir=${mkdtempSync(`${tmpdir()}/panel-live-chrome-`)}`, "--no-first-run", "--disable-gpu", "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
children.push(chrome);
const wsUrl = await new Promise((ok) => { let b = ""; chrome.stderr.on("data", (d) => { b += d; const m = b.match(/ws:\/\/\S+/); if (m) ok(m[0]); }); });
const target = await (await fetch(`http://${new URL(wsUrl).host}/json/new?about:blank`, { method: "PUT" })).json();
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((ok) => { ws.onopen = ok; });
let k = 0; const wait = new Map(); const errors = [];
ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id) { wait.get(m.id)(m); wait.delete(m.id); } else if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text); };
const cdp = (method, params = {}) => new Promise((ok) => { wait.set(++k, ok); ws.send(JSON.stringify({ id: k, method, params })); });
const js = async (expression) => { const r = (await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true })).result; if (r.exceptionDetails) throw new Error(`${expression.slice(0, 80)}: ${r.exceptionDetails.exception?.description}`); return r.result.value; };
const until = async (c, ms = 15000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await js(c)) return; await sleep(100); } throw new Error(`never: ${c}`); };
const shot = async (name) => { await sleep(300); writeFileSync(`${OUT}/${name}.png`, Buffer.from((await cdp("Page.captureScreenshot", { format: "png" })).result.data, "base64")); };
let taps = 0;
const tap = async (sel) => { taps++; const b = await js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`); await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [b] }); await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }); await sleep(80); };
await cdp("Runtime.enable");
await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
await cdp("Emulation.setTouchEmulationEnabled", { enabled: true });
await cdp("Page.navigate", { url: `${API}/` });
await until(`document.readyState === "complete"`);
for (let i = 0; ; i++) {
  const status = await js(`(async () => { const r = await (await fetch("/api/v1/auth/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ username: "admin", password: "dev-admin-password" }) })).json();
    return (await fetch("/api/v1/auth/totp", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ticket: r.ticket, code: "${totp()}" }) })).status; })()`);
  if (status === 200) break;
  if (i === 2) throw new Error(`the panel cannot sign in: ${status}`);
  await sleep(31000 - (Date.now() % 30000));
}
await cdp("Page.navigate", { url: `${API}/` });
await until(`typeof state !== "undefined" && !!document.querySelector('[data-view="agents"]')`);
await sleep(1500);
// Every notice shown, to see that no launcher reply is announced.
await js(`window.__notices = []; new MutationObserver(() => { const f = document.querySelector("#flash"); if (!f.hidden) window.__notices.push(f.innerText); }).observe(document.querySelector("#flash"), { childList: true, subtree: true, attributes: true })`);
const report = {};
const row = `#frequent-list [data-spot^="${launcher} antigravity "] .session-open`;

// From Chats: Agents, then the row.
await tap(`[data-view="chats"]`); taps = 0;
await tap(`[data-view="agents"]`);
await until(`!!document.querySelector("#frequent-list .session-row")`);
// Rows other runs left in this stack may push it under "N more".
if (!(await js(`!!document.querySelector(${JSON.stringify(row)})`)) && (await js(`!!document.querySelector(".frequent-more")`))) await tap(".frequent-more");
await until(`!!document.querySelector(${JSON.stringify(row)})`);
report.row = await js(`document.querySelector(${JSON.stringify(row)}).innerText.replace(/\\\\n+/g, " | ")`);
await shot("live-1-agents");
await tap(row);
await until(`!document.querySelector("#flash").hidden`, 20000);
report.first_notice = await js(`document.querySelector("#flash").innerText`); console.log("first notice:", report.first_notice); await shot("live-2a-first-notice");
// koined limits how many sessions an administrator opens in a short time.
if (report.first_notice.includes("too many")) { await sleep(30000); await tap(row); }
await until(`document.querySelector("#flash")?.innerText.includes("Close it")`, 20000);
report.notice = await js(`document.querySelector("#flash").innerText`);
report.row_while_opening = await js(`document.querySelector(${JSON.stringify(row)}).disabled`);
report.taps_to_open = taps;
await shot("live-2-opening");
// Close it: the one that tap opened goes.
await js(`[...document.querySelectorAll("#flash button")].find((b) => b.textContent === "Close it").click()`);
// It closes once the launcher lists what that tap opened.
let appeared = false;
for (let i = 0; i < 80; i++) {
  const open = (await sessions()).length;
  if (open) appeared = true;
  if (appeared && !open) break;
  await sleep(500);
}
report.close_it_saw_it_open = appeared;
await sleep(500);
report.after_close = await js(`document.querySelector("#flash").hidden ? "" : document.querySelector("#flash").innerText`);
report.sessions_after_close = (await sessions()).length;
// Open it for good, then a tap opens its terminal.
await sleep(1500);
await tap(row);
for (let i = 0; i < 60 && !(await sessions()).length; i++) await sleep(500);
await js(`loadLaunchers()`);
await until(`document.querySelector(${JSON.stringify(row)})?.innerText.includes("open")`, 20000);
await shot("live-3-open");
taps = 0;
await tap(row);
await until(`document.querySelector("#terminal-dialog")?.open && location.hash.startsWith("#/terminal/")`);
report.taps_to_terminal = taps;
report.terminal_hash = await js(`location.hash`);
await shot("live-4-terminal");
report.notices = [...new Set(await js(`window.__notices`))];
report.launcher_announced = report.notices.some((n) => n.startsWith("New message from"));
report.row_line_open = await js(`document.querySelector(${JSON.stringify(row)}).innerText.replace(/\\n+/g, " | ")`);
report.page_errors = errors;
writeFileSync(`${OUT}/live.json`, JSON.stringify(report, null, 1));
console.log(JSON.stringify(report, null, 1));
console.log(`screenshots: ${OUT}`);
const ok = report.sessions_after_close === 0 && report.taps_to_open === 2 && report.taps_to_terminal === 1 && !report.launcher_announced && !errors.length;
process.exit(ok ? 0 : 1);
