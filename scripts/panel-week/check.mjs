// The panel's Requests screen against a real koined with a week in it
// (start.sh), at phone size, in headless Chrome. It serves this tree's
// panel from disk in front of koined, so a panel change needs no rebuild,
// and fails if any call the panel makes gets a 4xx or 5xx.
//
//   node scripts/panel-week/check.mjs [--day-after] [--out DIR] [--db DIR/koined.db]
//
// With --db, a minute after Clear three new requests arrive (one of them a
// command just cleared), written straight into the database.
//
// CHROME picks the browser. Screenshots and the calls go to --out
// (default: a temporary folder). Data is invented.
import http from "node:http";
import { createHmac } from "node:crypto";
import { readFileSync, writeFileSync, mkdtempSync, mkdirSync } from "node:fs";
import { spawn } from "node:child_process";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const args = process.argv.slice(2);
const dayAfter = args.includes("--day-after");
const DB = args.includes("--db") ? args[args.indexOf("--db") + 1] : null;
const OUT = args.includes("--out") ? args[args.indexOf("--out") + 1] : mkdtempSync(`${tmpdir()}/panel-week-`);
mkdirSync(OUT, { recursive: true });
const WEB = fileURLToPath(new URL("../../crates/koined/web/", import.meta.url));
const KOINED = 18180, PORT = 18190;
const sleep = (ms) => new Promise((z) => setTimeout(z, ms));

const files = { "/": ["index.html", "text/html"], "/app.js": ["app.js", "text/javascript"], "/app.css": ["app.css", "text/css"] };
const proxy = http.createServer((q, r) => {
  const path = q.url.split("?")[0];
  if (files[path]) { r.writeHead(200, { "content-type": files[path][1] }); return r.end(readFileSync(WEB + files[path][0])); }
  const p = http.request({ host: "127.0.0.1", port: KOINED, path: q.url, method: q.method, headers: q.headers }, (s) => { r.writeHead(s.statusCode, s.headers); s.pipe(r); });
  p.on("error", () => { r.writeHead(502); r.end(); });
  q.pipe(p);
});
await new Promise((ok) => proxy.listen(PORT, "127.0.0.1", ok));

const chromePath = process.env.CHROME || (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "google-chrome");
const chrome = spawn(chromePath, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${mkdtempSync(`${tmpdir()}/panel-week-chrome-`)}`, "--no-first-run", "--disable-gpu", "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
const wsUrl = await new Promise((ok) => { let b = ""; chrome.stderr.on("data", (d) => { b += d; const m = b.match(/ws:\/\/\S+/); if (m) ok(m[0]); }); });
const target = await (await fetch(`http://${new URL(wsUrl).host}/json/new?about:blank`, { method: "PUT" })).json();
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((ok) => { ws.onopen = ok; });
let k = 0; const wait = new Map(); const errors = [];
// Every call the panel makes, with its status.
const methods = new Map(); const calls = [];
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id) { wait.get(m.id)(m); wait.delete(m.id); return; }
  if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
  if (m.method === "Network.requestWillBeSent") methods.set(m.params.requestId, m.params.request.method);
  if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/")) calls.push([methods.get(m.params.requestId) || "GET", m.params.response.url, m.params.response.status]);
};
process.on("exit", () => { try { chrome.kill(); } catch {} });
const cdp = (method, params = {}) => new Promise((ok) => { wait.set(++k, ok); ws.send(JSON.stringify({ id: k, method, params })); });
const js = async (expression) => { const r = (await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true })).result; if (r.exceptionDetails) throw new Error(`${expression.slice(0, 80)}: ${r.exceptionDetails.exception?.description}`); return r.result.value; };
const until = async (c, ms = 10000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await js(c)) return; await sleep(40); } throw new Error(`never: ${c}`); };
const shot = async (name) => { await sleep(300); writeFileSync(`${OUT}/${name}.png`, Buffer.from((await cdp("Page.captureScreenshot", { format: "png" })).result.data, "base64")); };
const tap = async (sel) => { const b = await js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`); await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [b] }); await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }); await sleep(80); };
const press = (text) => js(`[...document.querySelectorAll("#view-confirmations button")].find((b) => b.textContent === ${JSON.stringify(text)} && b.checkVisibility()).click()`);

await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
await cdp("Emulation.setTouchEmulationEnabled", { enabled: true });
await cdp("Runtime.enable");
await cdp("Network.enable");
await cdp("Page.navigate", { url: `http://localhost:${PORT}/` });
await until(`document.readyState === "complete"`);

function totp() {
  const a = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"; let bits = "";
  for (const ch of "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP") bits += a.indexOf(ch).toString(2).padStart(5, "0");
  const msg = Buffer.alloc(8); msg.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const h = createHmac("sha1", Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)))).update(msg).digest(); const o = h[19] & 15;
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, "0");
}
for (let i = 0; ; i++) {
  const status = await js(`(async () => { const r = await (await fetch("/api/v1/auth/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ username: "admin", password: "week-admin-password" }) })).json();
    return (await fetch("/api/v1/auth/totp", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ticket: r.ticket, code: "${totp()}" }) })).status; })()`);
  if (status === 200) break;
  if (i === 2) throw new Error(`cannot sign in: ${status}`);
  await sleep(31000 - (Date.now() % 30000)); // each code works once
}
await cdp("Page.navigate", { url: `http://localhost:${PORT}/` });
await until(`typeof state !== "undefined" && !!document.querySelector('[data-view="confirmations"]')`);
await sleep(1500);

const facts = () => js(`(() => {
  const rows = [...document.querySelectorAll("#confirm-list .confirm-row")], vh = innerHeight;
  const top = (e) => e.getBoundingClientRect().top + scrollY;
  const unanswered = rows.find((r) => r.classList.contains("confirm-unanswered"));
  return { rows: rows.length, screens: +(document.documentElement.scrollHeight / vh).toFixed(1),
    whole_on_first_screen: rows.filter((r) => { const b = r.getBoundingClientRect(); return b.top >= 0 && b.bottom <= vh; }).length,
    first_unanswered_at_screen: unanswered ? +(top(unanswered) / vh).toFixed(1) : null,
    notice: document.querySelector("#view-confirmations .unseen")?.innerText.replace(/\\n+/g, " | ") ?? null,
    first_rows: rows.slice(0, 3).map((r) => r.innerText.split("\\n").slice(0, 3).join(" / ").slice(0, 100)),
    empty: document.querySelector("#confirm-none").hidden ? null : document.querySelector("#confirm-none").innerText };
})()`);
const loaded = async (window) => {
  const t0 = Date.now();
  await js(`confirmAll = null; document.querySelector("#confirm-window").value = "${window}"; loadConfirmations()`);
  await until(`!!confirmAll`);
  await sleep(200);
  return Date.now() - t0;
};
const report = {};
const t0 = Date.now();
await tap(`[data-view="confirmations"]`);
await until(`document.querySelectorAll("#confirm-list .confirm-row").length > 0 || !document.querySelector("#confirm-none").hidden`, 20000);
report.open_ms = Date.now() - t0;
report.today = await facts();
report.unseen_api = await js(`fetch("/api/v1/admin/confirmations/unseen").then((r) => r.json())`);
report.unseen_state = await js(`state.unseen.size`);
await shot(`${dayAfter ? "day-after" : "fresh"}-1-today`);
report.week_ms = await loaded("7");
report.week = await facts();
await shot(`${dayAfter ? "day-after" : "fresh"}-2-week`);
report.today_ms = await loaded("1");
// The notice's buttons, where there is a notice.
if (await js(`!!document.querySelector("#view-confirmations .unseen")`)) {
  await js(`[...document.querySelectorAll("#view-confirmations .unseen button")].find((b) => b.textContent.startsWith("Send them")).click()`);
  await until(`document.querySelector("#confirm-dialog").open`);
  report.send_them_asks = await js(`document.querySelector("#confirm-text").textContent`);
  await js(`document.querySelector("#confirm-dialog").close()`);
  await js(`[...document.querySelectorAll("#view-confirmations .unseen button")].find((b) => b.textContent === "Look at them").click()`);
  await sleep(1200);
  report.look_at_them = await js(`document.querySelector("#confirm-agent").value`);
  await js(`document.querySelector("#confirm-agent").value = ""`);
  await loaded("1");
}

if (!dayAfter) {
  await press("Clear");
  await until(`document.querySelector("#flash")?.innerText.includes("Undo")`);
  await sleep(800);
  report.just_cleared = await facts();
  await shot("fresh-3-cleared");
  await js(`[...document.querySelectorAll("#flash button")].find((b) => b.textContent === "Undo").click()`);
  await sleep(1200);
  report.undone_rows = (await facts()).rows;
  await press("Clear");
  await sleep(1200);
  if (DB) {
    const { execFileSync } = await import("node:child_process");
    execFileSync("python3", ["-c", `
import json, sqlite3, uuid
from datetime import datetime, timezone, timedelta
c = sqlite3.connect(${JSON.stringify(DB)}); now = datetime.now(timezone.utc)
for i, (a, cmd) in enumerate([("bluff", "npm run build"), ("lamp", "docker logs --tail 200 koine-koined-1"), ("mesa", "pnpm test")]):
    at = now - timedelta(seconds=3 - i)
    d = {"id": "cf-" + uuid.uuid4().hex, "agent": "team:" + a, "at": at.isoformat(), "client": "codex", "host": "station", "cwd": "/srv/work/x",
         "tool": "Bash", "command": cmd, "group": cmd, "forms": [], "risky": False, "why": "no_rule", "outcome": "approved",
         "decided_by": "admin", "ended_at": (at + timedelta(seconds=2)).isoformat()}
    c.execute("INSERT INTO confirmations (id, agent, at, not_managed, doc) VALUES (?, ?, ?, 0, ?)", (d["id"], d["agent"], d["at"], json.dumps(d)))
c.commit()`]);
    await js(`loadConfirmations()`);
    await sleep(1200);
    report.a_minute_after = await facts();
    await shot("fresh-3b-a-minute-after");
  }
  // Done on the newest row that is over, then the cleared ones shown again.
  const done = await js(`(() => { const b = [...document.querySelectorAll("#confirm-list .confirm-row button")].find((x) => x.textContent === "Done"); if (b) b.click(); return !!b; })()`);
  report.done_offered = done;
  await sleep(1000);
  await loaded("cleared");
  report.show_cleared = { rows: (await facts()).rows };
  await shot("fresh-4-show-cleared");
  await loaded("1");
}
// Open again, from Chats: tap Agents, then the row.
await tap(`[data-view="chats"]`);
await sleep(400);
const tapsBefore = 0;
await tap(`[data-view="agents"]`);
await until(`document.querySelectorAll("#frequent-list .session-row").length > 0`, 10000);
await sleep(300);
report.frequent = await js(`(() => ({
  rows: [...document.querySelectorAll("#frequent-list .session-row")].map((r) => r.innerText.replace(/\\n+/g, " | ")),
  more: document.querySelector(".frequent-more")?.textContent ?? null,
  note: document.querySelector("#frequent-note").textContent,
  first_agent_card_at_screen: (() => { const a = document.querySelector("#agents-hosts .host"); return a ? +((a.getBoundingClientRect().top + scrollY) / innerHeight).toFixed(2) : null; })(),
}))()`);
await shot(`${dayAfter ? "day-after" : "fresh"}-5-open-again`);
await tap(`#frequent-list .session-row .session-open`);
await sleep(300);
report.frequent.after_tap = await js(`document.querySelector("#flash").innerText`);
report.frequent.taps_from_chats = tapsBefore + 2;
await shot(`${dayAfter ? "day-after" : "fresh"}-6-tapped`);
const seen = new Map();
for (const [method, url, status] of calls) {
  const u = new URL(url, "http://x");
  const key = `${method} ${u.pathname.replace(/\/(cf|cc)-[0-9a-f]+/g, "/{id}").replace(/team(%3A|:)[a-z]+/g, "{agent}")}${[...u.searchParams.keys()].length ? `?${[...new Set(u.searchParams.keys())].sort().join("&")}` : ""}`;
  seen.set(key, [...new Set([...(seen.get(key) || []), status])]);
}
report.calls = Object.fromEntries([...seen].sort());
report.page_errors = errors;
writeFileSync(`${OUT}/report.json`, JSON.stringify(report, null, 1));
console.log(JSON.stringify(report, null, 1));
console.log(`screenshots: ${OUT}`);
const bad = [...seen].filter(([key, s]) => s.some((x) => x >= 400) && !key.includes(" /api/v1/auth/"));
chrome.kill(); proxy.close();
if (bad.length || errors.length) { console.error("FAILED:", JSON.stringify(bad), errors); process.exit(1); }
process.exit(0);
