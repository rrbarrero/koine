// koine admin panel. No dependencies; every value from the server is
// rendered with textContent, never as HTML.
"use strict";

const state = {
  csrf: null,
  ticket: null,
  username: null,
  agents: [],          // enrolled agents (koined database)
  agentsLoaded: false,
  approvals: [],
  approvalsInitialized: false,
  seenApprovals: new Set(),
  openNotifications: new Map(), // request.id -> Notification
  expiredApprovals: new Map(), // request.id -> expired request shown briefly in open dialog
  approvalsRead: 0,
  approvalChoices: new Map(), // request.id -> question -> what was chosen so far
  approvalPeer: null,
  approvalPolicy: null,
  approvalExpiry: null,
  approvalTick: null,
  machines: [],        // enrolled machines
  flood: null,         // storm guard: { cut_pairs, limited_senders }
  cards: new Map(),    // "<ns>:<id>" -> live card
  feed: null,
  namespaces: [],
  chat: null,          // open conversation: { id, group, attachments, files }; group: the group whose chat it is
  unread: new Map(),   // "<ns>:<id>" -> replies not seen yet
  questions: new Map(), // "agent:<ns>:<id>" or "group:<ns>:<group>" -> the question that waits there: { at (ms), from, text }
  groupUnread: new Map(), // "<ns>:<group>" -> replies in the group not seen yet
  lastAt: new Map(),   // "agent:<ns>:<id>" or "group:<ns>:<name>" -> ms of its latest message
  favorites: new Set(), // same keys: the favourite chats, kept on the bus
  lastMessage: new Map(), // same keys -> { sent, from, text, files } of that message
  groups: [],          // working groups: { id, namespace, name, description, members }
  groupsLoaded: false,
  groupMsg: null,      // circular being written: { to: [ids], files }
  selected: new Set(), // "<ns>:<id>" of the agents chosen for a circular
  quotaPeer: null,     // "<ns>:<id>" shown in #quota-dialog
  selecting: false,    // choosing agents to write to several at once
  launchers: [],       // hosts that run `koine launcher`
  hostLabels: new Map(), // detected host name -> name the panel shows instead
  entries: [],         // the agent list, an entry per machine (see hostEntries)
  entryHosts: new Map(), // "<ns>:<machine>" -> host its entry shows
  carriedLabels: new Map(), // host -> label its machine had under an earlier name
  activity: null,      // agent whose events #activity-dialog shows: { id, events, oldest, more }
  summaryWindow: "24h", // window of the Activity view: 1h, 24h, 7d or 30d
  usagePairs: false, // whether every message pair shows, not just the busiest
  unanswered: [],      // approvals nobody answered in time, latest first
  waiting: [],         // agents that may be stuck, oldest first: { agent, id, kind, since, tool, command, count }
  seenWaits: null,     // ids already shown; null before the first read
  unseen: new Map(),   // "<ns>:<id>" -> confirmations that stayed in its client: { count, first, last }
  proposals: null,     // GET /api/v1/admin/proposals: { open, decided, roles }
  norms: null,         // GET /api/v1/admin/norms: { groups, review, max_norms, max_length, stale_days }; null with an older koined
  tasks: null,         // GET /api/v1/admin/tasks: { tasks, coordinators, capabilities, capability_names, limits }
};

const $ = (id) => document.getElementById(id);

// The name the panel shows for a host: its label, or the name it detected.
const hostName = (host) => state.hostLabels.get(host) || state.carriedLabels.get(host) || host;

function el(tag, props, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (k === "class") node.className = v;
    else if (k === "text") node.textContent = v;
    else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else if (v !== undefined && v !== null && v !== false) node.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false) continue;
    node.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return node;
}

// Basecoat's dark theme hangs off a class on <html>; follow the system.
const darkScheme = window.matchMedia("(prefers-color-scheme: dark)");
const applyScheme = () => document.documentElement.classList.toggle("dark", darkScheme.matches);
applyScheme();
darkScheme.addEventListener("change", applyScheme);

// On phones each row of a .stack table is a card that names its values:
// give every cell the title of its column.
function labelCells(table) {
  const titles = [...table.querySelectorAll("thead th")].map((th) => th.textContent.trim());
  for (const row of table.tBodies[0].rows) {
    [...row.cells].forEach((td, i) => { if (titles[i]) td.dataset.label = titles[i]; });
  }
}
for (const table of document.querySelectorAll(".stack table")) {
  new MutationObserver(() => labelCells(table)).observe(table.tBodies[0], { childList: true });
}

// Small Basecoat pieces built from code.
const button = (text, onclick, variant = "outline") =>
  el("button", { type: "button", class: "btn", "data-variant": variant, "data-size": "sm", onclick, text });
const badge = (text, variant = "secondary") => el("span", { class: "badge", "data-variant": variant, text });
const actionsCell = (...buttons) => el("td", { class: "actions" }, el("div", {}, ...buttons));

// Asks in a modal; resolves to true when the administrator confirms.
// `details`, if given, goes under the text: what exactly the action takes.
function ask(title, text, action, destructive = true, details = null) {
  const dialog = $("confirm-dialog");
  $("confirm-title").textContent = title;
  $("confirm-text").textContent = text;
  const box = $("confirm-details");
  box.replaceChildren(...(details ? [details] : []));
  box.hidden = !details;
  const ok = $("confirm-ok");
  ok.textContent = action;
  ok.dataset.variant = destructive ? "destructive" : "primary";
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => resolve(dialog.returnValue === "ok"), { once: true });
  });
}

function fmtTime(iso) {
  if (!iso) return "—";
  const d = new Date(iso);
  return isNaN(d) ? iso : d.toLocaleString();
}

// Nothing outside the open dialog can be seen or touched: what floats goes in
// it, and back to its place when it closes.
const flashHome = $("flash").parentElement;
const topPlace = () => [...document.querySelectorAll("dialog:modal")].at(-1)?.firstElementChild;
function placeFlash() {
  const f = $("flash");
  (topPlace() || flashHome).append(f);
  // Over everything, whatever it is in. Moving it had closed it.
  if (!f.hidden) f.showPopover();
}
document.addEventListener("close", (ev) => { if (ev.target.matches("dialog")) placeFlash(); }, true);

// `undo`: what its button does; `label`: what it says (Undo, Close it).
function flash(message, isError, undo, label = "Undo") {
  const f = $("flash");
  // A notice with something to do stays its time: a plain one that comes
  // meanwhile does not take its place.
  if (!undo && !isError && !f.hidden && flash.action) return;
  flash.action = !!undo;
  f.replaceChildren(message, ...(undo ? [button(label, () => { f.hidden = true; flash.action = false; undo(); })] : []));
  f.dataset.undo = undo ? "true" : "false";
  if (isError) f.dataset.variant = "destructive"; else delete f.dataset.variant;
  f.hidden = false;
  placeFlash();
  clearTimeout(flash.timer);
  flash.timer = setTimeout(() => { f.hidden = true; flash.action = false; }, undo ? 10000 : 6000);
}

class ApiError extends Error {
  constructor(status, message, data = null) { super(message); this.status = status; this.data = data; }
}

async function api(method, path, body) {
  const headers = {};
  const form = body instanceof FormData;
  if (body !== undefined && !form) headers["content-type"] = "application/json";
  if (method !== "GET" && state.csrf) headers["x-koine-csrf"] = state.csrf;
  const resp = await fetch(path, {
    method,
    headers,
    credentials: "same-origin",
    body: body === undefined || form ? body : JSON.stringify(body),
  });
  if (resp.status === 401 && path !== "/api/v1/auth/login" && path !== "/api/v1/auth/totp") {
    showLogin();
    throw new ApiError(401, "session expired");
  }
  let data = null;
  const text = await resp.text();
  if (text) { try { data = JSON.parse(text); } catch { data = null; } }
  if (!resp.ok) {
    const msg = (data && data.error) || `${resp.status} ${resp.statusText}`;
    throw new ApiError(resp.status, msg, data);
  }
  return data;
}

// ---------- session ----------

function showLogin() {
  stopFeed();
  clearTimeout(state.approvalExpiry);
  state.approvalExpiry = null;
  state.approvals = [];
  state.unanswered = [];
  state.waiting = [];
  state.seenWaits = null;
  state.approvalsInitialized = false;
  state.seenApprovals.clear();
  for (const n of state.openNotifications.values()) { try { n.close(); } catch { /* ignore */ } }
  state.openNotifications.clear();
  state.expiredApprovals.clear();
  state.approvalChoices.clear();
  state.approvalsRead++;
  syncApprovalTicker();
  renderApprovalIndicators();
  if ($("approvals-dialog").open) $("approvals-dialog").close();
  state.csrf = null;
  state.ticket = null;
  // Its address stays, to come back to it after signing in.
  hideTerminal();
  $("app-view").hidden = true;
  $("login-view").hidden = false;
  for (const id of ["code-form", "recovery-view"]) $(id).hidden = true;
  $("login-form").hidden = false;
}

function showApp() {
  $("login-view").hidden = true;
  $("app-view").hidden = false;
  $("who").textContent = state.username;
  $("who-initial").textContent = (state.username || "?").slice(0, 1).toUpperCase();
  startFeed();
  refreshAll();
  followAddress();
}

$("login-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const form = ev.target;
  $("login-error").textContent = "";
  try {
    const s = await api("POST", "/api/v1/auth/login", {
      username: form.username.value,
      password: form.password.value,
    });
    form.password.value = "";
    showCodeStep(s);
  } catch (e) {
    $("login-error").textContent = e.status === 401 ? "Wrong username or password." : e.message;
  }
});

// The password is right: ask for the code, or set up the second factor.
function showCodeStep(s) {
  state.ticket = s.ticket;
  const enroll = s.step === "enroll";
  $("code-title").textContent = enroll ? "Set up two-factor authentication" : "Two-factor authentication";
  $("code-intro").textContent = enroll
    ? "Scan this QR code with an authenticator app (1Password, Aegis, Google Authenticator...), then enter the code it shows."
    : "Enter the 6-digit code from your authenticator app, or one of your recovery codes.";
  $("enroll-setup").hidden = !enroll;
  if (enroll) {
    if (s.qr) $("enroll-qr").src = s.qr; else $("enroll-qr").removeAttribute("src");
    $("enroll-qr").hidden = !s.qr;
    $("enroll-secret").textContent = s.secret.replace(/(.{4})/g, "$1 ").trim();
    $("enroll-secret").dataset.value = s.secret;
  }
  $("code-submit").textContent = enroll ? "Turn on and sign in" : "Verify";
  $("code-error").textContent = "";
  $("code-input").value = "";
  $("login-form").hidden = true;
  $("code-form").hidden = false;
  $("code-input").focus();
}

$("code-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  $("code-error").textContent = "";
  try {
    const s = await api("POST", "/api/v1/auth/totp", { ticket: state.ticket, code: $("code-input").value });
    state.ticket = null;
    state.csrf = s.csrf;
    state.username = s.username;
    $("enroll-qr").removeAttribute("src");
    $("enroll-secret").textContent = "";
    delete $("enroll-secret").dataset.value;
    if (s.recovery_codes && s.recovery_codes.length) {
      $("recovery-codes").replaceChildren(...s.recovery_codes.map((c) => el("span", { text: c })));
      $("recovery-codes").dataset.value = s.recovery_codes.join("\n");
      $("code-form").hidden = true;
      $("recovery-view").hidden = false;
      return;
    }
    showApp();
    if (s.recovery_left !== null && s.recovery_left !== undefined) {
      flash(s.recovery_left === 0
        ? "You used your last recovery code. If you lose your authenticator, reset it from the server: koined --reset-totp."
        : `Signed in with a recovery code; ${s.recovery_left} left.`, s.recovery_left === 0);
    }
  } catch (e) {
    $("code-input").value = "";
    $("code-error").textContent = e.status === 401
      ? "Wrong or used code. After 5 tries, sign in again."
      : e.message;
  }
});

$("code-restart").addEventListener("click", () => showLogin());

$("recovery-done").addEventListener("click", () => {
  $("recovery-codes").replaceChildren();
  delete $("recovery-codes").dataset.value;
  showApp();
});

$("logout").addEventListener("click", async () => {
  try { await api("POST", "/api/v1/auth/logout"); } catch { /* already gone */ }
  terminalDrafts.clear();
  showLogin();
});

// ---------- navigation ----------

function showView(name) {
  for (const tab of document.querySelectorAll("#sections [role=tab]")) {
    tab.setAttribute("aria-selected", String(tab.dataset.view === name));
  }
  window.scrollTo({ top: 0 });
  $("content").scrollTo?.({ top: 0 });
  document.body.dataset.view = name;
  for (const v of ["chats", "agents", "groups", "tasks", "confirmations", "activity", "connect", "namespaces"]) $(`view-${v}`).hidden = v !== name;
  if (name === "chats") renderChats();
  if (name === "activity") { loadSummary(); loadUsage(); }
  if (name === "confirmations") { loadConfirmations(); loadUnseen(); loadUnanswered(); }
  if (name === "connect") loadInvites();
  if (name === "groups") { loadGroups(); loadTasks(); loadProposals(); loadNorms(); }
  if (name === "tasks") { loadTasks(); if (!state.groupsLoaded) loadGroups(); }
  if (name === "namespaces") { loadNamespaces(); loadDevices(); loadAudit(); }
}

for (const tab of document.querySelectorAll("#sections [role=tab]")) {
  tab.addEventListener("click", () => showView(tab.dataset.view));
}
$("connect-open").addEventListener("click", () => showView("connect"));
for (const b of document.querySelectorAll("[data-open-connect]")) b.addEventListener("click", () => showView("connect"));
for (const b of document.querySelectorAll("[data-close-dialog]")) b.addEventListener("click", () => b.closest("dialog").close());

document.addEventListener("click", async (ev) => {
  const id = ev.target.dataset?.copy;
  if (!id) return;
  try {
    const src = $(id);
    await navigator.clipboard.writeText(src.dataset.value ?? src.textContent);
    ev.target.textContent = "Copied";
    setTimeout(() => { ev.target.textContent = "Copy"; }, 1500);
  } catch {
    flash("Could not copy: select the text and copy it by hand.", true);
  }
});

// ---------- live feed ----------

function setFeedState(text, live) {
  $("feed-state").dataset.live = String(live);
  $("feed-state").title = live ? "Live: changes show as they happen" : text;
  $("feed-label").textContent = text;
}

function startFeed() {
  stopFeed();
  const feed = new EventSource("/api/v1/admin/events");
  state.feed = feed;
  feed.addEventListener("snapshot", (ev) => {
    state.cards = new Map();
    for (const card of JSON.parse(ev.data)) state.cards.set(`${card.namespace}:${card.id}`, card);
    setFeedState("live", true);
    renderAgents();
    updateGroupPresence();
    // What arrived while the feed was down.
    loadChatActivity();
    syncStars();
  });
  feed.addEventListener("card", (ev) => {
    const card = JSON.parse(ev.data);
    const key = `${card.namespace}:${card.id}`;
    const known = state.agents.some((a) => a.id === key);
    state.cards.set(key, card);
    // A card from an agent enrolled after the last listing.
    if (!known) loadAgents(); else renderAgents();
    updateGroupPresence(groupsOf(card.namespace, card.id));
  });
  feed.addEventListener("removed", (ev) => {
    state.cards.delete(JSON.parse(ev.data).id);
    renderAgents();
    updateGroupPresence();
  });
  feed.addEventListener("message", (ev) => onMessage(JSON.parse(ev.data)));
  feed.addEventListener("host_labels", (ev) => setHostLabels(JSON.parse(ev.data)));
  feed.addEventListener("favorites", (ev) => {
    // Newer than any read still in flight.
    favoritesRead++;
    setFavorites(JSON.parse(ev.data));
  });
  feed.addEventListener("starred", (ev) => onStarred(JSON.parse(ev.data)));
  feed.addEventListener("tasks", () => loadTasks());
  feed.addEventListener("proposals", () => loadProposals());
  feed.addEventListener("questions", () => syncQuestions());
  feed.addEventListener("norms", () => { loadNorms(); loadProposals(); });
  feed.addEventListener("confirmations", () => { loadUnseen(); loadUnanswered(); refreshRequestsSoon(); });
  feed.addEventListener("waiting", () => loadWaiting());
  feed.addEventListener("approvals", (ev) => {
    // Newer than any read still in flight.
    state.approvalsRead++;
    setApprovals(JSON.parse(ev.data));
    refreshRequestsSoon();
  });
  feed.addEventListener("error", async () => {
    setFeedState("reconnecting…", false);
    if (feed.readyState === EventSource.CLOSED) {
      // The server ended the feed: the session may be gone.
      try { await api("GET", "/api/v1/auth/session"); startFeed(); } catch { /* login shown */ }
    }
  });
}

function stopFeed() {
  if (state.feed) state.feed.close();
  state.feed = null;
}

// ---------- agents ----------

const agentFilterIds = ["agents-ns", "agents-group", "agents-client", "agents-access"];
const agentViewKey = "koine.agents.view.v2";

function loadAgentView() {
  let saved;
  try { saved = JSON.parse(localStorage.getItem(agentViewKey)); } catch { /* use defaults */ }
  if (!saved) {
    // Keep the hosts folded under the previous layout.
    try { saved = { collapsedHosts: JSON.parse(localStorage.getItem("koine.agents.view.v1"))?.collapsedHosts }; } catch { /* none */ }
  }
  return {
    showOffline: saved?.showOffline === true,
    // Entries whose agents are folded away, by every key they have
    // (entryKeys); "" is the unknown host.
    collapsedHosts: new Set(Array.isArray(saved?.collapsedHosts)
      ? saved.collapsedHosts.filter((host) => typeof host === "string") : []),
  };
}

const agentView = loadAgentView();

function saveAgentView() {
  try {
    localStorage.setItem(agentViewKey, JSON.stringify({
      showOffline: agentView.showOffline,
      collapsedHosts: [...agentView.collapsedHosts],
    }));
  } catch { /* preferences still work for this page */ }
}

// ---------- menus ----------

// Places a popover under (or above) the control that opened it.
function placePopover(pop, anchor, align = "end") {
  const r = anchor.getBoundingClientRect();
  const w = pop.offsetWidth;
  const h = pop.offsetHeight;
  let left = align === "end" ? r.right - w : r.left;
  left = Math.max(8, Math.min(left, window.innerWidth - w - 8));
  let top = r.bottom + 6;
  if (top + h > window.innerHeight - 8 && r.top - h - 6 > 8) top = r.top - h - 6;
  pop.style.left = `${Math.round(left)}px`;
  pop.style.top = `${Math.round(Math.max(8, top))}px`;
}

let menuOpener = null;
const menu = $("menu");

// Opens the shared action menu at `anchor`. Items: { label, run, danger }
// or "-" for a separator; `head` is a node shown above them.
function openMenu(anchor, label, items, head = null) {
  if (menu.matches(":popover-open") && menuOpener === anchor) { menu.hidePopover(); return; }
  menu.setAttribute("aria-label", label);
  // No separator at either end or twice in a row.
  const list = items.filter(Boolean).filter((item, i, all) => item !== "-" || (i > 0 && all[i - 1] !== "-"));
  while (list[0] === "-") list.shift();
  while (list.at(-1) === "-") list.pop();
  menu.replaceChildren(...[
    head ? el("div", { class: "menu-head" }, head) : null,
    list.length ? null : el("p", { class: "menu-empty", text: "Nothing to do here." }),
  ].filter(Boolean), ...list.map((item) => item === "-"
      ? el("hr", { role: "separator", class: "menu-sep" })
      : el("button", {
        type: "button", role: "menuitem", class: "menu-item", "data-danger": item.danger ? "true" : undefined, text: item.label,
        onclick: () => { menu.hidePopover(); item.run(); },
      })));
  menuOpener = anchor;
  anchor.setAttribute("aria-expanded", "true");
  (anchor.closest("dialog")?.firstElementChild || document.body).append(menu);
  menu.showPopover();
  placePopover(menu, anchor);
  menu.querySelector("[role=menuitem]")?.focus();
}

// Synchronous, so a menu opened right after another one keeps its state.
menu.addEventListener("beforetoggle", (ev) => {
  if (ev.newState !== "closed" || !menuOpener) return;
  menuOpener.setAttribute("aria-expanded", "false");
  // Back to the button unless the click went somewhere else.
  if (!document.activeElement || document.activeElement === document.body || menu.contains(document.activeElement)) menuOpener.focus();
  menuOpener = null;
});

// Arrow keys move between the items of any menu.
for (const m of [menu, $("user-menu")]) {
  m.addEventListener("keydown", (ev) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(ev.key)) return;
    const items = [...m.querySelectorAll("[role=menuitem]")].filter((i) => i.checkVisibility());
    const at = items.indexOf(document.activeElement);
    const next = ev.key === "Home" ? 0 : ev.key === "End" ? items.length - 1
      : (at + (ev.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    items[next]?.focus();
    ev.preventDefault();
  });
}

const userMenu = $("user-menu");
$("user-menu-open").addEventListener("click", (ev) => {
  const btn = ev.currentTarget;
  if (userMenu.matches(":popover-open")) { userMenu.hidePopover(); return; }
  btn.setAttribute("aria-expanded", "true");
  userMenu.showPopover();
  placePopover(userMenu, btn);
  [...userMenu.querySelectorAll("[role=menuitem]")].find((i) => i.checkVisibility())?.focus();
});
userMenu.addEventListener("toggle", (ev) => {
  if (ev.newState === "closed") $("user-menu-open").setAttribute("aria-expanded", "false");
});
// ---------- quota reserve ----------

function reserveField(client, key, label, value) {
  const id = `reserve-${client}-${key}`;
  return el("div", { class: "grid gap-1.5" },
    el("label", { class: "label", for: id, text: label }),
    el("div", { class: "reserve-input" },
      el("input", {
        class: "input tabular-nums", id, name: `${client}.${key}`, type: "number",
        min: "0", max: "90", step: "1", required: true, value: String(Math.round(value * 100)),
      }),
      el("span", { class: "text-muted-foreground text-sm", "aria-hidden": "true", text: "%" })));
}

async function openReserves() {
  userMenu.hidePopover();
  let data;
  try { data = await api("GET", "/api/v1/admin/quota-reserves"); } catch (e) {
    if (e.status !== 401) flash(`Could not load the quota reserve: ${e.message}`, true);
    return;
  }
  $("reserves-body").replaceChildren(...Object.entries(data.reserves).map(([client, r]) =>
    el("fieldset", { class: "reserve-client", "data-client": client },
      el("legend", { class: "reserve-legend", text: clientNames.get(client) || client }),
      el("div", { class: "reserve-fields" },
        reserveField(client, "short", "Short windows", r.short),
        reserveField(client, "long", "Long windows", r.long)))));
  $("reserves-dialog").showModal();
  $("reserves-body").querySelector("input")?.focus();
}
$("reserves-open").addEventListener("click", openReserves);

$("reserves-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const form = ev.target;
  const submit = ev.submitter ?? form.querySelector("[type=submit]");
  if (submit.disabled) return;
  submit.disabled = true;
  try {
    for (const set of form.querySelectorAll("[data-client]")) {
      const client = set.dataset.client;
      const value = (key) => Number(form.elements[`${client}.${key}`].value) / 100;
      await api("PUT", `/api/v1/admin/quota-reserves/${encodeURIComponent(client)}`,
        { short: value("short"), long: value("long") });
    }
    flash("Quota reserve saved. Bridges apply it within five minutes.");
    $("reserves-dialog").close();
  } catch (e) { if (e.status !== 401) flash(`Save failed: ${e.message}`, true); }
  finally { submit.disabled = false; }
});

// On phones "Connect a machine" is in this menu, to leave the tabs room.
for (const item of userMenu.querySelectorAll("[data-view]")) {
  item.addEventListener("click", (ev) => {
    userMenu.hidePopover();
    showView(ev.currentTarget.dataset.view);
  });
}

const moreIcon = () => chatIcon(["M12 12h.01", "M19 12h.01", "M5 12h.01"], "size-4");
const moreButton = (label, onclick) => el("button", {
  type: "button", class: "icon-btn", "aria-label": label, title: label, "aria-haspopup": "menu", "aria-expanded": "false",
  onclick: (ev) => { ev.stopPropagation(); onclick(ev.currentTarget); },
}, moreIcon());

const clientNames = new Map(Object.entries({
  antigravity: "Antigravity", claude: "Claude Code", codex: "Codex",
  generic: "Generic MCP", launcher: "Launcher", opencode: "OpenCode", zeroclaw: "ZeroClaw",
}));

const SVG_NS = "http://www.w3.org/2000/svg";
const clientIcons = new Map(Object.entries({
  claude: {
    color: "text-[#D97757]",
    fillRule: "evenodd",
    paths: ["M20.998 10.949H24v3.102h-3v3.028h-1.487V20H18v-2.921h-1.487V20H15v-2.921H9V20H7.488v-2.921H6V20H4.487v-2.921H3V14.05H0V10.95h3V5h17.998v5.949zM6 10.949h1.488V8.102H6v2.847zm10.51 0H18V8.102h-1.49v2.847z"],
  },
  codex: {
    color: "text-foreground",
    paths: ["M22.282 9.821a6 6 0 0 0-.516-4.91a6.05 6.05 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.18a6 6 0 0 0-3.998 2.9a6.05 6.05 0 0 0 .743 7.097a5.98 5.98 0 0 0 .51 4.911a6.05 6.05 0 0 0 6.515 2.9A6 6 0 0 0 13.26 24a6.06 6.06 0 0 0 5.772-4.206a6 6 0 0 0 3.997-2.9a6.06 6.06 0 0 0-.747-7.073M13.26 22.43a4.48 4.48 0 0 1-2.876-1.04l.141-.081l4.779-2.758a.8.8 0 0 0 .392-.681v-6.737l2.02 1.168a.07.07 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.494 4.494M3.6 18.304a4.47 4.47 0 0 1-.535-3.014l.142.085l4.783 2.759a.77.77 0 0 0 .78 0l5.843-3.369v2.332a.08.08 0 0 1-.033.062L9.74 19.95a4.5 4.5 0 0 1-6.14-1.646M2.34 7.896a4.5 4.5 0 0 1 2.366-1.973V11.6a.77.77 0 0 0 .388.677l5.815 3.354l-2.02 1.168a.08.08 0 0 1-.071 0l-4.83-2.786A4.504 4.504 0 0 1 2.34 7.872zm16.597 3.855l-5.833-3.387L15.119 7.2a.08.08 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.676 8.105v-5.678a.79.79 0 0 0-.407-.667m2.01-3.023l-.141-.085l-4.774-2.782a.78.78 0 0 0-.785 0L9.409 9.23V6.897a.07.07 0 0 1 .028-.061l4.83-2.787a4.5 4.5 0 0 1 6.68 4.66zm-12.64 4.135l-2.02-1.164a.08.08 0 0 1-.038-.057V6.075a4.5 4.5 0 0 1 7.375-3.453l-.142.08L8.704 5.46a.8.8 0 0 0-.393.681zm1.097-2.365l2.602-1.5l2.607 1.5v2.999l-2.597 1.5l-2.607-1.5Z"],
  },
  antigravity: {
    color: "text-[#4285F4]",
    paths: ["M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z"],
  },
  opencode: {
    color: "text-foreground",
    fillRule: "evenodd",
    paths: ["M16 6H8v12h8V6zm4 16H4V2h16v20z"],
  },
  zeroclaw: {
    color: "text-foreground",
    paths: ["M4.5 19L9.8 5h2.4L6.9 19H4.5zm5.8 0L15.6 5H18l-5.3 14h-2.4zm5.8 0L21.4 5h-2.3l-5.3 14h2.3z"],
  },
  generic: {
    color: "text-muted-foreground",
    fillRule: "evenodd",
    paths: [
      "M15.688 2.343a2.588 2.588 0 00-3.61 0l-9.626 9.44a.863.863 0 01-1.203 0 .823.823 0 010-1.18l9.626-9.44a4.313 4.313 0 016.016 0 4.116 4.116 0 011.204 3.54 4.3 4.3 0 013.609 1.18l.05.05a4.115 4.115 0 010 5.9l-8.706 8.537a.274.274 0 000 .393l1.788 1.754a.823.823 0 010 1.18.863.863 0 01-1.203 0l-1.788-1.753a1.92 1.92 0 010-2.754l8.706-8.538a2.47 2.47 0 000-3.54l-.05-.049a2.588 2.588 0 00-3.607-.003l-7.172 7.034-.002.002-.098.097a.863.863 0 01-1.204 0 .823.823 0 010-1.18l7.273-7.133a2.47 2.47 0 00-.003-3.537z",
      "M14.485 4.703a.823.823 0 000-1.18.863.863 0 00-1.204 0l-7.119 6.982a4.115 4.115 0 000 5.9 4.314 4.314 0 006.016 0l7.12-6.982a.823.823 0 000-1.18.863.863 0 00-1.204 0l-7.119 6.982a2.588 2.588 0 01-3.61 0 2.47 2.47 0 010-3.54l7.12-6.982z",
    ],
  },
}));

function fmtVersion(version) {
  if (!version) return "—";
  return version.replace(/\s+\([^)]*\)$/, "");
}

function clientIcon(kind, label) {
  const spec = clientIcons.get(kind);
  if (!spec) return null;
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "currentColor");
  svg.setAttribute("aria-hidden", "true");
  for (const d of spec.paths) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    if (spec.fillRule) {
      path.setAttribute("fill-rule", spec.fillRule);
      path.setAttribute("clip-rule", spec.fillRule);
    }
    svg.append(path);
  }
  return el("span", { class: `client-icon ${spec.color}`, title: label || kind }, svg);
}

async function loadAgents() {
  try {
    [state.agents, state.machines, state.flood] = await Promise.all([
      api("GET", "/api/v1/admin/agents"),
      api("GET", "/api/v1/admin/machines"),
      api("GET", "/api/v1/admin/flood"),
    ]);
    state.agentsLoaded = true;
    renderAgents();
    renderFlood();
  } catch (e) {
    if (e.status !== 401) flash(`Could not load agents: ${e.message}`, true);
  }
}

// Pairs the storm guard cut and agents it refused for sending too fast.
function renderFlood() {
  const flood = state.flood || { cut_pairs: [], limited_senders: [] };
  const items = [
    ...flood.cut_pairs.map((p) => el("li", { class: "flex flex-wrap items-center gap-2" },
      el("span", { text: `${p.a} ↔ ${p.b} (${p.namespace}) exchanged too many messages; cut until ${fmtTime(p.until)}.` }),
      button("Restore", () => restorePair(p)))),
    ...flood.limited_senders.map((l) => el("li", {
      text: `${l.id} is sending faster than allowed; its excess messages are dropped (last at ${fmtTime(l.at)}).`,
    })),
  ];
  $("flood-list").replaceChildren(...items);
  $("flood").hidden = items.length === 0;
}

async function restorePair(p) {
  if (!await ask(`Let ${p.a} and ${p.b} message each other again?`,
    "Do it only once the loop that caused the cut has stopped.", "Restore", false)) return;
  try {
    await api("POST", "/api/v1/admin/flood/restore", { namespace: p.namespace, a: p.a, b: p.b });
    flash(`${p.a} ↔ ${p.b} restored.`);
  } catch (e) {
    flash(`Could not restore: ${e.message}`, true);
  }
  loadAgents();
}

// The agents the machine created, on any host: its hostname may have
// changed since some of them last connected.
const machineAgentRows = (m) => agentRows().filter((r) => r.agent?.machine === m.name && r.namespace === m.namespace);

// One line per agent an action takes: its name, host and state.
function affectedAgents(items) {
  return el("ul", { class: "confirm-agents" }, items.map((a) => el("li", { class: "confirm-agent", "data-state": a.online ? "online" : "offline" },
    el("span", { class: "confirm-agent-dot", "aria-hidden": "true" }),
    el("span", { class: "confirm-agent-name", title: a.id, text: a.name }),
    el("span", { class: "confirm-agent-meta", text: `${hostNames(a.host)} · ${a.online ? "Online" : "Offline"}` }))));
}

// The name a host shows and, when it is another, the one it detected.
const hostNames = (host) => {
  const name = hostName(host) || "Unknown host";
  return host && name !== host ? `${name} (${host})` : name;
};

const affectedRow = (r) => ({ id: r.id, name: r.card?.alias || r.agentId, host: r.host, online: r.status === "online" });

// Disables the machine, cutting the connected agents named in
// `disconnect`. The bus refuses while another one is connected and says
// which: those need a second, explicit yes.
async function cutMachine(m, disconnect) {
  const path = `/api/v1/admin/machines/${encodeURIComponent(m.id)}/disable`;
  try {
    await api("POST", path, { disconnect });
    return true;
  } catch (e) {
    if (e.status !== 409 || !Array.isArray(e.data?.online)) throw e;
    const more = e.data.online;
    if (!await ask(`${plural(more.length, "agent")} of ${m.name} still connected`,
      "The bus found them connected. Disabling the machine disconnects them too, and they cannot reconnect.",
      "Disconnect and disable", true,
      affectedAgents(more.map((a) => ({ id: a.id, name: a.alias || a.id.split(":").pop(), host: a.host, online: true }))))) return false;
    await api("POST", path, { disconnect: [...disconnect, ...more.map((a) => a.id)] });
    return true;
  }
}

async function disableMachine(m) {
  const rows = machineAgentRows(m).filter((r) => r.agent.enabled);
  const online = rows.filter((r) => r.status === "online");
  const hosts = state.entries.filter((e) => [...e.machines].some((x) => x.id === m.id)).length;
  const where = hosts > 1 ? `, on ${hosts} hosts,` : "";
  const text = rows.length
    ? `Its ${plural(rows.length, "enabled agent")}${where} ${rows.length === 1 ? "is" : "are"} disconnected at once and cannot reconnect${online.length ? `; ${online.length} ${online.length === 1 ? "is" : "are"} online now` : ""}.`
    : "It has no enabled agents. Its bridges cannot create new ones.";
  if (!await ask(`Disable machine ${m.name}?`, text, "Disable machine", true,
    rows.length ? affectedAgents(rows.map(affectedRow)) : null)) return;
  try {
    if (await cutMachine(m, online.map((r) => r.id))) flash(`Machine ${m.name} disabled.`);
    loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Disable failed: ${e.message}`, true); }
}

// How the agent's live key compares with the one it enrolled.
function keyState(agent, card) {
  if (!card || !card.public_key) return { text: "No signing key", odd: false };
  if (!agent || !agent.public_key) return { text: "Key not registered", odd: false };
  return card.public_key === agent.public_key
    ? { text: "Enrolled key", odd: false }
    : { text: "Key differs from the enrolled one", odd: true };
}

// ---------- quota ----------

const QUOTA_STALE_MS = 15 * 60 * 1000;
const QUOTA_COLLAPSE_OFFLINE_MS = 24 * 60 * 60 * 1000;

function fmtDurationShort(ms) {
  const secs = Math.max(0, Math.floor(ms / 1000));
  if (secs < 60) return "<1m";
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) {
    const remM = mins % 60;
    return remM ? `${hours}h ${remM}m` : `${hours}h`;
  }
  const days = Math.floor(hours / 24);
  const remH = hours % 24;
  return remH ? `${days}d ${remH}h` : `${days}d`;
}

function fmtAge(ms) {
  if (ms < 60 * 1000) return "just now";
  return `${fmtDurationShort(ms)} ago`;
}

function quotaState(card, now = Date.now()) {
  const quota = card?.quota;
  if (!quota || !Array.isArray(quota.windows) || !quota.windows.length) return null;
  const measuredMs = Date.parse(quota.measured_at);
  const ageMs = Number.isFinite(measuredMs) ? Math.max(0, now - measuredMs) : Infinity;
  const offline = !card.online;
  const stale = offline || ageMs >= QUOTA_STALE_MS;
  const veryOld = offline && ageMs >= QUOTA_COLLAPSE_OFFLINE_MS;
  return { quota, ageMs, offline, stale, veryOld };
}

function fmtResetClock(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  if (isNaN(d)) return iso;
  const now = new Date();
  const sameDay = d.getFullYear() === now.getFullYear()
    && d.getMonth() === now.getMonth()
    && d.getDate() === now.getDate();
  if (sameDay) {
    return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  }
  return d.toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

function quotaWindowView(w, stale, now) {
  const remaining = typeof w.remaining === "number" && Number.isFinite(w.remaining)
    ? Math.max(0, Math.min(1, w.remaining)) : 0;
  const pct = Math.round(remaining * 100);
  const label = w.label || w.id;
  const resetMs = w.resets_at ? Date.parse(w.resets_at) : NaN;
  const hasReset = Number.isFinite(resetMs) && resetMs > 0;
  const disabled = Boolean(w.disabled);
  const resetPassed = !disabled && remaining < 1 && hasReset && resetMs <= now;
  const exhausted = !disabled && pct === 0;
  // A window of models the agent is not using now does not pause it.
  const otherModel = !disabled && Boolean(w.other_model);
  let tone = "ok";
  if (disabled) tone = "disabled";
  else if (stale || resetPassed || otherModel) tone = "stale";
  else if (pct < 20) tone = "low";
  else if (pct <= 50) tone = "warn";

  let resetShort = "";
  let resetState = "normal";
  let resetLong = "Full · no active reset timer";
  if (disabled) {
    resetShort = "off";
    resetState = "muted";
    resetLong = "Disabled for this account";
  } else if (resetPassed) {
    resetShort = "expired";
    resetState = "expired";
    resetLong = `Reset passed (${fmtResetClock(w.resets_at)}) — awaiting refresh`;
  } else if (hasReset && remaining < 1) {
    const rem = fmtDurationShort(resetMs - now);
    resetShort = `↻ ${rem}`;
    resetLong = `Resets in ${rem} · ${fmtResetClock(w.resets_at)}`;
  } else if (hasReset) {
    resetShort = "full";
    resetState = "muted";
    resetLong = `Full · resets ${fmtResetClock(w.resets_at)}`;
  } else if (pct === 100) {
    resetShort = "full";
    resetState = "muted";
  }

  if (otherModel) resetLong = `Another model's, does not pause · ${resetLong}`;

  return {
    label,
    id: w.id,
    pct,
    tone,
    disabled,
    exhausted,
    resetPassed,
    resetShort,
    resetState,
    resetLong,
    resetsAt: w.resets_at,
    otherModel,
  };
}

function splitQuotaWindow(w) {
  const label = (w.label || w.id || "").trim();
  const labelMatch = label.match(/^(.+?)\s+(\d+\s*[hdwmy]|daily|weekly|monthly|session)$/i);
  if (labelMatch) {
    return { family: labelMatch[1].trim(), cadence: labelMatch[2].trim() };
  }
  const id = (w.id || "").trim();
  const idMatch = id.match(/^([a-z0-9_]+)[-_](5h|7d|daily|weekly|monthly|session)$/i);
  if (idMatch) {
    const rawFamily = idMatch[1];
    const family = rawFamily.toLowerCase() === "3p"
      ? "3P"
      : rawFamily.charAt(0).toUpperCase() + rawFamily.slice(1);
    return { family, cadence: idMatch[2].toLowerCase() === "weekly" ? "7d" : idMatch[2] };
  }
  return { family: "", cadence: label };
}

function cadenceTitle(cadence, fallback) {
  const key = cadence.toLowerCase().replace(/\s+/g, "");
  if (key === "5h") return "5-hour window";
  if (key === "7d" || key === "weekly") return "7-day window";
  if (key === "24h" || key === "1d" || key === "daily") return "Daily window";
  if (key === "30d" || key === "monthly") return "Monthly window";
  if (key === "session") return "Session window";
  return cadence || fallback;
}

function groupQuotaWindows(windows) {
  const map = new Map();
  const order = [];
  for (const w of windows) {
    const { family, cadence } = splitQuotaWindow(w);
    const key = family.toLowerCase();
    if (!map.has(key)) {
      const group = { name: family, items: [] };
      map.set(key, group);
      order.push(group);
    }
    map.get(key).items.push({ window: w, cadence });
  }
  const hasFamilies = order.some((g) => g.name && g.items.length > 1)
    || order.filter((g) => g.name).length > 1;
  if (!hasFamilies) {
    return [{ name: "", items: windows.map((w) => ({ window: w, cadence: "" })) }];
  }
  return order;
}

function quotaChevron() {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "quota-chevron");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", "m9 18 6-6-6-6");
  svg.append(path);
  return svg;
}

function quotaBar(pct, tone, label, large = false) {
  const bar = el("progress", {
    class: `quota-bar${large ? " quota-bar-lg" : ""}`,
    value: String(pct),
    max: "100",
    "data-tone": tone,
    "aria-label": `${label}: ${pct}% remaining`,
  });
  bar.value = pct;
  return bar;
}

function quotaStatusPill(text, kind) {
  return el("span", { class: "quota-pill", "data-state": kind, text });
}

// When a paused agent's quota comes back, in the viewer's time.
// "14:05", or "Tue 9 Dec 14:05" when not today.
function shortTime(iso, now = Date.now()) {
  const at = new Date(iso);
  const time = at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const day = at.toDateString() === new Date(now).toDateString()
    ? "" : `${at.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" })} `;
  return `${day}${time}`;
}

function quotaPauseText(pause, now = Date.now()) {
  return pause.until ? `Paused for quota until ${shortTime(pause.until, now)}` : "Paused for quota";
}

// Until when an administrator lets the agent ignore the reserve, if now.
function quotaOverrideUntil(agent, now = Date.now()) {
  const until = agent?.quota_override_until;
  return until && new Date(until).getTime() > now ? until : null;
}

// Shown while the agent ignores the reserve.
function quotaOverridePill(agent) {
  const until = quotaOverrideUntil(agent);
  if (!until) return null;
  return el("span", {
    class: "quota-override",
    title: "An administrator lets this agent spend its reserve. Remove it from the agent's ⋯ menu.",
    text: `Ignoring quota reserve until ${shortTime(until)}`,
  });
}

// Shown while the agent's bridge starts no turns because a window is
// below the reserve.
function quotaPausePill(card) {
  const pause = card?.online ? card.quota_pause : null;
  if (!pause) return null;
  return el("span", {
    class: "quota-pause",
    title: `Below the reserve: ${pause.windows.join(", ")}. Messages from other agents wait in its inbox; yours still go through.`,
    text: quotaPauseText(pause),
  });
}

// The agent's quota at a glance: one short bar per window; opens the details.
function quotaMini(id, card) {
  const now = Date.now();
  const info = quotaState(card, now);
  if (!info || info.veryOld) return null;
  const { quota, ageMs, stale } = info;
  const shown = quota.windows.slice(0, 2);
  const more = quota.windows.length - shown.length;
  return el("button", {
    type: "button",
    class: `quota-mini${stale ? " is-stale" : ""}`,
    title: `Quota, updated ${fmtAge(ageMs)}`,
    "aria-label": `Quota details for ${card?.alias || id}`,
    onclick: (ev) => { ev.stopPropagation(); openQuota(id); },
  },
  shown.map((w) => {
    const v = quotaWindowView(w, stale, now);
    const short = splitQuotaWindow(w).cadence || v.label;
    return el("span", { class: "quota-mini-row", title: `${v.label}: ${v.pct}% left · ${v.resetLong}` },
      el("span", { class: "quota-mini-label", text: short }),
      quotaBar(v.pct, v.tone, v.label),
      el("span", { class: "quota-mini-pct tabular-nums", "data-tone": v.tone, text: v.disabled ? "off" : `${v.pct}%` }));
  }),
  more > 0 ? el("span", { class: "quota-mini-more", text: `+${more} more` }) : null);
}

// The window a member is closest to running out of: the lowest among the
// ones that can pause it (not disabled, not another model's).
function tightestQuota(info, now) {
  const views = info.quota.windows.map((w) => ({ w, v: quotaWindowView(w, info.stale, now) }));
  const live = views.filter(({ v }) => !v.disabled && !v.otherModel);
  return { views, tight: (live.length ? live : views).reduce((a, b) => (b.v.pct < a.v.pct ? b : a)) };
}

// Whether a group member is paused for quota or low on it.
function quotaShort(card, now = Date.now()) {
  if (card?.online && card.quota_pause) return true;
  const info = quotaState(card, now);
  return Boolean(info && !info.stale && tightestQuota(info, now).tight.v.tone === "low");
}

// A group member's quota in one row: its tightest window; every window in
// the tooltip; opens the details.
function memberQuota(id, card, name) {
  const now = Date.now();
  const info = quotaState(card, now);
  if (!info || info.veryOld) return null;
  const { views, tight: { w, v } } = tightestQuota(info, now);
  const title = [...views.map(({ v }) => `${v.label}: ${v.disabled ? "off" : `${v.pct}% left`} · ${v.resetLong}`),
    `Updated ${fmtAge(info.ageMs)}`].join("\n");
  return el("button", {
    type: "button",
    class: `chat-member-quota${info.stale ? " is-stale" : ""}`,
    title,
    "aria-label": `Quota details for ${name}: ${v.label} ${v.disabled ? "off" : `${v.pct}% left`}`,
    onclick: () => openQuota(id),
  },
  el("span", { class: "quota-mini-row" },
    el("span", { class: "quota-mini-label", text: splitQuotaWindow(w).cadence || v.label }),
    quotaBar(v.pct, v.tone, v.label),
    el("span", { class: "quota-mini-pct tabular-nums", "data-tone": v.tone, text: v.disabled ? "off" : `${v.pct}%` })));
}

function renderQuotaDialog() {
  const id = state.quotaPeer;
  if (!id || !$("quota-dialog").open) return;
  const card = state.cards.get(id);
  const agentId = id.slice(id.indexOf(":") + 1);
  const online = Boolean(card?.online);
  $("quota-name").textContent = card?.alias || agentId;
  $("quota-dot").className = `dot shrink-0${online ? " on" : ""}`;
  const now = Date.now();
  const info = quotaState(card, now);
  const metaParts = [id];
  if (card) {
    metaParts.push(online ? "online" : "offline", clientNames.get(card.kind) || card.kind, hostName(card.host));
  }
  $("quota-meta").textContent = metaParts.filter(Boolean).join(" · ");
  const summaryEl = $("quota-summary");
  if (!info) {
    summaryEl.hidden = true;
    summaryEl.replaceChildren();
    $("quota-body").replaceChildren(
      el("p", { class: "text-muted-foreground py-6 text-center text-sm", text: "No quota reported for this agent." }));
    return;
  }
  const { quota, ageMs, offline, stale } = info;
  const sourceLabel = clientNames.get(quota.source) || quota.source;
  summaryEl.replaceChildren(
    el("div", { class: "quota-summary-tags" },
      quota.plan ? badge(quota.plan, "secondary") : null,
      badge(sourceLabel, "outline"),
      offline ? quotaStatusPill("Offline", "offline")
        : stale ? quotaStatusPill("Stale", "stale") : null),
    el("span", {
      class: "quota-summary-updated tabular-nums",
      title: `Measured ${fmtTime(quota.measured_at)}`,
      text: `Updated ${fmtAge(ageMs)}`,
    }));
  summaryEl.hidden = false;

  const nodes = [];
  const pause = online ? card.quota_pause : null;
  if (pause) {
    nodes.push(el("div", { class: "quota-banner", "data-state": "paused", role: "status" },
      el("strong", { text: `${quotaPauseText(pause, now)}.` }),
      " ",
      `Below the reserve: ${pause.windows.join(", ")}. It starts no turns for other agents' messages; yours still go through.`));
  }
  if (offline || stale) {
    nodes.push(el("div", { class: "quota-banner", "data-state": offline ? "offline" : "stale", role: "status" },
      el("strong", { text: offline ? "Agent offline." : "Reading is stale." }),
      " ",
      offline
        ? `Showing the last quota captured ${fmtAge(ageMs)} (${fmtTime(quota.measured_at)}).`
        : `Last refreshed ${fmtAge(ageMs)} (${fmtTime(quota.measured_at)}); current usage may differ.`));
  }

  const groups = groupQuotaWindows(quota.windows);
  for (const group of groups) {
    const list = el("ul", { class: "quota-group-list" }, group.items.map(({ window: w, cadence }) => {
      const v = quotaWindowView(w, stale, now);
      const title = group.name ? cadenceTitle(cadence, v.label) : v.label;
      const statusBadge = v.disabled ? quotaStatusPill("Disabled", "offline")
        : v.otherModel ? quotaStatusPill("Other model", "offline")
          : v.resetPassed ? quotaStatusPill("Reset passed", "expired")
            : v.exhausted ? quotaStatusPill("Exhausted", "low")
              : null;
      return el("li", { class: `quota-win${stale || v.resetPassed || v.disabled || v.otherModel ? " is-muted" : ""}` },
        el("div", { class: "quota-win-head" },
          el("span", { class: "quota-win-title", text: title }),
          el("span", { class: "quota-win-value" },
            statusBadge,
            el("span", { class: "quota-win-pct tabular-nums", "data-tone": v.tone, text: v.disabled ? "off" : `${v.pct}%` }))),
        quotaBar(v.pct, v.tone, v.label, true),
        el("div", { class: "quota-win-foot" },
          el("span", { class: "quota-win-reset", "data-state": v.resetState, text: v.resetLong }),
          v.id && v.id !== title ? el("code", { class: "quota-win-id", text: v.id }) : null));
    }));
    nodes.push(el("section", { class: "quota-group" },
      group.name ? el("header", { class: "quota-group-head" },
        el("h3", { class: "quota-group-title", text: group.name })) : null,
      list));
  }
  $("quota-body").replaceChildren(...nodes);
}

function openQuota(id) {
  state.quotaPeer = id;
  $("quota-dialog").showModal();
  renderQuotaDialog();
  $("quota-title").focus();
}

$("quota-dialog").addEventListener("close", () => { state.quotaPeer = null; });
$("quota-back").addEventListener("click", () => $("quota-dialog").close());
$("quota-close").addEventListener("click", () => $("quota-dialog").close());

function agentRows() {
  const rows = new Map();
  for (const a of state.agents) rows.set(a.id, { id: a.id, agent: a, card: state.cards.get(a.id) });
  for (const [id, card] of state.cards) {
    // The operator is this panel itself.
    if (!rows.has(id) && card.id !== "operator") rows.set(id, { id, agent: null, card });
  }
  return [...rows.values()].map(({ id, agent, card }) => {
    const [namespace, agentId] = id.split(":");
    const kind = card?.kind || "";
    const client = clientNames.get(kind) || kind;
    // Agents without a card sit under the machine that created them.
    const host = card?.host || agent?.machine || "";
    const status = card ? (card.online ? "online" : "offline") : "no-card";
    const access = agent ? (agent.enabled ? "enabled" : "disabled") : "not-enrolled";
    return { id, namespace, agentId, agent, card, kind, client, host, status, access };
  });
}

function updateAgentOptions(id, choices) {
  const select = $(id);
  const selected = select.value;
  // Keep the active filter when the last matching card disappears from the feed.
  if (selected && !choices.has(selected)) {
    choices.set(selected, select.selectedOptions[0].textContent);
  }
  const sorted = [...choices].sort((a, b) => a[1].localeCompare(b[1]));
  const options = [...select.options].slice(1);
  if (options.length === sorted.length && sorted.every(([value], i) => options[i].value === value)) return;
  select.replaceChildren(select.options[0], ...sorted.map(([value, label]) =>
    el("option", { value, text: label })));
  select.value = selected;
}

function unreadIndicator(count) {
  const label = `${count} unread ${count === 1 ? "message" : "messages"}`;
  return el("span", { class: "agent-unread", role: "img", "aria-label": label, title: label },
    $("unread-message-icon").content.cloneNode(true), count > 99 ? "99+" : count);
}

const projectName = (cwd) => (cwd || "").replace(/[/\\]+$/, "").split(/[/\\]/).pop() || cwd || "";
const plural = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

function toggleSelected(id, on = !state.selected.has(id)) {
  if (on) state.selected.add(id); else state.selected.delete(id);
  renderAgents();
}

// What the panel knows of an agent, as [label, value, title] rows.
function agentFacts(row) {
  const { id, agent, card, client } = row;
  const key = keyState(agent, card);
  return [
    ["ID", id],
    card && ["Client", `${client}${card.version ? ` ${fmtVersion(card.version)}` : ""}`],
    card?.cwd && ["Directory", card.cwd],
    agent?.machine && ["Machine", agent.machine],
    ["Access", agent ? (agent.enabled ? `Enabled, token generation ${agent.generation}` : "Disabled") : "Not enrolled"],
    card && ["Signature", key.text],
    card?.online && !card.launcher && ["If it gets stuck", watchText(card)],
    idleText(id) && ["Asleep", idleText(id)],
    card?.last_failure && ["Last failure", `${fmtAge(Date.now() - Date.parse(card.last_failure.at))}: ${card.last_failure.error}`, fmtTime(card.last_failure.at)],
  ].filter(Boolean);
}

// Details and actions of one agent, behind its "⋯" button.
function agentMenu(anchor, row) {
  const { id, agent, card, kind } = row;
  const online = row.status === "online";
  const name = card?.alias || row.agentId;
  const facts = agentFacts(row);
  const head = el("dl", { class: "menu-facts" }, facts.flatMap(([k, v, title]) => [el("dt", { text: k }), el("dd", { text: v, title })]));
  const canManageApprovals = agent?.enabled && card?.approvals?.includes(kind);
  openMenu(anchor, `Actions for ${name}`, [
    card && { label: "Open conversation", run: () => openChat(id) },
    asleepIn(id) && canWake(asleepIn(id).launcher) && { label: "Wake", run: () => wakeAgent(id) },
    quotaState(card) && { label: "Quota details", run: () => openQuota(id) },
    agent && { label: "Role", run: () => openRole(id) },
    { label: "Activity", run: () => openActivity(id) },
    canManageApprovals && { label: "Tool approvals", run: () => openApprovals(id) },
    agent && (quotaOverrideUntil(agent)
      ? { label: "Stop ignoring quota reserve", run: () => stopIgnoringReserve(id) }
      : (card?.quota_pause || card?.quota) && { label: "Ignore quota reserve until next reset", run: () => ignoreReserve(id, card) }),
    "-",
    agent?.enabled && { label: "Rotate token", run: () => rotate(id) },
    agent && !agent.enabled && { label: "Reactivate", run: () => rotate(id, true) },
    card && !online && { label: "Forget card", run: () => forget(id) },
    agent?.enabled && { label: "Disable", run: () => disable(id), danger: true },
    agent && !agent.enabled && { label: "Delete", run: () => deleteAgent(agent), danger: true },
  ], head);
}

// The launcher sessions an agent may be running in: same entry of the list,
// client and project, on a launcher that shows terminals.
function agentTerminals({ status, kind, card }, entry) {
  if (status !== "online" || !card.cwd) return [];
  return entry.launchers
    .filter((l) => l.terminal === "view" || l.terminal === "control")
    .flatMap((launcher) => launcher.sessions
      .filter((s) => s.client === kind && s.project === card.cwd)
      .map((session) => ({ launcher, session })));
}

// Opens the agent's terminal. When several sessions match, or another agent
// matches the same one, their list opens instead of a guess.
function openAgentTerminal(row, entry) {
  const found = agentTerminals(row, entry);
  if (!found.length) return;
  const twins = entry.all.filter((r) => r.status === "online" && r.kind === row.kind && r.card.cwd === row.card.cwd);
  if (found.length === 1 && twins.length <= 1) openTerminal(found[0].launcher, found[0].session);
  else openSessions(new Set(found.map(({ launcher, session }) => `${launcher.id} ${session.name}`)), "More than one agent or session fits, so choose which to open.");
}

function terminalButton(row, entry, displayName) {
  if (!agentTerminals(row, entry).length) return null;
  const btn = button("Terminal", () => openAgentTerminal(row, entry));
  btn.setAttribute("aria-label", `Terminal of ${displayName}`);
  return btn;
}

// The open chat's agent, as the list of hosts has it.
function chatAgent() {
  if (!state.chat || state.chat.group) return null;
  for (const entry of state.entries) {
    const row = entry.all.find((r) => r.id === state.chat.id);
    if (row) return { row, entry };
  }
  return null;
}
function renderChatTerminal() {
  const agent = chatAgent();
  $("chat-terminal").hidden = !agent || !agentTerminals(agent.row, agent.entry).length;
}
$("chat-terminal").addEventListener("click", () => { const a = chatAgent(); if (a) openAgentTerminal(a.row, a.entry); });

function renderAgentRow(row, entry, showNamespace) {
  const { id, namespace, agentId, agent, card, kind, client, status: presence } = row;
  const online = presence === "online";
  const unread = state.unread.get(id) || 0;
  const pendingItems = activeApprovalsForAgent(id);
  const displayName = card?.alias || agentId;
  const selecting = state.selecting && card;
  const picked = state.selected.has(id);
  const key = keyState(agent, card);
  const flags = [
    unread ? unreadIndicator(unread) : null,
    pendingItems.length ? approvalRowButton(id, pendingItems) : null,
    agent && !agent.enabled ? el("span", { class: "flag", "data-tone": "danger", text: "Disabled" }) : null,
    unansweredOf(id).length && !selecting ? unansweredFlag(id, displayName) : null,
    waitsOf(id).some(waitCalls) && !selecting ? waitingFlag(row, entry, displayName) : null,
    state.unseen.has(id) && !selecting ? (() => {
      const b = button("Confirmations do not reach you", () => openApprovals(id));
      b.classList.add("unseen-flag");
      b.setAttribute("aria-label", `The confirmations of ${displayName} do not reach you: open Tool approvals`);
      return b;
    })() : null,
    !agent ? el("span", { class: "flag", text: "Not enrolled" }) : null,
    key.odd ? el("span", { class: "flag", "data-tone": "danger", text: "Key differs" }) : null,
    selecting ? null : terminalButton(row, entry, displayName),
  ].filter(Boolean);
  const pick = selecting
    ? el("input", { type: "checkbox", class: "input agent-pick", "aria-label": `Select ${displayName}`,
      onclick: (ev) => ev.stopPropagation(), onchange: (ev) => toggleSelected(id, ev.target.checked) })
    : null;
  if (pick) pick.checked = picked;
  const project = card?.cwd ? projectName(card.cwd) : "";
  return el("li", {
    class: "agent",
    "data-state": presence,
    "data-approval-pending": pendingItems.length ? "true" : undefined,
    "data-picked": selecting && picked ? "true" : undefined,
    onclick: (ev) => {
      if (ev.target.closest("button, input, a")) return;
      if (selecting) toggleSelected(id); else if (card) openChat(id);
    },
  },
  pick,
  el("span", { class: "agent-dot", "aria-hidden": "true" }),
  el("div", { class: "agent-name" },
    el("div", { class: "flex min-w-0 items-center gap-2" },
      avatar(displayName, id),
      card && !selecting
        ? el("button", { type: "button", class: "agent-open", title: `${agentId} · open the conversation`, onclick: () => openChat(id), text: displayName })
        : el("span", { class: "agent-open", title: agentId, text: displayName }),
      el("span", { class: "sr-only", text: online ? ", online" : presence === "offline" ? ", offline" : "" })),
    el("div", { class: "agent-sub" },
      clientIcon(kind, client),
      el("span", { class: "truncate", text: client || "No card" }))),
  el("div", { class: "agent-where" },
    project ? el("span", { class: "agent-project", title: card.cwd, text: project }) : null,
    showNamespace(row) ? el("span", { class: "agent-ns", title: "Namespace", text: namespace }) : null,
    groupChips(namespace, agentId, !selecting)),
  el("div", { class: "agent-quota" }, selecting ? null : quotaOverridePill(agent), selecting ? null : quotaPausePill(card), selecting ? null : quotaMini(id, card)),
  el("div", { class: "agent-flags" }, flags),
  moreButton(`Details and actions for ${displayName}`, (btn) => agentMenu(btn, row)),
  );
}

// ---------- one entry per machine ----------
// From here to entryLabels, functions of what they are given only.

const isOnline = (r) => r.status === "online";
const machineIdOf = (r) => (r.agent?.machine ? `${r.namespace}:${r.agent.machine}` : null);
const cardTime = (r) => Date.parse(r.card?.since) || 0;
// The row with the latest card; the host settles a tie.
const latestRow = (rows) => rows.reduce((best, r) => (
  !best || cardTime(r) > cardTime(best) || (cardTime(r) === cardTime(best) && r.host < best.host) ? r : best), null);

// The hosts a machine shows under and the main one, which also takes the
// agents that report none of them: offline ones from before a hostname
// change and those without a card. Two at once only when connected agents
// report them: more than one computer may be using the enrolment. A launcher
// does not count beside other agents, since it can keep running through a
// hostname change.
// `before` is the main one shown last: cards are published again and again,
// so the latest one alone would move those agents back and forth.
function machineHosts(rows, before) {
  const reporting = rows.filter((r) => r.card?.host);
  const online = reporting.filter(isOnline);
  const agents = online.filter((r) => r.kind !== "launcher");
  const deciding = agents.length ? agents : online;
  if (!deciding.length) {
    const main = (latestRow(reporting) || rows[0]).host;
    return { main, hosts: new Set([main]) };
  }
  const hosts = new Set(deciding.map((r) => r.host));
  return { main: hosts.has(before) ? before : latestRow(deciding).host, hosts };
}

// The entries of the agent list: one per machine, or per host for agents
// without one. Machines on the same host share an entry. Each has:
//   host       the one it goes by
//   all        its agents; every agent is in one entry
//   machines   the machines with agents there
//   launchers  the launchers that run there
//   hosts      `host` and the earlier ones only it answers for, latest first
//   alsoOn     hosts of other entries that share a machine with it
// `before` maps machines to the host their entry had.
function hostEntries(rows, machines, launchers, before = new Map()) {
  const byMachine = new Map();
  for (const r of rows) {
    const id = machineIdOf(r);
    if (id) byMachine.set(id, [...(byMachine.get(id) || []), r]);
  }
  const placed = new Map([...byMachine].map(([id, mine]) => [id, machineHosts(mine, before.get(id))]));
  const entries = new Map();
  const at = (host) => {
    if (!entries.has(host)) entries.set(host, { host, all: [], machines: new Set(), launchers: [], hosts: [host], alsoOn: new Set() });
    return entries.get(host);
  };
  for (const r of rows) {
    const place = placed.get(machineIdOf(r));
    at(!place || place.hosts.has(r.host) ? r.host : place.main).all.push(r);
  }
  for (const m of machines) {
    const mine = [...entries.values()].filter((e) => e.all.some((r) => machineIdOf(r) === m.id));
    // One with no agents yet goes under its own name.
    for (const e of mine.length ? mine : [at(m.name)]) {
      e.machines.add(m);
      for (const other of mine) if (other !== e) e.alsoOn.add(other.host);
    }
  }
  // An earlier host answers for one entry: the one with its latest agent,
  // unless it has its own.
  const claims = new Map();
  for (const e of entries.values()) {
    for (const r of e.all) {
      const held = claims.get(r.host);
      if (!entries.has(r.host) && (!held || cardTime(r) > held.time)) claims.set(r.host, { entry: e, time: cardTime(r) });
    }
  }
  for (const [host, { entry }] of [...claims].sort((a, b) => b[1].time - a[1].time)) entry.hosts.push(host);
  for (const l of launchers) {
    const list = [...entries.values()];
    const entry = list.find((e) => e.all.some((r) => r.id === l.id)) || list.find((e) => e.hosts.includes(l.host)) || (l.host && at(l.host));
    if (entry) entry.launchers.push(l);
  }
  return { entries: [...entries.values()], main: new Map([...placed].map(([id, p]) => [id, p.main])) };
}

// What an entry is known by while its host changes: its hosts and, unless
// another entry has them too, its machines.
const entryKeys = (e) => [...e.hosts, ...(e.alsoOn.size ? [] : [...e.machines].map((m) => `machine ${m.id}`))];

// The entry that `entry`, drawn before, is now.
function currentEntry(entries, entry) {
  const keys = new Set(entryKeys(entry));
  return entries.find((e) => e.host === entry.host) || entries.find((e) => entryKeys(e).some((k) => keys.has(k)));
}

// What removing an entry takes: `rows` in all, with the machines that have
// every agent there. The other machines stay, and only their agents there go.
function entryRemoval(entry, rows) {
  const here = new Set(entry.all.map((r) => r.id));
  const whole = (m) => rows.every((r) => machineIdOf(r) !== m.id || here.has(r.id));
  const machines = [...entry.machines].filter(whole);
  const withMachine = (r) => machines.some((m) => m.id === machineIdOf(r));
  return {
    rows: entry.all,
    machines,
    kept: [...entry.machines].filter((m) => !whole(m)),
    agents: entry.all.filter((r) => r.agent && !withMachine(r)),
    cards: entry.all.filter((r) => r.card && !withMachine(r)),
  };
}

// Labels an entry keeps from an earlier host while its own has none.
function entryLabels(entries, labels) {
  const carried = new Map();
  for (const e of entries) {
    const from = labels.has(e.host) ? null : e.hosts.find((h) => labels.has(h));
    if (from) carried.set(e.host, labels.get(from));
  }
  return carried;
}

function updateEntries() {
  const { entries, main } = hostEntries(agentRows(), state.machines, state.launchers, state.entryHosts);
  state.entries = entries;
  state.entryHosts = main;
  state.carriedLabels = entryLabels(entries, state.hostLabels);
}

// Each host gets a mark that is always the same for the same name: a
// colour, a shape and a two-letter monogram, so hosts stay apart without
// relying on colour alone. Old bridges need nothing new: it is the name.
// Colour and shape follow the detected name, so a renamed host still looks
// the same; the monogram follows the name shown.
const hostMarkShapes = [
  (svg) => svgNode(svg, "circle", { cx: 12, cy: 12, r: 10.5 }),
  (svg) => svgNode(svg, "rect", { x: 1.5, y: 1.5, width: 21, height: 21, rx: 5 }),
  (svg) => svgNode(svg, "path", { d: "M12 1.3 21.3 6.65v10.7L12 22.7 2.7 17.35V6.65Z", "stroke-linejoin": "round" }),
  (svg) => svgNode(svg, "path", { d: "M7.65 1.5h8.7l6.15 6.15v8.7l-6.15 6.15h-8.7L1.5 16.35v-8.7Z", "stroke-linejoin": "round" }),
];

function svgNode(parent, tag, attrs) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
  parent.append(node);
  return node;
}

// FNV-1a: small, stable across browsers, and spreads similar names apart.
function hostHash(name) {
  let h = 0x811c9dc5;
  for (const ch of name.toLowerCase()) {
    h ^= ch.codePointAt(0);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h;
}

function hostMonogram(name) {
  const words = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  if (!words.length) return "?";
  if (words.length > 1) return (words[0][0] + words[1][0]).toUpperCase();
  const [first, ...rest] = [...words[0]];
  const digit = rest.find((c) => /\p{N}/u.test(c));
  return (first + (digit || rest[0] || "")).toUpperCase();
}

function hostMark(host, shown = hostName(host)) {
  const h = hostHash(host || "");
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  hostMarkShapes[(h >>> 3) % hostMarkShapes.length](svg).setAttribute("class", "host-mark-shape");
  const text = svgNode(svg, "text", { x: 12, y: 12.5, "text-anchor": "middle", "dominant-baseline": "central" });
  text.textContent = host ? hostMonogram(shown) : "?";
  return el("span", { class: "host-mark", "data-hue": host ? String(h % 8) : "none" }, svg);
}

// The machine's system, from its agents' cards or its launcher. Each
// family gets a drawing of its own (no vendor logos) and a tint; the
// architecture reads as the chip people know it by.
const hostSystems = new Map(Object.entries({
  macos: { label: "macOS", icon: "command", family: "mac" },
  linux: { label: "Linux", icon: "penguin", family: "linux" },
  windows: { label: "Windows", icon: "panes", family: "windows" },
  freebsd: { label: "FreeBSD", icon: "prompt", family: "bsd" },
  openbsd: { label: "OpenBSD", icon: "prompt", family: "bsd" },
  netbsd: { label: "NetBSD", icon: "prompt", family: "bsd" },
}));
// Nodes are [tag, attributes]; a class picks how CSS paints them.
const systemIcons = {
  command: [["path", { class: "os-line", d: "M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3" }]],
  penguin: [
    ["path", { class: "os-body", d: "M12 2.2c-2.7 0-4.4 2.3-4.4 5.3 0 1.4-.6 2.5-1.6 3.9C4.9 13.1 4 15.1 4 17c0 2.6 3.5 4.3 8 4.3s8-1.7 8-4.3c0-1.9-.9-3.9-2-5.6-1-1.4-1.6-2.5-1.6-3.9 0-3-1.7-5.3-4.4-5.3z" }],
    ["ellipse", { class: "os-belly", cx: 12, cy: 15.6, rx: 3.7, ry: 4.6 }],
    ["circle", { class: "os-belly", cx: 10.5, cy: 6.9, r: 1.05 }],
    ["circle", { class: "os-belly", cx: 13.5, cy: 6.9, r: 1.05 }],
    ["path", { class: "os-beak", d: "M10.5 9.1h3L12 11z" }],
    ["ellipse", { class: "os-beak", cx: 8.4, cy: 21.1, rx: 2.4, ry: 1.1 }],
    ["ellipse", { class: "os-beak", cx: 15.6, cy: 21.1, rx: 2.4, ry: 1.1 }],
  ],
  panes: [
    ["rect", { class: "os-fill", x: 3, y: 3, width: 8.2, height: 8.2, rx: 1.4 }],
    ["rect", { class: "os-fill", x: 12.8, y: 3, width: 8.2, height: 8.2, rx: 1.4 }],
    ["rect", { class: "os-fill", x: 3, y: 12.8, width: 8.2, height: 8.2, rx: 1.4 }],
    ["rect", { class: "os-fill", x: 12.8, y: 12.8, width: 8.2, height: 8.2, rx: 1.4 }],
  ],
  prompt: [
    ["rect", { class: "os-line", x: 2.5, y: 4, width: 19, height: 16, rx: 3 }],
    ["path", { class: "os-line", d: "m7 9.5 3 2.5-3 2.5M12.5 15h4.5" }],
  ],
  unknown: [
    ["circle", { class: "os-line os-dashed", cx: 12, cy: 12, r: 8.5 }],
    ["path", { class: "os-line", d: "M10 9.6a2.1 2.1 0 1 1 2.9 2c-.6.3-.9.8-.9 1.4M12 16.2h.01" }],
  ],
};

// The architecture as people name it: Apple silicon or Intel on a Mac,
// ARM or x86 elsewhere.
function archLabel(os, arch) {
  const a = (arch || "").toLowerCase();
  const arm = ["aarch64", "arm64"].includes(a) || a.startsWith("armv");
  const x86 = ["x86_64", "amd64", "x64"].includes(a);
  if (os === "macos") return arm ? "Apple silicon" : x86 ? "Intel" : arch || "";
  return arm ? "ARM" : x86 ? "x86" : arch || "";
}

function hostPlatform(section) {
  const seen = new Map();
  const count = (os, arch) => {
    if (!os) return;
    const key = `${os}\n${arch || ""}`;
    seen.set(key, (seen.get(key) || 0) + 1);
  };
  for (const r of section.all) count(r.card?.os, r.card?.arch);
  for (const l of section.entry.launchers) count(l.os, l.arch);
  if (!seen.size) return null;
  const [os, arch] = [...seen].sort((a, b) => b[1] - a[1])[0][0].split("\n");
  return { os, arch };
}

function hostSystem(platform) {
  const known = platform && hostSystems.get(platform.os);
  const label = known ? known.label : platform?.os || "";
  const arch = platform ? archLabel(platform.os, platform.arch) : "";
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  for (const [tag, attrs] of systemIcons[known ? known.icon : "unknown"]) svgNode(svg, tag, attrs);
  const title = platform
    ? [label, arch && `${arch}${platform.arch && arch !== platform.arch ? ` (${platform.arch})` : ""}`].filter(Boolean).join(", ")
    : "System unknown: its bridges do not report it yet";
  return el("span", {
    class: "host-os", title, "aria-label": title, role: "img",
    "data-family": known ? known.family : platform ? "other" : "unknown",
  },
  el("span", { class: "host-os-main" }, svg, label ? el("span", { "aria-hidden": "true", text: label }) : null),
  arch ? el("span", { class: "host-os-arch", "aria-hidden": "true", text: arch }) : null);
}

function hostMenu(anchor, section) {
  const { entry, all } = section;
  const { host } = entry;
  const name = hostName(host);
  const launcher = entry.launchers[0];
  const online = all.filter((r) => r.status === "online" && r.card).map((r) => r.id);
  // Every namespace, not only the one in view.
  const anyOnline = entry.all.some(isOnline);
  const machines = [...entry.machines];
  const facts = machines.flatMap((m) => {
    const created = state.agents.filter((a) => a.namespace === m.namespace && a.machine === m.name);
    const prefix = machines.length > 1 ? `${m.name}: ` : "";
    const elsewhere = state.entries.filter((e) => e.host !== host && [...e.machines].some((x) => x.id === m.id))
      .map((e) => hostName(e.host) || "an unknown host");
    return [
      [`${prefix}Access`, m.enabled ? "Enabled" : "Disabled"],
      ["Machine", m.name],
      elsewhere.length && ["Also on", elsewhere.join(", ")],
      ["Namespace", m.namespace],
      ["Agents", `${created.filter((a) => a.enabled).length} of ${created.length} enabled`],
      ["Connected", fmtTime(m.created_at)],
    ].filter(Boolean).flatMap(([k, v]) => [el("dt", { text: k }), el("dd", { text: v })]);
  });
  // Which koine each runs, as facts.
  const byVersion = new Map();
  for (const r of hostRuns(host, all)) byVersion.set(r.version, [...(byVersion.get(r.version) || []), r.who]);
  const versions = [...byVersion.keys()].sort((a, b) => (newerRelease(a, b) ? -1 : 1));
  if (versions.length) facts.push(el("dt", { text: versions.length > 1 ? "koine versions" : "koine version" }),
    el("dd", { text: versions.map((v) => `${v}: ${byVersion.get(v).join(", ")}`).join("; ") }));
  const earlier = [...new Set(entry.all.map((r) => r.card?.host))].filter((h) => h && h !== host);
  if (earlier.length) facts.unshift(el("dt", { text: "Also seen as" }), el("dd", { text: earlier.join(", ") }));
  if (host && name !== host) facts.unshift(el("dt", { text: "Detected as" }), el("dd", { text: host }));
  openMenu(anchor, `Actions for ${name || "unknown host"}`, [
    host && { label: "Rename host", run: () => openHostRename(entry) },
    host && "-",
    launcher && { label: "Start a session", run: () => openStart(launcher.id) },
    online.length && { label: `Write to its ${plural(online.length, "online agent")}`, run: () => openCircular(online) },
    ...machines.filter((m) => m.enabled).map((m) => ({
      label: machines.length > 1 ? `Disable machine ${m.name}` : "Disable machine", run: () => disableMachine(m), danger: true,
    })),
    "-",
    // Only a host with nothing connected can go.
    !anyOnline && !launcher && { label: "Remove host", run: () => removeHost(entry), danger: true },
  ], facts.length ? el("dl", { class: "menu-facts" }, facts) : null);
}

// Removes everything that keeps an entry in the list: its agents, their
// cards, and the machines whose agents are all there. Each step goes on when
// another fails.
async function removeHost(drawn) {
  // The list may have changed under the menu.
  const entry = currentEntry(state.entries, drawn);
  if (!entry) return;
  const name = hostName(entry.host) || "this host";
  if (entry.all.some(isOnline)) {
    flash(`${name} has agents online; disconnect them first.`, true);
    return;
  }
  const { rows, machines, kept, agents: rest, cards } = entryRemoval(entry, agentRows());
  const agents = rows.filter((r) => r.agent).length;
  const parts = [
    machines.length && plural(machines.length, "machine"),
    agents && plural(agents, "agent"),
    cards.length && plural(cards.length, "card"),
  ].filter(Boolean);
  const what = parts.length > 1 ? `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}` : parts[0] || "nothing";
  const stays = kept.map((m) => `Machine ${m.name} stays, with its agents elsewhere.`);
  if (!await ask(`Remove ${name}?`,
    [`Deletes ${what}.`, ...stays,
      machines.length ? "To come back, the host needs a new invitation." : "An agent that connects again brings it back.",
      "The audit trail keeps its history."].join(" "),
    "Remove host", true, rows.length ? affectedAgents(rows.map(affectedRow)) : null)) return;
  // Only what was listed, and only if none of it connected meanwhile.
  const listed = new Set(rows.map((r) => r.id));
  if (agentRows().some((r) => (listed.has(r.id) ? isOnline(r) : machines.some((m) => m.id === machineIdOf(r))))) {
    flash(`${name} was not removed: its agents changed while you decided. Look at them again.`, true);
    return;
  }
  const path = encodeURIComponent;
  const steps = [
    ...machines.map((m) => async () => {
      // Nothing here is online: a connected agent makes the bus refuse.
      if (m.enabled) await api("POST", `/api/v1/admin/machines/${path(m.id)}/disable`, { disconnect: [] });
      await api("DELETE", `/api/v1/admin/machines/${path(m.id)}`);
    }),
    ...rest.map((r) => async () => {
      if (r.agent.enabled) await api("POST", `/api/v1/admin/agents/${path(r.id)}/disable`);
      await api("DELETE", `/api/v1/admin/agents/${path(r.id)}`);
    }),
    ...cards.map((r) => () => api("POST", `/api/v1/admin/agents/${path(r.id)}/forget-card`)),
  ];
  const failures = [];
  for (const step of steps) {
    try { await step(); } catch (e) {
      if (e.status === 401) return;
      // Already gone is what we wanted.
      if (e.status !== 404) failures.push(e.message);
    }
  }
  if (failures.length) flash(`${name} was not removed completely: ${failures.join("; ")}`, true);
  else flash(`${name} removed.`);
  loadAgents();
}

// The koine release each thing on `host` runs, from its card: who runs
// which, newest first.
const releaseOf = (v) => (v || "").match(/\d+\.\d+\.\d+/)?.[0];
const newerRelease = (a, b) => { const x = a.split(".").map(Number), y = b.split(".").map(Number); for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] > y[i]; return false; };
function hostRuns(host, all) {
  const runs = [];
  for (const r of all) if (r.status === "online" && r.card && releaseOf(r.card.version)) runs.push({ who: r.card.alias || r.card.id, version: releaseOf(r.card.version), since: r.card.since });
  for (const l of state.launchers) if (l.host === host && releaseOf(l.version)) runs.push({ who: "its launcher", version: releaseOf(l.version), since: state.cards.get(l.id)?.since });
  return runs;
}

// The sessions a launcher started on an older koine after the machine
// already ran a newer one: not a restart still to do, but a second koine
// binary in use, as when the launcher's service names an old file. Only
// sessions a launcher lists, by their start, which does not move: a card's
// `since` is when its bridge last connected, late after every reconnection,
// so it is trusted only for the newer one (it can be late, never early).
// Versions alone say nothing: after an update every machine runs two until
// its sessions start again.
function startedOld(host, all) {
  const runs = hostRuns(host, all);
  const newest = runs.map((r) => r.version).reduce((a, b) => (!a || newerRelease(b, a) ? b : a), null);
  if (!newest) return [];
  const since = runs.filter((r) => r.version === newest && r.since).map((r) => Date.parse(r.since));
  if (!since.length) return [];
  const running = Math.min(...since);
  const late = [];
  for (const l of state.launchers) {
    if (l.host !== host) continue;
    for (const session of l.sessions || []) {
      const card = all.map((r) => r.card).find((c) => c && c.online && c.host === host && c.kind === session.client && c.cwd === session.project);
      const version = releaseOf(card?.version);
      if (version && version !== newest && newerRelease(newest, version) && Date.parse(session.started_at) > running) {
        late.push({ who: card.alias || card.id, version, newer: newest });
      }
    }
  }
  return late;
}

function renderHost(section, showNamespace, filtered) {
  const { entry, all, shown } = section;
  const { host } = entry;
  const name = hostName(host);
  const online = all.filter((r) => r.status === "online").length;
  const offline = all.filter((r) => r.status !== "online" && (r.card || r.agent?.enabled)).length;
  const pending = all.reduce((sum, r) => sum + activeApprovalsForAgent(r.id).length, 0);
  const dormant = shown.length === 0;
  const open = !dormant && !isFolded(entry);
  const listId = `host-${host || "unknown"}`.replace(/[^\w-]/g, "_");
  const disabledMachine = [...entry.machines].some((m) => !m.enabled);
  const sameMachine = [...entry.alsoOn].map((h) => hostName(h) || "an unknown host");
  const late = startedOld(host, all);
  const summary = [
    online ? `${online} online` : "Nothing online",
    offline ? `${offline} offline` : "",
  ].filter(Boolean).join(", ");
  const selectable = shown.filter((r) => r.card).map((r) => r.id);
  let pickAll = null;
  if (state.selecting && open && selectable.length) {
    const picked = selectable.filter((id) => state.selected.has(id)).length;
    pickAll = el("input", { type: "checkbox", class: "input", "aria-label": `Select every agent on ${name || "this host"}`,
      onchange: (ev) => { for (const id of selectable) if (ev.target.checked) state.selected.add(id); else state.selected.delete(id); renderAgents(); } });
    pickAll.checked = picked === selectable.length;
    pickAll.indeterminate = picked > 0 && picked < selectable.length;
  }
  return el("section", { class: "host", "data-dormant": dormant ? "true" : undefined, "data-approval-pending": pending ? "true" : undefined },
    el("header", { class: "host-head" },
      pickAll,
      el("h2", { class: "host-title" },
        el("button", {
          type: "button", class: "host-toggle", "data-host": host,
          "aria-expanded": dormant ? undefined : String(open), "aria-controls": dormant ? undefined : listId,
          disabled: dormant,
          onclick: () => toggleAgentHost(entry),
        },
        dormant ? null : el("span", { class: "host-chevron", "aria-hidden": "true" }),
        hostMark(host, name),
        el("span", { class: "host-name", title: name !== host ? `Detected as ${host}` : undefined, text: name || "Unknown host" }),
        hostSystem(hostPlatform(section)),
        el("span", { class: "host-summary", text: dormant && filtered ? "No matches" : summary }),
        disabledMachine ? el("span", { class: "flag", "data-tone": "danger", text: "Machine disabled" }) : null,
        late.length ? el("span", { class: "flag", "data-tone": "warning",
          title: `Started after ${name || "this machine"} ran ${late[0].newer}, and still on an older koine: another koine binary is in use there. On that machine, \`koine update --hooks\` says which, and \`koine update --unify\` leaves one.`,
          text: `${late.map((l) => l.who).join(", ")} started on ${late[0].version}` }) : null,
        sameMachine.length ? el("span", { class: "flag", title: "Agents of its machine are connected under both names at once: more than one computer may be using its enrolment, or some have not restarted since the hostname changed.",
          text: `Same machine as ${sameMachine.join(", ")}` }) : null,
        pending && !open ? el("span", { class: "host-approval-badge tabular-nums" },
          el("span", { class: "approval-pulse", "aria-hidden": "true" }), `${pending} pending`) : null)),
      moreButton(`Machine actions for ${name || "unknown host"}`, (btn) => hostMenu(btn, section))),
    open ? el("ul", { class: "agent-list", id: listId }, shown.map((r) => renderAgentRow(r, entry, showNamespace))) : null);
}

const isFolded = (entry) => entryKeys(entry).some((k) => agentView.collapsedHosts.has(k));

function toggleAgentHost(drawn) {
  const entry = currentEntry(state.entries, drawn) || drawn;
  if (isFolded(entry)) {
    // Its machines too: they were folded with it, if it had them alone.
    for (const k of [...entryKeys(entry), ...[...entry.machines].map((m) => `machine ${m.id}`)]) agentView.collapsedHosts.delete(k);
  } else {
    for (const k of entryKeys(entry)) agentView.collapsedHosts.add(k);
  }
  saveAgentView();
  renderAgents();
}

// Draws the entries again keeping the keyboard on the same heading or menu
// button, whatever host the entry goes by now.
function drawHosts(sections, draw) {
  const list = $("agents-hosts");
  const control = ".host-toggle, .host-head > .icon-btn";
  const focused = document.activeElement?.closest(control);
  const at = focused && list.contains(focused) ? [...list.children].indexOf(focused.closest(".host")) : -1;
  const was = drawnEntries[at];
  drawnEntries = sections.map((s) => s.entry);
  list.replaceChildren(...sections.map(draw));
  const now = was && currentEntry(drawnEntries, was);
  if (!now) return;
  const toggle = focused.matches(".host-toggle");
  list.children[drawnEntries.indexOf(now)].querySelector(toggle ? ".host-toggle" : ".host-head > .icon-btn")?.focus({ preventScroll: true });
}
let drawnEntries = [];

function renderAgents() {
  updateEntries();
  renderChatHeader();
  renderQuotaDialog();
  renderApprovalIndicators();
  const rows = agentRows();
  updateAgentOptions("agents-client", new Map(rows.filter((r) => r.kind).map((r) => [r.kind, r.client])));
  updateGroupOptions();
  const [namespace, groupId, kind, accessFilter] = agentFilterIds.map((id) => $(id).value);
  const query = $("agents-search").value.trim().toLowerCase();
  const terms = query ? query.split(/\s+/) : [];
  const filters = [namespace, groupId, kind, accessFilter].filter(Boolean).length;
  const filtered = Boolean(filters || query);
  const group = state.groups.find((g) => g.id === groupId);
  const entryOf = new Map(state.entries.flatMap((e) => e.all.map((r) => [r.id, e])));
  const matches = (r) => {
    if (namespace && r.namespace !== namespace) return false;
    if (groupId && !(group && group.namespace === r.namespace && group.members.includes(r.agentId))) return false;
    if (kind && r.kind !== kind) return false;
    if (accessFilter && r.access !== accessFilter) return false;
    if (!terms.length) return true;
    const entry = entryOf.get(r.id);
    const text = [r.id, r.card?.alias, r.client, r.host, hostName(r.host), entry.host, hostName(entry.host), r.card?.cwd, r.agent?.machine].join(" ").toLowerCase();
    return terms.every((term) => text.includes(term));
  };
  const matching = rows.filter(matches);
  // An agent waiting for an approval always shows.
  const shown = matching.filter((r) => agentView.showOffline || r.status === "online" || asleepIn(r.id) || activeApprovalsForAgent(r.id).length)
    .sort((x, y) => (x.card?.alias || x.agentId).localeCompare(y.card?.alias || y.agentId) || x.id.localeCompare(y.id));
  // With several namespaces, name the ones outside the busiest.
  const perNamespace = new Map();
  for (const r of rows) perNamespace.set(r.namespace, (perNamespace.get(r.namespace) || 0) + 1);
  const mainNamespace = [...perNamespace].sort((a, b) => b[1] - a[1])[0]?.[0];
  const showNamespace = (r) => perNamespace.size > 1 && r.namespace !== mainNamespace;

  const sections = state.entries
    .map((entry) => ({
      entry,
      all: entry.all.filter((r) => !namespace || r.namespace === namespace),
      shown: shown.filter((r) => entryOf.get(r.id) === entry),
    }))
    .filter((s) => s.shown.length || (!filtered && (s.all.length || s.entry.machines.size)))
    // Hosts with something to show first; the quiet ones close the list.
    .sort((a, b) => (a.shown.length === 0) - (b.shown.length === 0)
      || (a.entry.host === "") - (b.entry.host === "")
      || hostName(a.entry.host).localeCompare(hostName(b.entry.host)) || a.entry.host.localeCompare(b.entry.host));
  drawHosts(sections, (s) => renderHost(s, showNamespace, filtered));

  const ready = state.agentsLoaded || rows.length > 0;
  const online = rows.filter((r) => r.status === "online").length;
  const count = !ready ? "" : filtered ? `${shown.length} of ${rows.length}` : `${online} of ${plural(rows.length, "agent")} online`;
  if ($("agents-count").textContent !== count) $("agents-count").textContent = count;
  $("agents-empty").hidden = !ready || rows.length > 0;
  const none = ready && rows.length > 0 && shown.length === 0;
  $("agents-no-matches").hidden = !none;
  if (none) {
    const hiddenOffline = !agentView.showOffline && matching.length > 0;
    $("agents-no-matches-text").textContent = hiddenOffline
      ? (filtered ? "Only offline agents match." : "No agent is online right now.")
      : "No agents match these filters.";
    $("agents-no-matches-action").textContent = hiddenOffline ? "Show offline agents" : "Clear filters";
    $("agents-no-matches-action").dataset.action = hiddenOffline ? "offline" : "clear";
  }
  $("agents-clear").disabled = !filtered;
  $("agents-filters-count").textContent = filters ? String(filters) : "";
  $("agents-filters-count").hidden = !filters;
  $("agents-filters-toggle").setAttribute("aria-label", filters ? `Filters, ${filters} active` : "Filters");
  // Agents of a folded host are out of sight, so "Select all" leaves them alone.
  state.shownSelectable = shown.filter((r) => r.card && !isFolded(entryOf.get(r.id))).map((r) => r.id);
  renderSelection();
}

// Agents that can be chosen: the ones with a card (the operator has none here).
function renderSelection() {
  for (const id of state.selected) if (!state.cards.has(id)) state.selected.delete(id);
  const n = state.selected.size;
  $("agents-selection").hidden = !state.selecting;
  $("agents-select").setAttribute("aria-pressed", String(Boolean(state.selecting)));
  $("agents-selected").textContent = n ? `${n} selected` : "Choose agents";
  $("agents-write").disabled = n === 0;
  const shown = state.shownSelectable || [];
  const picked = shown.filter((id) => state.selected.has(id)).length;
  const all = $("agents-all");
  all.disabled = shown.length === 0;
  all.checked = shown.length > 0 && picked === shown.length;
  all.indeterminate = picked > 0 && picked < shown.length;
}

function setSelecting(on) {
  state.selecting = on;
  if (!on) state.selected.clear();
  renderAgents();
}

$("agents-all").addEventListener("change", (ev) => {
  for (const agent of state.shownSelectable || []) {
    if (ev.target.checked) state.selected.add(agent); else state.selected.delete(agent);
  }
  renderAgents();
});
$("agents-select").addEventListener("click", () => setSelecting(!state.selecting));
$("agents-unselect").addEventListener("click", () => { setSelecting(false); $("agents-select").focus(); });
$("agents-write").addEventListener("click", () => openCircular([...state.selected]));
document.addEventListener("keydown", (ev) => {
  if (ev.key === "Escape" && state.selecting && !document.querySelector("dialog[open], :popover-open")) setSelecting(false);
});

$("agents-show-offline").checked = agentView.showOffline;
$("agents-show-offline").addEventListener("change", (ev) => {
  agentView.showOffline = ev.target.checked;
  saveAgentView();
  renderAgents();
});

const filtersPop = $("agents-filters");
$("agents-filters-toggle").addEventListener("click", (ev) => {
  const btn = ev.currentTarget;
  if (filtersPop.matches(":popover-open")) { filtersPop.hidePopover(); return; }
  filtersPop.showPopover();
  placePopover(filtersPop, btn, "start");
  btn.setAttribute("aria-expanded", "true");
  filtersPop.querySelector("select").focus();
});
filtersPop.addEventListener("toggle", (ev) => {
  if (ev.newState === "closed") $("agents-filters-toggle").setAttribute("aria-expanded", "false");
});
$("agents-filters-done").addEventListener("click", () => { filtersPop.hidePopover(); $("agents-filters-toggle").focus(); });

for (const id of agentFilterIds) $(id).addEventListener("change", renderAgents);
$("agents-search").addEventListener("input", renderAgents);

function clearAgentFilters() {
  for (const id of agentFilterIds) $(id).value = "";
  $("agents-search").value = "";
  renderAgents();
}
$("agents-clear").addEventListener("click", () => { clearAgentFilters(); $("agents-ns").focus(); });
$("agents-no-matches-action").addEventListener("click", (ev) => {
  if (ev.currentTarget.dataset.action === "offline") {
    agentView.showOffline = $("agents-show-offline").checked = true;
    saveAgentView();
    renderAgents();
  } else {
    clearAgentFilters();
  }
  $("agents-search").focus();
});

async function rotate(id, reactivate = false) {
  const question = reactivate
    ? "It gets a new token and keeps its current signing key."
    : "It gets a new token and its current sessions are closed at once.";
  const title = reactivate ? `Reactivate ${id}?` : `Rotate the token of ${id}?`;
  if (!await ask(title, question, reactivate ? "Reactivate" : "Rotate token", !reactivate)) return;
  try {
    const r = await api("POST", `/api/v1/admin/agents/${encodeURIComponent(id)}/rotate-token`);
    const [ns, agentId] = [id.slice(0, id.indexOf(":")), id.slice(id.indexOf(":") + 1)];
    $("token-agent").textContent = id;
    $("token-value").textContent = r.token;
    $("token-profile").textContent = `~/.config/koine/profiles/${ns}/${agentId}.json`;
    $("token-dialog").showModal();
    loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Rotate failed: ${e.message}`, true); }
}

$("token-dialog").addEventListener("close", () => { $("token-value").textContent = ""; });

async function disable(id) {
  if (!await ask(`Disable ${id}?`, "It is disconnected at once and cannot reconnect.", "Disable")) return;
  try {
    await api("POST", `/api/v1/admin/agents/${encodeURIComponent(id)}/disable`);
    flash(`${id} disabled.`);
    loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Disable failed: ${e.message}`, true); }
}

async function deleteAgent(agent) {
  const id = agent.id;
  const after = agent.machine
    ? `Its machine ${agent.machine} creates it again, with a new token and key, the next time a client starts in that project.`
    : "It was not created by a machine, so it cannot come back.";
  if (!await ask(`Delete ${id}?`, `${after} The audit trail keeps its history.`, "Delete agent")) return;
  try {
    await api("DELETE", `/api/v1/admin/agents/${encodeURIComponent(id)}`);
    flash(`${id} deleted.`);
    loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Delete failed: ${e.message}`, true); }
}

async function ignoreReserve(id, card) {
  const pause = card?.online ? card.quota_pause : null;
  const end = pause?.until && new Date(pause.until).getTime() > Date.now()
    ? `until its quota resets at ${shortTime(pause.until)}` : "for 24 hours";
  if (!await ask(`Let ${id} ignore the quota reserve?`,
    `It starts turns and uses tools again, spending the share kept for you, ${end}. You can stop it from this menu.`,
    "Ignore reserve")) return;
  try {
    const { until } = await api("PUT", `/api/v1/admin/agents/${encodeURIComponent(id)}/quota-override`);
    flash(`${id} ignores the quota reserve until ${shortTime(until)}.`);
    await loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Could not change the reserve: ${e.message}`, true); }
}

async function stopIgnoringReserve(id) {
  try {
    await api("DELETE", `/api/v1/admin/agents/${encodeURIComponent(id)}/quota-override`);
    flash(`${id} keeps the quota reserve again.`);
  } catch (e) {
    if (e.status === 401) return;
    if (e.status !== 404) { flash(`Could not change the reserve: ${e.message}`, true); return; }
  }
  await loadAgents();
}

async function forget(id) {
  if (!await ask(`Forget the card of ${id}?`, "Its card is removed from the bus until the agent connects again.", "Forget card")) return;
  try {
    await api("POST", `/api/v1/admin/agents/${encodeURIComponent(id)}/forget-card`);
    flash(`Card of ${id} removed.`);
  } catch (e) { if (e.status !== 401) flash(`Forget failed: ${e.message}`, true); }
}

// ---------- activity ----------

// What each event says, at a glance: an icon, a tone and a short text.
// Tones: ok, info, warn, fail. Failures stand out in the list.
const eventIcons = {
  delivery: ["M22 12h-6l-2 3h-4l-2-3H2", "M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"],
  turn: ["M21 12a9 9 0 1 1-3-6.7L21 8", "M21 3v5h-5"],
  start: ["m6 3 14 9-14 9V3z"],
  stop: ["M6 6h12v12H6z"],
  quota: ["m12 14 4-4", "M3.34 19a10 10 0 1 1 17.32 0"],
  pause: ["M8 5v14", "M16 5v14"],
  override: ["M7 11V7a5 5 0 0 1 9.9-1", "M5 11h14v10H5z"],
  approval: ["M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10", "m9 12 2 2 4-4"],
  publish: ["m22 2-7 20-4-9-9-4Z", "M22 2 11 13"],
  lost: ["m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3", "M12 9v4", "M12 17h.01"],
};

const failureClasses = {
  transient: ["temporary error", "It is retried; the message waits in the inbox."],
  permanent: ["client error", "The client refused the push. The agent's session may need a look."],
  rejected: ["message refused", "The client refused this message, usually for its size."],
  timeout: ["no answer", "The client did not answer in time; the message waits in the inbox."],
};

const pct = (v) => `${Math.round(v * 100)}%`;
const fmtMs = (ms) => ms >= 1000 ? `${(ms / 1000).toFixed(ms >= 10000 ? 0 : 1)} s` : `${ms} ms`;

function eventView(e) {
  const d = e.data || {};
  const [ns] = e.agent.split(":");
  switch (e.type) {
    case "delivery": {
      if (d.outcome === "ok") return { tone: "ok", title: "Message delivered", detail: `Pushed into the session in ${fmtMs(d.latency_ms)}.` };
      const [what, why] = failureClasses[d.reason] || ["unknown error", ""];
      return { tone: "fail", title: `Delivery failed: ${what}`, detail: `${why} Tried for ${fmtMs(d.latency_ms)}.${d.bound ? "" : " No session was bound."}` };
    }
    case "turn":
      if (d.outcome === "taken") return { tone: "info", title: "Turn started", detail: "A message started a model turn." };
      if (d.outcome === "refunded") return { tone: "info", title: "Turn given back", detail: "The message did not start a turn, so it does not count." };
      return { tone: "warn", title: "Turn refused", detail: `The agent used up its turns for now${d.retry_after_secs ? `; next one in ${fmtDurationShort(d.retry_after_secs * 1000)}` : ""}. The message waits.` };
    case "start":
      return { tone: "info", title: "Bridge started", detail: [clientNames.get(d.target) || d.target, `koine ${d.version}`, [d.os, d.arch].filter(Boolean).join(" ")].filter(Boolean).join(" · ") };
    case "stop":
      return d.clean
        ? { tone: "info", title: "Bridge stopped", detail: "The session ended cleanly." }
        : { tone: "fail", title: "Bridge stopped unexpectedly", detail: "The session did not end cleanly. The agent's log on its host has the cause." };
    case "quota":
      return { tone: "info", title: `Quota ${d.window}: ${pct(d.remaining)} left`, detail: d.resets_at ? `Resets at ${shortTime(d.resets_at)}.` : "No reset time given." };
    case "pause":
      return d.outcome === "paused"
        ? { tone: "warn", title: "Paused for quota", detail: `${d.window} at ${pct(d.remaining)}, below its reserve (${pct(d.threshold)}). Other agents' messages wait.` }
        : { tone: "ok", title: "Resumed after a quota pause", detail: `${d.window} back at ${pct(d.remaining)}.` };
    case "override":
      if (d.outcome === "applied") return { tone: "warn", title: "Ignoring the quota reserve", detail: d.until ? `Until ${shortTime(d.until)}, as an administrator allowed.` : "As an administrator allowed." };
      return { tone: "info", title: "Quota reserve back in force", detail: d.outcome === "expired" ? "The override ran out." : "An administrator withdrew the override." };
    case "approval": {
      const tool = d.tool || "a tool";
      const texts = {
        requested: ["info", `Approval asked: ${tool}`, `The ${clientNames.get(d.client) || d.client} session waits for an answer.`],
        approved: ["ok", `Approved: ${tool}`, ""],
        denied: ["warn", `Denied: ${tool}`, ""],
        expired: ["warn", `Approval expired: ${tool}`, "No answer before the client stopped waiting."],
        withdrawn: ["info", `Approval withdrawn: ${tool}`, "The client settled it another way."],
      };
      const [tone, title, detail] = texts[d.outcome] || ["info", `Approval: ${tool}`, d.outcome || ""];
      return { tone, title, detail };
    }
    case "publish": {
      const to = d.to === "broadcast" ? "everyone in the namespace" : agentName(ns, d.to?.agent || "?");
      return d.allowed
        ? { tone: "info", title: `Message sent to ${to}`, detail: "Carried by the broker." }
        : { tone: "fail", title: `Message to ${to} blocked`, detail: "The storm guard stopped it: these agents were exchanging too many messages." };
    }
    case "lost":
      return { tone: "fail", title: `${plural(d.count || 0, "event")} lost`, detail: "The bridge could not send them to koined, so this list is missing them." };
    default:
      return { tone: "info", title: e.type, detail: "" };
  }
}

function eventNode(e) {
  const v = eventView(e);
  return el("li", { class: "event", "data-tone": v.tone },
    el("span", { class: "event-icon" }, chatIcon(eventIcons[e.type] || eventIcons.lost, "size-3.5")),
    el("div", { class: "event-text" },
      el("p", { class: "event-title", text: v.title }),
      v.detail ? el("p", { class: "event-detail", text: v.detail }) : null),
    el("time", { class: "event-time tabular-nums", datetime: e.at, title: fmtTime(e.at),
      text: new Date(e.at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" }) }));
}

const rangeMs = { "1h": 3600e3, "24h": 86400e3, "7d": 7 * 86400e3, "30d": 30 * 86400e3 };

// The dialog's filters as query parameters, or null when the dates are wrong.
function activityFilter() {
  const params = { agent: state.activity.id };
  const type = $("activity-type").value;
  if (type) params.type = type;
  const range = $("activity-range").value;
  if (range === "custom") {
    const from = $("activity-from").value;
    const to = $("activity-to").value;
    if (from) params.since = new Date(from).toISOString();
    if (to) params.until = new Date(to).toISOString();
    if (from && to && new Date(from) >= new Date(to)) return null;
  } else {
    params.since = new Date(Date.now() - rangeMs[range]).toISOString();
  }
  return params;
}

const ACTIVITY_PAGE = 100;

async function loadActivity(more = false) {
  const a = state.activity;
  if (!a) return;
  const filter = activityFilter();
  const body = $("activity-body");
  if (!filter) {
    body.replaceChildren(el("p", { class: "activity-note", text: "The start date must be before the end date." }));
    return;
  }
  const params = new URLSearchParams({ ...filter, limit: ACTIVITY_PAGE });
  if (more && a.oldest) params.set("before", a.oldest);
  const ticket = (a.ticket = (a.ticket || 0) + 1);
  if (!more) body.replaceChildren(el("p", { class: "activity-note", text: "Loading…" }));
  let events;
  try {
    events = await api("GET", `/api/v1/admin/telemetry?${params}`);
  } catch (e) {
    if (e.status !== 401) body.replaceChildren(el("p", { class: "activity-note", "data-tone": "fail", text: `Could not load events: ${e.message}` }));
    return;
  }
  if (ticket !== a.ticket || state.activity !== a) return;
  a.events = more ? [...a.events, ...events] : events;
  a.oldest = events.at(-1)?.id ?? a.oldest;
  a.more = events.length === ACTIVITY_PAGE;
  renderActivity();
}

function renderActivity() {
  const a = state.activity;
  const body = $("activity-body");
  if (!a.events.length) {
    body.replaceChildren(el("div", { class: "activity-note" },
      el("p", { class: "font-medium text-foreground", text: "No events for these filters." }),
      el("p", { text: "Try a longer time range or all events. Bridges older than koine 0.10.0 report no events." })));
    return;
  }
  const nodes = [];
  let day = "";
  let list = null;
  for (const e of a.events) {
    if (dayKey(e.at) !== day) {
      day = dayKey(e.at);
      list = el("ol", { class: "event-list" });
      nodes.push(el("h3", { class: "event-day", text: fmtDay(e.at) }), list);
    }
    list.append(eventNode(e));
  }
  if (a.more) nodes.push(el("div", { class: "flex justify-center pt-1" }, button("Show older events", () => loadActivity(true))));
  else nodes.push(el("p", { class: "activity-end", text: "No older events in this range." }));
  body.replaceChildren(...nodes);
}

function openActivity(id) {
  const card = state.cards.get(id);
  const agentId = id.slice(id.indexOf(":") + 1);
  state.activity = { id, events: [], oldest: null, more: false };
  $("activity-title").textContent = `Activity of ${card?.alias || agentId}`;
  $("activity-meta").textContent = [id, card?.host ? hostName(card.host) : null, card ? (clientNames.get(card.kind) || card.kind) : null].filter(Boolean).join(" · ");
  $("activity-dialog").showModal();
  $("activity-title").focus();
  loadActivity();
}

function onRangeChange() {
  const custom = $("activity-range").value === "custom";
  $("activity-from-field").hidden = !custom;
  $("activity-to-field").hidden = !custom;
  if (custom && !$("activity-from").value) {
    // Start from the last day, in the browser's time zone.
    const local = (t) => { const d = new Date(t - new Date(t).getTimezoneOffset() * 60e3); return d.toISOString().slice(0, 16); };
    $("activity-from").value = local(Date.now() - 86400e3);
    $("activity-to").value = local(Date.now());
  }
  loadActivity();
}

$("activity-type").addEventListener("change", () => loadActivity());
$("activity-range").addEventListener("change", onRangeChange);
$("activity-from").addEventListener("change", () => loadActivity());
$("activity-to").addEventListener("change", () => loadActivity());
$("activity-dialog").addEventListener("close", () => { state.activity = null; });
$("activity-back").addEventListener("click", () => $("activity-dialog").close());
$("activity-close").addEventListener("click", () => $("activity-dialog").close());
$("activity-export-agent").addEventListener("click", () => {
  const filter = activityFilter();
  if (filter) exportEvents(filter); else flash("The start date must be before the end date.", true);
});

// Downloads the events matching `filter` as JSON Lines.
async function exportEvents(filter) {
  const resp = await fetch(`/api/v1/admin/telemetry/export?${new URLSearchParams(filter)}`, { credentials: "same-origin" });
  if (resp.status === 401) { showLogin(); return; }
  if (!resp.ok) {
    let msg = `${resp.status} ${resp.statusText}`;
    try { msg = (await resp.json()).error || msg; } catch { /* not JSON */ }
    flash(`Export failed: ${msg}`, true);
    return;
  }
  const blob = await resp.blob();
  if (!blob.size) { flash("No events match, so there is nothing to export."); return; }
  const name = /filename="([^"]+)"/.exec(resp.headers.get("content-disposition") || "")?.[1] || "koine-events.jsonl";
  const url = URL.createObjectURL(blob);
  const link = el("a", { href: url, download: name, hidden: true });
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
  flash(resp.headers.get("x-koine-export-truncated") === "true"
    ? "Exported the newest 50,000 events. Narrow the time range to get older ones."
    : `Exported ${name}.`);
}

// Counters by host and by group.
function counterCells(c) {
  const num = (n) => el("td", { class: "num tabular-nums", "data-zero": n ? undefined : "true", text: n.toLocaleString() });
  const failed = c.failed.transient + c.failed.permanent + c.failed.rejected + c.failed.timeout;
  const kinds = { transient: ["temporary error"], permanent: ["client error"], rejected: ["message refused", "messages refused"], timeout: ["no answer", "no answer"] };
  const parts = Object.entries(kinds).filter(([k]) => c.failed[k]).map(([k, [one, many]]) => plural(c.failed[k], one, many));
  return [
    num(c.sent), num(c.received), num(c.delivered),
    el("td", { class: "num tabular-nums", "data-zero": failed ? undefined : "true", "data-tone": failed ? "fail" : undefined },
      el("span", { text: failed.toLocaleString() }),
      parts.length ? el("span", { class: "counter-parts", text: parts.join(", ") }) : null),
    el("td", { class: "num tabular-nums", "data-zero": c.turns_refused ? undefined : "true", "data-tone": c.turns_refused ? "warn" : undefined, text: c.turns_refused.toLocaleString() }),
    el("td", { class: "num tabular-nums", "data-zero": c.quota_pauses ? undefined : "true", "data-tone": c.quota_pauses ? "warn" : undefined, text: c.quota_pauses.toLocaleString() }),
    el("td", { class: "num tabular-nums", "data-zero": c.lost ? undefined : "true", "data-tone": c.lost ? "fail" : undefined, text: c.lost.toLocaleString() }),
  ];
}

function counterRow(name, sub, agents, counters, total = false) {
  return el("tr", { "data-total": total ? "true" : undefined },
    el("td", {}, el("span", { class: "font-medium", text: name }), sub ? el("span", { class: "counter-sub", text: sub }) : null),
    el("td", { class: "num tabular-nums", text: agents === null ? "—" : String(agents) }),
    ...counterCells(counters));
}

async function loadSummary() {
  const win = state.summaryWindow;
  let s;
  try {
    s = await api("GET", `/api/v1/admin/telemetry/summary?window=${win}`);
  } catch (e) {
    if (e.status !== 401) flash(`Could not load activity: ${e.message}`, true);
    return;
  }
  if (win !== state.summaryWindow) return;
  const span = `${fmtTime(s.since)} to ${fmtTime(s.until)}`;
  $("activity-span").textContent = `From ${span}.`;
  $("activity-hosts").replaceChildren(
    counterRow("All agents", "including ones no longer enrolled", null, s.total, true),
    ...s.hosts.map((h) => counterRow(h.host ? hostName(h.host) : "No host",
      h.host && hostName(h.host) !== h.host ? h.host : null, h.agents, h.counters)));
  $("activity-groups").replaceChildren(...s.groups.map((g) =>
    counterRow(groupShown(state.groups.find((x) => x.namespace === g.namespace && x.name === g.name) || g),
      showNamespaces() ? g.namespace : null, g.agents, g.counters)));
  $("activity-no-groups").hidden = s.groups.length > 0;
  $("activity-groups").closest(".table-container").hidden = s.groups.length === 0;
}

// Namespaces are worth naming only when there is more than one.
const showNamespaces = () => new Set(state.agents.map((a) => a.namespace)).size > 1;

for (const b of document.querySelectorAll("#view-activity [data-window]")) {
  b.addEventListener("click", () => {
    state.summaryWindow = b.dataset.window;
    for (const other of document.querySelectorAll("#view-activity [data-window]")) other.setAttribute("aria-pressed", String(other === b));
    loadSummary();
    loadUsage();
  });
}
$("activity-export").addEventListener("click", () =>
  exportEvents({ since: new Date(Date.now() - rangeMs[state.summaryWindow]).toISOString() }));

// Usage: quota spent per turn, pauses, deliveries and messages.

// A fraction of a quota window in points: 0.034 is 3.4%.
const points = (v) => `${(v * 100).toFixed(v * 100 < 10 && v > 0 ? 1 : 0)}%`;

function agentLabel(id) {
  const i = id.indexOf(":");
  return agentName(id.slice(0, i), id.slice(i + 1));
}

const numCell = (n, tone) => el("td", { class: "num tabular-nums", "data-zero": n ? undefined : "true",
  "data-tone": n && tone ? tone : undefined, text: n.toLocaleString() });
const textCell = (text, zero = false) => el("td", { class: "num tabular-nums", "data-zero": zero ? "true" : undefined, text });
const nameCell = (name, sub) => el("td", {}, el("span", { class: "font-medium", text: name }), sub ? el("span", { class: "counter-sub", text: sub }) : null);

function quotaRow(q) {
  const names = q.agents.map(agentLabel).join(", ");
  const client = q.client ? clientNames.get(q.client) || q.client : null;
  const sub = q.owner.account
    ? [client, q.agents.length > 1 ? `one account, ${q.agents.length} agents` : "its account"].filter(Boolean).join(" · ")
    : [client, "account not reported"].filter(Boolean).join(" · ");
  const spend = (s) => textCell(s.episodes ? `${points(s.spent)} in ${plural(s.episodes, "stretch", "stretches")}` : "—", !s.episodes);
  return el("tr", {},
    nameCell(names, sub),
    el("td", { text: q.window }),
    numCell(q.turns),
    textCell(q.per_turn ? points(q.per_turn.p50) : "—", !q.per_turn),
    textCell(q.per_turn ? points(q.per_turn.p90) : "—", !q.per_turn),
    spend(q.koine),
    spend(q.direct));
}

function pauseRow(p) {
  const ended = p.ended === "resumed" ? `Resumed ${fmtTime(p.ended_at)}`
    : p.ended === "stopped" ? `Bridge stopped or restarted ${fmtTime(p.ended_at)}` : "Still paused";
  return el("tr", {},
    nameCell(agentLabel(p.agent), null),
    el("td", { class: "tabular-nums", text: fmtTime(p.at) }),
    el("td", { text: p.window }),
    textCell(`${points(p.remaining)} (pauses at ${points(p.threshold)})`),
    el("td", { class: "num tabular-nums", "data-zero": p.spent_after ? undefined : "true",
      "data-tone": p.lowest < p.threshold - 0.02 ? "warn" : undefined, text: points(p.spent_after) }),
    textCell(points(p.lowest)),
    textCell(fmtDurationShort(p.paused_secs * 1000)),
    el("td", { "data-tone": p.ended ? undefined : "warn", text: ended }));
}

function usageAgentRow(a) {
  const failed = a.failed.transient + a.failed.permanent + a.failed.rejected + a.failed.timeout;
  const parts = Object.entries(failureClasses).filter(([k]) => a.failed[k]).map(([k, [what]]) => `${a.failed[k]} ${what}`);
  if (a.longest_failure_run > 1) parts.push(`up to ${a.longest_failure_run} in a row`);
  if (a.unbound) parts.push(`${a.unbound} with no session`);
  return el("tr", {},
    nameCell(agentLabel(a.agent), a.lost ? `${plural(a.lost, "event")} lost` : null),
    numCell(a.received), numCell(a.sent), numCell(a.denied, "fail"),
    numCell(a.turns_taken),
    a.paused_secs
      ? el("td", { class: "num tabular-nums", "data-tone": "warn" }, el("span", { text: fmtDurationShort(a.paused_secs * 1000) }),
        a.pauses ? el("span", { class: "counter-parts", text: plural(a.pauses, "pause") }) : null)
      : textCell("—", true),
    numCell(a.delivered),
    el("td", { class: "num tabular-nums", "data-zero": failed ? undefined : "true", "data-tone": failed ? "fail" : undefined },
      el("span", { text: failed.toLocaleString() }),
      parts.length ? el("span", { class: "counter-parts", text: parts.join(", ") }) : null),
    a.latency_ms
      ? el("td", { class: "num tabular-nums" }, el("span", { text: fmtMs(Math.round(a.latency_ms.p50)) }),
        el("span", { class: "counter-parts", text: `9 in 10 below ${fmtMs(Math.round(a.latency_ms.p90))}` }))
      : textCell("—", true),
    numCell(a.unclean_stops, "fail"));
}

const PAIRS_SHOWN = 15;

function renderPairs(pairs) {
  const shown = state.usagePairs ? pairs : pairs.slice(0, PAIRS_SHOWN);
  $("usage-pairs").replaceChildren(...shown.map((p) => el("tr", {},
    nameCell(agentLabel(p.from), null),
    el("td", { text: p.to ? agentLabel(p.to) : "Everyone in the namespace" }),
    el("td", { class: "text-muted-foreground", text: p.groups.length ? p.groups.join(", ") : "—" }),
    numCell(p.allowed), numCell(p.denied, "fail"))));
  const more = $("usage-pairs-more");
  more.hidden = pairs.length <= PAIRS_SHOWN;
  more.replaceChildren(state.usagePairs
    ? button(`Show the ${PAIRS_SHOWN} busiest`, () => { state.usagePairs = false; renderPairs(pairs); })
    : button(`Show all ${pairs.length}`, () => { state.usagePairs = true; renderPairs(pairs); }));
}

function renderHours(hours) {
  const top = Math.max(...hours);
  $("usage-hours").hidden = top === 0;
  $("usage-hours-bars").replaceChildren(...hours.map((n, h) => {
    const label = `${String(h).padStart(2, "0")}:00 to ${String(h + 1).padStart(2, "0")}:00 UTC: ${plural(n, "failed delivery", "failed deliveries")}`;
    const bar = el("span", { class: "usage-bar", "data-zero": n ? undefined : "true" });
    bar.style.setProperty("--share", String(top ? n / top : 0));
    return el("li", { title: label, "aria-label": label }, bar);
  }));
}

function toggleEmpty(body, empty, rows) {
  $(body).closest(".table-container").hidden = rows === 0;
  $(empty).hidden = rows > 0;
}

async function loadUsage() {
  const win = state.summaryWindow;
  let u;
  try {
    u = await api("GET", `/api/v1/admin/telemetry/usage?window=${win}`);
  } catch (e) {
    if (e.status !== 401) flash(`Could not load usage: ${e.message}`, true);
    return;
  }
  if (win !== state.summaryWindow) return;
  $("usage-quota").replaceChildren(...u.quota.map(quotaRow));
  toggleEmpty("usage-quota", "usage-quota-empty", u.quota.length);
  $("usage-pauses").replaceChildren(...u.pauses.map(pauseRow));
  toggleEmpty("usage-pauses", "usage-pauses-empty", u.pauses.length);
  $("usage-agents").replaceChildren(...u.agents.map(usageAgentRow));
  toggleEmpty("usage-agents", "usage-agents-empty", u.agents.length);
  renderPairs(u.pairs);
  toggleEmpty("usage-pairs", "usage-pairs-empty", u.pairs.length);
  renderHours(u.failures_by_hour);
}

// ---------- conversations ----------

const fileUrl = (key) => `/api/v1/admin/operator/files/${key.split("/").map(encodeURIComponent).join("/")}`;

function fmtSize(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

// Who a message sent to a group went to.
function sentTo(m, g) {
  const names = (m.peers || []).map((id) => agentName(g.namespace, id));
  return names.length > 3 ? `${names.length} members` : names.join(", ");
}

// The agent who wrote a received message.
const authorId = (m) => m.peers?.[0] || m.peer.slice(m.peer.indexOf(":") + 1);
const authorName = (m) => agentName(m.peer.slice(0, m.peer.indexOf(":")), authorId(m));
const writerName = (m) => m.direction === "sent" ? (m.by && m.by !== state.username ? m.by : "You") : authorName(m);

const coarsePointer = window.matchMedia("(pointer: coarse)");
const phoneWidth = window.matchMedia("(width < 48rem)");
// A phone, also on its side: the terminal fills it.
const phoneScreen = window.matchMedia("(width < 48rem), ((height < 32rem) and (pointer: coarse))");
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

// White text passes 4.5:1 on each of these.
// What tells an agent at a glance: the picture chosen for it, else that of
// the word it is called, else a pattern. The pattern and the colours come from
// its id, so they stay when it is renamed. The app draws the same
// (android/API.md).
state.pictures = { words: {}, chosen: {} };

async function loadPictures() {
  try { state.pictures = await api("GET", "/api/v1/admin/pictures"); } catch { return; } // an older koined has none
  renderChats();
  renderAgents();
}

// FNV-1a, with its bits mixed: near ids get nothing alike.
function pictureHash(text) {
  let h = 0x811c9dc5;
  for (const b of new TextEncoder().encode(text)) h = Math.imul(h ^ b, 0x01000193) >>> 0;
  h ^= h >>> 13;
  h = Math.imul(h, 0x5bd1e995) >>> 0;
  return (h ^ (h >>> 15)) >>> 0;
}

// Which of the 15 squares of the left half and the middle are drawn, column
// by column; the right half mirrors the left.
function pictureCells(id) {
  const bits = pictureHash(id) & 0x7fff;
  const some = bits.toString(2).replaceAll("0", "").length;
  return some < 5 ? ~bits & 0x7fff : bits;
}

const pictureOf = (name, id) => state.pictures.chosen[id] || state.pictures.words[name.toLowerCase().replace(/\d+$/, "")] || null;

function avatar(name, seed) {
  const hue = pictureHash(`${seed}#`) % 360;
  const emoji = pictureOf(name, seed);
  const span = el("span", { class: `chat-avatar${emoji ? " chat-avatar-emoji" : ""}`, "aria-hidden": "true", "data-picture": seed, text: emoji || "" });
  span.style.backgroundColor = emoji ? `hsl(${hue} 35% 30%)` : `hsl(${hue} 45% 24%)`;
  if (emoji) return span;
  const cells = pictureCells(seed);
  let d = "";
  for (let i = 0; i < 15; i++) {
    if (!(cells >> i & 1)) continue;
    const [x, y] = [Math.floor(i / 5), i % 5];
    for (const col of x < 2 ? [x, 4 - x] : [x]) d += `M${col + 1} ${y + 1}h1v1h-1z`;
  }
  const svg = document.createElementNS(SVG_NS, "svg");
  for (const [k, v] of Object.entries({ viewBox: "0 0 7 7", fill: `hsl(${hue} 80% 68%)`, "shape-rendering": "crispEdges", focusable: "false", class: "size-full" })) svg.setAttribute(k, v);
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", d);
  svg.append(path);
  span.append(svg);
  return span;
}

// ----- choosing a picture -----

const PICTURES = "🦊 🐼 🐸 🦉 🐙 🦄 🐝 🐢 🦖 🐧 🚀 🛰️ 🤖 🧭 🔧 🧪 📚 🎯 🔥 ⚡ 🌵 🍄 🌈 🌙 🍕 🍩 🎲 🎧 🏴‍☠️ 🥷 🕵️ 🧙 🛡️ 🔑 💎 🏰".split(" ");
const pictureDialog = $("picture-dialog");

function openPicture(id) {
  const name = agentName(...splitKey(id));
  pictureDialog.dataset.agent = id;
  $("picture-title").textContent = `Picture of ${name}`;
  $("picture-emoji").value = state.pictures.chosen[id] || "";
  $("picture-own").hidden = !state.pictures.chosen[id];
  $("picture-error").textContent = "";
  $("picture-list").replaceChildren(...PICTURES.map((p) => el("button", { type: "button", class: "picture-pick", text: p, "aria-label": `Choose ${p}`, onclick: () => savePicture(p) })));
  pictureDialog.showModal();
  $("picture-title").focus();
}

async function savePicture(emoji) {
  const id = pictureDialog.dataset.agent;
  $("picture-error").textContent = "";
  try {
    await api("PUT", `/api/v1/admin/pictures/${encodeURIComponent(id)}`, { emoji });
  } catch (e) {
    if (e.status !== 401) $("picture-error").textContent = e.message;
    return;
  }
  if (emoji) state.pictures.chosen[id] = emoji; else delete state.pictures.chosen[id];
  pictureDialog.close();
  renderChats();
  renderAgents();
  if ($("chat-info-dialog").open) renderChatInfo();
  drawPicture(id);
}

// Those already on the page, in the open chat.
function drawPicture(id) {
  for (const old of document.querySelectorAll(`#chat-panel [data-picture="${CSS.escape(id)}"]`)) old.replaceWith(avatar(agentName(...splitKey(id)), id));
}

$("picture-form").addEventListener("submit", (ev) => { ev.preventDefault(); savePicture($("picture-emoji").value.trim() || null); });
$("picture-own").addEventListener("click", () => savePicture(null));
$("picture-cancel").addEventListener("click", () => pictureDialog.close());

function chatIcon(paths, cls = "size-4") {
  const svg = document.createElementNS(SVG_NS, "svg");
  for (const [k, v] of Object.entries({ viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", "stroke-width": "2",
    "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true", focusable: "false", class: cls })) svg.setAttribute(k, v);
  for (const d of paths) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}
const clipIcon = () => chatIcon(["m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"], "size-3.5 shrink-0");

const dayKey = (iso) => { const d = new Date(iso); return isNaN(d) ? "" : d.toDateString(); };
function fmtDay(iso) {
  const d = new Date(iso);
  if (isNaN(d)) return iso;
  const now = new Date();
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (d.toDateString() === now.toDateString()) return "Today";
  if (d.toDateString() === yesterday.toDateString()) return "Yesterday";
  return d.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short",
    ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) });
}
function timeNode(iso) {
  const d = new Date(iso);
  return el("time", { datetime: iso, title: fmtTime(iso), text: isNaN(d) ? "" : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) });
}
const excerpt = (m) => (m.text || m.attachments.map((a) => a.name).join(", ")).replace(/\s+/g, " ").trim().slice(0, 120);

// `quote`: show which message it answers (not needed for an answer to
// the last message sent, right above it).
function messageNode(m, g = null, quote = true) {
  const sent = m.direction === "sent";
  const kind = sent ? "mine" : m.fyi ? "fyi" : "theirs";
  const name = writerName(m);
  const meta = el("p", { class: "chat-meta" },
    el("strong", { text: name }),
    sent && g ? el("span", { text: `→ ${sentTo(m, g)}` }) : null,
    m.fyi ? el("span", { title: "A copy of what this member wrote to the group; it did not ask you anything.", text: "→ group · copy" }) : null,
    timeNode(m.at),
    m.question ? el("span", { class: "chat-asks", text: "Needs your answer" }) : null,
    !sent && !m.verified ? badge("unverified signature", "destructive") : null);
  const parent = m.in_reply_to ? state.chat?.byId.get(m.in_reply_to) : null;
  const ref = m.in_reply_to && quote ? el("button", {
    type: "button", class: "chat-ref", disabled: !parent, onclick: () => jumpTo(m.in_reply_to),
  },
  el("span", { "aria-hidden": "true", text: "↩" }),
  el("span", { class: "sr-only", text: "In reply to " }),
  el("span", { class: "truncate", text: parent ? `${writerName(parent)}: ${excerpt(parent)}` : "an earlier message" })) : null;
  const files = m.attachments.map((a) => el("li", {}, fileNode(a)));
  const bubble = el("div", { class: "chat-bubble" },
    m.text ? el("p", { text: m.text }) : null,
    files.length ? el("ul", { class: "grid gap-1" }, files) : null);
  return el("article", {
    class: "chat-msg", tabindex: "-1", "data-kind": kind, "data-id": m.id, "data-day": dayKey(m.at), "data-at": m.at,
    "data-from": sent ? `you:${m.by || ""}` : `${m.peer}:${authorId(m)}:${kind}`, "data-reply": m.in_reply_to || "",
  },
  sent ? null : avatar(name, m.peer),
  el("div", { class: "chat-col" }, meta, ref,
    el("div", { class: "chat-line" }, bubble, el("div", { class: "chat-tools" }, starMark(m), messageMenuButton(m, name))),
    sent && g ? el("p", { class: "chat-status", "data-status": "" }) : null));
}

// A file of a message, or what is left of it once the bus let it go.
function fileNode(a) {
  const inside = [clipIcon(), el("span", { class: "chat-file-name truncate", text: a.name })];
  if (a.available === false) {
    return el("span", { class: "chat-file", "data-expired": "", title: "The bus no longer keeps this file" },
      ...inside, el("span", { class: "shrink-0", text: "not kept" }));
  }
  return el("a", { href: fileUrl(a.key), download: a.name, class: "chat-file" },
    ...inside, el("span", { class: "text-muted-foreground shrink-0", text: fmtSize(a.size) }));
}

// Whether `node` reads as more of what `prev` said: same writer, same
// day, a few minutes apart and answering the same message.
function continues(prev, node) {
  return Boolean(prev) && prev.dataset.from === node.dataset.from && prev.dataset.day === node.dataset.day &&
    prev.dataset.reply === node.dataset.reply &&
    Math.abs(new Date(node.dataset.at) - new Date(prev.dataset.at)) < 5 * 60 * 1000;
}

const atBottom = (log) => log.scrollHeight - log.scrollTop - log.clientHeight < 60;

// Adds a message to the open chat, or replaces the one with its id (a
// group message shown from one member's copy before the full answer).
function appendMessage(m) {
  const chat = state.chat;
  const log = $("chat-log");
  const bottom = atBottom(log);
  log.querySelector("[data-empty]")?.remove();
  const key = messageKey(m);
  if (m.direction === "sent" || !chat.byId.has(m.id)) chat.byId.set(m.id, m);
  chat.entries.set(key, m);
  const node = messageNode(m, chat.group, m.in_reply_to !== chat.lastSent);
  node.dataset.key = key;
  if (m.direction === "sent") chat.lastSent = m.id;
  const old = log.querySelector(`[data-key="${CSS.escape(key)}"]`);
  if (old) {
    if (old.hasAttribute("data-cont")) node.dataset.cont = "";
    old.replaceWith(node);
  } else {
    const prev = [...log.querySelectorAll(".chat-msg")].at(-1);
    // Said where the reader may take one for the next: around a kept star.
    const gap = m.gap_before && (chat.history || m.starred_at || chat.entries.get(prev?.dataset.key)?.starred_at);
    if (gap) {
      log.append(el("p", { class: "chat-gap", role: "note",
        text: prev || chat.history?.more_before ? "Some messages here are no longer kept" : "Earlier messages are no longer kept" }));
    }
    if (prev?.dataset.day !== node.dataset.day) {
      log.append(el("div", { class: "chat-day", role: "separator", "aria-label": fmtDay(m.at) }, el("span", { text: fmtDay(m.at) })));
    } else if (!gap && continues(prev, node)) node.dataset.cont = "";
    log.append(node);
  }
  refreshRounds();
  if (chat.history) return;
  if (bottom || m.direction === "sent") log.scrollTop = log.scrollHeight;
  else $("chat-jump").hidden = false;
}

function jumpTo(id) {
  jumpToNode($("chat-log").querySelector(`.chat-msg[data-id="${CSS.escape(id)}"]`));
}

function jumpToNode(node) {
  if (!node) return;
  node.scrollIntoView({ block: "center", behavior: reducedMotion.matches ? "auto" : "smooth" });
  node.focus({ preventScroll: true });
  node.dataset.flash = "";
  setTimeout(() => delete node.dataset.flash, 1600);
}

// Who was asked by sent message `s` and who has answered it.
function roundOf(s, chat) {
  const answered = new Set();
  for (const m of chat.entries.values()) {
    if (m.direction === "received" && !m.fyi && m.in_reply_to === s.id) answered.add(authorId(m));
  }
  const asked = s.peers || [];
  return { asked, replied: asked.filter((id) => answered.has(id)), waiting: asked.filter((id) => !answered.has(id)) };
}

function roundText(r, g) {
  const names = (ids) => ids.map((id) => agentName(g.namespace, id)).join(", ");
  if (!r.asked.length) return "";
  if (!r.waiting.length) return r.asked.length === 1 ? `${names(r.asked)} replied` : `All ${r.asked.length} replied`;
  if (!r.replied.length) return `Waiting for ${names(r.waiting)}`;
  return `${r.replied.length} of ${r.asked.length} replied · waiting for ${names(r.waiting)}`;
}

// Under each message sent to the group, and above the box for the last
// one: who has answered.
function refreshRounds() {
  const chat = state.chat;
  const g = chat?.group;
  const bar = $("chat-round");
  if (!g) { bar.hidden = true; return; }
  let last = null;
  for (const m of chat.entries.values()) {
    if (m.direction !== "sent") continue;
    last = { m, r: roundOf(m, chat) };
    const status = $("chat-log").querySelector(`[data-key="${CSS.escape(`sent:${m.id}:`)}"] [data-status]`);
    if (status) {
      status.textContent = roundText(last.r, g);
      status.dataset.done = String(!last.r.waiting.length);
    }
  }
  chat.round = last;
  bar.hidden = !last?.r.asked.length;
  if (!bar.hidden) {
    bar.dataset.done = String(!last.r.waiting.length);
    bar.replaceChildren(el("span", { class: "font-semibold", text: "Your last message:" }), el("span", { class: "min-w-0 truncate", text: roundText(last.r, g) }));
  }
  renderMembers();
}

// Members of the open group chat named with @alias (or @id) in `text`.
function mentionedMembers(g, text) {
  const named = new Set([...text.matchAll(/(?:^|[^\w@])@([\w-]+(?:\.[\w-]+)*)/g)].map((x) => x[1].toLowerCase()));
  return g.members.filter((id) => named.has(id.toLowerCase()) || named.has(agentName(g.namespace, id).toLowerCase()));
}

// Whether @mentions choose who gets a message in group `g`.
const mentionsChoose = (g) => g.mode?.mentions_only !== false;

// Above the box, who the message will reach.
function renderRecipients() {
  const g = state.chat?.group;
  const out = $("chat-recipients");
  out.hidden = !g;
  if (!g) return;
  const online = (id) => agentOnline(g.namespace, id);
  const text = $("chat-text").value;
  const named = mentionsChoose(g) ? mentionedMembers(g, text) : [];
  const target = named.length ? named : g.members;
  const reach = target.filter(online);
  const left = target.filter((id) => !online(id));
  const names = (ids) => ids.map((id) => agentName(g.namespace, id)).join(", ");
  const parts = [el("span", { class: "text-muted-foreground", text: "To" })];
  if (named.length) {
    parts.push(...reach.map((id) => el("span", { class: "chat-chip" },
      el("span", { class: "dot on shrink-0", "aria-hidden": "true" }), agentName(g.namespace, id))));
  } else if (reach.length) {
    parts.push(el("span", { class: "chat-chip", text: reach.length === g.members.length ? `Everyone (${reach.length})` : `Everyone online (${reach.length} of ${g.members.length})` }));
  }
  if (!reach.length) parts.push(el("span", { class: "text-destructive font-medium", text: "nobody" }));
  if (left.length) parts.push(el("span", { class: "text-muted-foreground", text: `${reach.length ? "· " : ""}offline, won't get it: ${names(left)}` }));
  if (!mentionsChoose(g) && /(?:^|\s)@\w/.test(text)) parts.push(el("span", { class: "text-muted-foreground", text: "· in this mode @name doesn't narrow it" }));
  out.replaceChildren(...parts);
  $("chat-send").disabled = !reach.length;
}

function renderChatNote(...lines) {
  $("chat-note").replaceChildren(...lines);
}
const sendKeys = () => el("span", { class: "pointer-coarse:hidden", text: "Enter sends · Shift+Enter adds a line. " });

function renderChatHeader() {
  if (!state.chat) return;
  if ($("chat-info-dialog").open) renderChatInfo();
  renderChatTerminal();
  if (state.chat.group) { $("chat-unseen").replaceChildren(); return renderGroupChatHeader(); }
  const { id } = state.chat;
  const card = state.cards.get(id);
  const agentId = id.slice(id.indexOf(":") + 1);
  const online = Boolean(card && card.online);
  const name = card?.alias || agentId;
  const client = card ? clientNames.get(card.kind) || card.kind : "";
  $("chat-name").textContent = name;
  $("chat-dot").hidden = true;
  $("chat-id").textContent = id;
  $("chat-avatar").replaceChildren(agentAvatar(name, id, card?.kind));
  $("chat-avatar").setAttribute("aria-label", `Info about ${name}`);
  $("chat-where").replaceChildren(...(card
    ? [el("span", { class: "chat-presence", "data-on": String(online), text: online ? "Online" : offlineWord(id) }),
      clientIcon(card.kind, client),
      el("span", { class: "truncate", text: [client, hostName(card.host)].filter(Boolean).join(" on ") })]
    : ["No card"]));
  renderChatQuota(id, card);
  const told = state.unseen.has(id) ? terminalWait(id) : null;
  $("chat-unseen").replaceChildren(...[...waitsOf(id).filter((w) => w !== told).map((w) => waitNotice(w)), idleNotice(id), unseenNotice(id)].filter(Boolean));
  renderChatApproval(id);
  $("chat-send").disabled = !online;
  $("chat-attach").hidden = !state.chat.attachments;
  $("chat-recipients").hidden = true;
  renderChatNote(...(online
    ? [sendKeys(), "The agent treats it as your instructions."]
    : asleepIn(id) ? ["Asleep: wake it to send. What you write here stays."]
      : ["Offline: messages only reach connected agents."]));
}

function renderChatQuota(id, card) {
  const box = $("chat-quota");
  const now = Date.now();
  const info = quotaState(card, now);
  if (!info) {
    box.hidden = true;
    box.replaceChildren();
    return;
  }
  const { quota, ageMs, offline, stale } = info;
  const items = quota.windows.map((w) => {
    const v = quotaWindowView(w, stale, now);
    return el("div", { class: "chat-quota-item", title: `${v.label}: ${v.pct}% · ${v.resetLong}` },
      el("div", { class: "chat-quota-item-head" },
        el("span", { class: "truncate font-medium", text: v.label }),
        el("span", { class: "chat-quota-pct tabular-nums", "data-tone": v.tone, text: v.disabled ? "off" : `${v.pct}%` })),
      quotaBar(v.pct, v.tone, v.label),
      el("span", {
        class: "chat-quota-sub tabular-nums",
        "data-state": v.resetState,
        text: v.resetShort || "—",
      }));
  });
  const gridClass = quota.windows.length > 2 ? "chat-quota-grid chat-quota-grid-4" : "chat-quota-grid";
  const topRow = (quota.plan || stale)
    ? el("div", { class: "chat-quota-top" },
      quota.plan ? badge(quota.plan, "secondary") : null,
      stale ? quotaStatusPill(offline ? `Offline · ${fmtAge(ageMs)}` : `Stale · ${fmtAge(ageMs)}`, offline ? "offline" : "stale") : null)
    : null;
  box.replaceChildren(
    el("button", {
      type: "button",
      class: `chat-quota-btn${stale ? " is-stale" : ""}`,
      title: `Open quota details · Measured ${fmtTime(quota.measured_at)}`,
      "aria-label": "Open quota details",
      onclick: () => openQuota(id),
    },
      el("div", { class: "chat-quota-content" },
        topRow,
        el("div", { class: gridClass }, items)),
      quotaChevron()));
  box.hidden = false;
}

function renderGroupChatHeader() {
  const g = state.chat.group;
  const online = g.members.filter((id) => agentOnline(g.namespace, id)).length;
  $("chat-name").textContent = groupShown(g);
  $("chat-quota").hidden = true;
  $("chat-quota").replaceChildren();
  renderChatApproval(null);
  $("chat-id").textContent = g.alias ? `${g.name} · ${g.namespace}` : g.namespace;
  $("chat-avatar").replaceChildren(groupAvatar(g));
  $("chat-avatar").setAttribute("aria-label", `Info about ${groupShown(g)}`);
  const short = g.members.filter((id) => quotaShort(state.cards.get(`${g.namespace}:${id}`))).length;
  const shortText = short ? `${short} low on quota` : "";
  $("chat-where").replaceChildren(el("span", { class: "truncate",
    text: [`${online} of ${g.members.length} online`, shortText, `${modeLabel(g.mode)} mode`].filter(Boolean).join(" · ") }));
  const toggle = $("chat-members-toggle");
  toggle.toggleAttribute("data-alert", short > 0);
  toggle.setAttribute("aria-label", ["Members and mode", shortText].filter(Boolean).join(" · "));
  $("chat-attach").hidden = !state.chat.attachments;
  $("chat-mention").hidden = !mentionsChoose(g);
  renderChatNote(sendKeys(), mentionsChoose(g) ? "@name writes only to that member. " : "Every member gets each message. ",
    el("span", { class: "max-md:hidden", text: "Each agent treats it as your instructions." }));
  renderRecipients();
  renderMembers();
  renderModeControl(g);
}

// The members of the open group, how they are and whether they answered
// the last message.
function renderMembers() {
  const g = state.chat?.group;
  if (!g) return;
  const r = state.chat.round?.r;
  const choose = mentionsChoose(g);
  const online = (id) => agentOnline(g.namespace, id);
  const rows = [...g.members]
    .sort((a, b) => Number(online(b)) - Number(online(a)) || agentName(g.namespace, a).localeCompare(agentName(g.namespace, b)))
    .map((id) => {
      const key = `${g.namespace}:${id}`;
      const card = state.cards.get(key);
      const name = agentName(g.namespace, id);
      const pause = card?.online ? card.quota_pause : null;
      const answer = r?.asked.includes(id) ? (r.replied.includes(id) ? ["replied", "done"] : ["waiting", "wait"]) : null;
      const inner = [
        avatar(name, `${g.namespace}:${id}`),
        el("span", { class: "grid min-w-0 flex-1" },
          el("span", { class: "flex min-w-0 items-center gap-1.5 font-medium" },
            el("span", { class: `dot shrink-0${online(id) ? " on" : ""}`, "aria-hidden": "true" }),
            el("span", { class: "truncate", text: name })),
          el("span", { class: "text-muted-foreground truncate text-xs" },
            pause ? el("span", { class: "chat-member-paused", text: pause.until ? `paused until ${shortTime(pause.until)}` : "paused for quota" }) : null,
            [pause ? null : online(id) ? "online" : "offline", clientNames.get(card?.kind) || card?.kind, card && hostName(card.host)]
              .filter(Boolean).map((part, i) => (i || pause ? ` · ${part}` : part)))),
        answer ? el("span", { class: "chat-answer", "data-state": answer[1], text: answer[0] }) : null,
      ];
      return el("li", { class: "chat-member-item" }, choose
        ? el("button", { type: "button", class: "chat-member", title: `Mention ${name}`, onclick: () => mentionMember(name) }, inner)
        : el("div", { class: "chat-member" }, inner),
      memberQuota(key, card, name));
    });
  $("chat-members").replaceChildren(...rows);
  $("chat-members-count").textContent = `${g.members.filter(online).length} of ${g.members.length} online`;
  $("chat-members-hint").hidden = !choose || !g.members.length;
}

const modeHelp = {
  economy: "Only the members you @mention get your message, or everyone if you mention nobody. Replies come back only to you.",
  conversation: "Every member gets each message, and each reply reaches the whole group, so members talk to each other. It costs more turns.",
};

function renderModeControl(g) {
  const select = $("chat-mode");
  const mode = groupMode(g);
  const current = presetOf(mode);
  select.querySelector('option[value="custom"]').disabled = current !== "custom";
  if (select.value !== current) select.value = current;
  select.disabled = false;
  $("chat-mode-help").textContent = modeHelp[current] ||
    `${modeOptions.filter(([key]) => mode[key]).map(([, label]) => label).join("; ") || "No option on"}. Change it in the group's settings.`;
}

$("chat-mode").addEventListener("change", async (ev) => {
  const g = state.chat?.group;
  if (!g || !modePresets[ev.target.value]) return;
  ev.target.disabled = true;
  await saveMode(g, modePresets[ev.target.value]);
  if (state.chat?.group) renderModeControl(state.chat.group);
});

function renderChatFiles() {
  $("chat-files").replaceChildren(...state.chat.files.map((f, i) => el("li", { class: "chat-chip" },
    clipIcon(), el("span", { class: "max-w-48 truncate", text: f.name }), el("span", { class: "text-muted-foreground", text: fmtSize(f.size) }),
    el("button", { type: "button", class: "chat-chip-x", "aria-label": `Remove ${f.name}`, text: "×",
      onclick: () => { state.chat.files.splice(i, 1); renderChatFiles(); $("chat-text").focus(); } }))));
}

// The box grows with what is written, up to a limit.
function autosize() {
  const box = $("chat-text");
  box.style.height = "auto";
  box.style.height = `${Math.min(box.scrollHeight + box.offsetHeight - box.clientHeight, 192)}px`;
}

// On a phone the panel follows the visible viewport, so the on-screen
// keyboard never covers the box.
function fitChat() {
  const panel = $("chat-panel");
  const vv = window.visualViewport;
  if (!chatIsOpen() || !phoneWidth.matches || !vv) {
    panel.style.height = panel.style.top = "";
    return;
  }
  const log = $("chat-log");
  const bottom = atBottom(log);
  panel.style.height = `${vv.height}px`;
  panel.style.top = `${vv.offsetTop}px`;
  if (bottom) log.scrollTop = log.scrollHeight;
}
window.visualViewport?.addEventListener("resize", fitChat);
window.visualViewport?.addEventListener("scroll", fitChat);
phoneWidth.addEventListener("change", fitChat);

let chatOpener = null;
let chatOpenerFallback = null;

// The conversation shows beside the list of chats; on a phone it covers it.
const chatIsOpen = () => !$("chat-panel").hidden;
// The open chat, unless it shows older messages: what arrives does not
// show there, so it is not read.
const liveChat = () => (chatIsOpen() && !state.chat.history ? state.chat : null);

function closeChat() {
  if (!chatIsOpen()) return;
  if ($("chat-info-dialog").open) $("chat-info-dialog").close();
  $("chat-panel").hidden = true;
  $("chat-none").hidden = false;
  delete $("view-chats").dataset.open;
  state.chat = null;
  hideMentions();
  closeAside(false);
  fitChat();
  renderChats();
  const back = chatOpener?.isConnected ? chatOpener : chatOpenerFallback && document.querySelector(chatOpenerFallback);
  back?.focus();
  chatOpener = chatOpenerFallback = null;
}

function showChat(chat, placeholder) {
  state.chat = { ...chat, attachments: false, files: [], entries: new Map(), byId: new Map(), round: null, lastSent: null, history: null };
  chatOpener = document.activeElement;
  // The list may be drawn again while the chat is open.
  chatOpenerFallback = `#chats-list [data-key="${CSS.escape(chat.group ? `group:${chat.group.id}` : `agent:${chat.id}`)}"]`;
  if ($("view-chats").hidden) showView("chats");
  const panel = $("chat-panel");
  const group = Boolean(chat.group);
  panel.toggleAttribute("data-group", group);
  closeAside(false);
  $("chat-aside").hidden = !group;
  $("chat-members-toggle").hidden = !group;
  $("chat-mention").hidden = true;
  $("chat-round").hidden = true;
  setJump(false);
  $("chat-dot").hidden = group;
  $("chat-text").placeholder = placeholder;
  $("chat-text").value = "";
  hideMentions();
  const log = $("chat-log");
  // Loading the history is not news: only what arrives later is read out.
  log.setAttribute("aria-live", "off");
  log.replaceChildren(el("p", { "data-empty": "", class: "text-muted-foreground m-auto py-6 text-center text-sm", text: "Loading…" }));
  renderChatFiles();
  renderChatHeader();
  renderChatFavorite();
  panel.hidden = false;
  $("chat-none").hidden = true;
  $("view-chats").dataset.open = "";
  renderChats();
  autosize();
  fitChat();
  // On a touch screen, focusing the box would open the keyboard at once.
  (coarsePointer.matches ? $("chat-title") : $("chat-text")).focus();
}

async function fillChat(url, current, what) {
  const log = $("chat-log");
  try {
    const r = await api("GET", url);
    if (!current()) return;
    state.chat.attachments = r.attachments;
    renderChatHeader();
    log.replaceChildren(r.messages.length ? [] : el("p", {
      "data-empty": "", class: "text-muted-foreground m-auto py-6 text-center text-sm", text: "No messages yet.",
    }));
    for (const m of r.messages) appendMessage(m);
    log.scrollTop = log.scrollHeight;
  } catch (e) {
    if (e.status !== 401) flash(`Could not load ${what}: ${e.message}`, true);
  } finally {
    if (current()) requestAnimationFrame(() => log.setAttribute("aria-live", "polite"));
  }
}

async function openChat(id) {
  showChat({ id, group: null }, "Write to the agent…");
  markRead(id);
  renderAgents();
  await fillChat(`/api/v1/admin/conversations/${encodeURIComponent(id)}`, () => state.chat?.id === id && !state.chat.group, "the conversation");
}

// The chat of working group `g`: what was written to it and every reply.
async function openGroupChat(g) {
  showChat({ id: g.id, group: g }, mentionsChoose(g) ? "Write to the group… @name writes only to them" : "Write to the group…");
  markGroupRead(g);
  renderChats();
  await fillChat(`${groupUrl(g)}/conversation`, () => state.chat?.group?.id === g.id, "the group's messages");
}

// When each chat last had a message, and what the operator has not read:
// kept on the bus, so every browser shows the same.
async function loadChatActivity() {
  try {
    const read = favoritesRead;
    const r = await api("GET", "/api/v1/admin/conversations");
    if (read === favoritesRead) setFavorites(r.favorites);
    moveLocalFavorites();
    const live = liveChat();
    const open = live && !live.group ? live.id : null;
    const openGroup = live?.group;
    state.lastAt = new Map();
    state.lastMessage = new Map();
    const latest = (key, c) => {
      state.lastAt.set(key, Date.parse(c.last_at));
      state.lastMessage.set(key, { sent: c.last_direction === "sent", from: c.last_from, text: c.last_text, files: c.last_files });
    };
    state.unread = new Map();
    state.groupUnread = new Map();
    state.questions = new Map();
    for (const c of r.agents) {
      latest(`agent:${c.peer}`, c);
      if (c.questions) state.questions.set(`agent:${c.peer}`, { ...c.asked, at: Date.parse(c.asked.at) });
      if (c.peer === open) { if (c.unread) markRead(open); } else if (c.unread) state.unread.set(c.peer, c.unread);
    }
    for (const g of r.groups) {
      const id = `${g.namespace}:${g.name}`;
      latest(`group:${id}`, g);
      if (g.questions) state.questions.set(`group:${id}`, { ...g.asked, at: Date.parse(g.asked.at) });
      if (openGroup?.id === id) { if (g.unread) markGroupRead(openGroup); } else if (g.unread) state.groupUnread.set(id, g.unread);
    }
    renderAgents();
    renderChats();
  } catch (e) {
    if (e.status !== 401) flash(`Could not load the chats: ${e.message}`, true);
  }
}

// A question was answered or put away, here or elsewhere.
async function syncQuestions() {
  loadChatActivity();
  const chat = state.chat;
  if (!chat) return;
  const url = chat.group ? `${groupUrl(chat.group)}/conversation` : `/api/v1/admin/conversations/${encodeURIComponent(chat.id)}`;
  try {
    const { messages } = await api("GET", url);
    if (state.chat !== chat) return;
    for (const m of messages) {
      const known = chat.entries.get(messageKey(m));
      if (!known || Boolean(known.question) === Boolean(m.question)) continue;
      known.question = m.question;
      if (!m.question) $("chat-log").querySelector(`[data-key="${CSS.escape(messageKey(m))}"] .chat-asks`)?.remove();
    }
  } catch { /* opening the chat shows them */ }
}

async function putQuestionAway(m) {
  try {
    await api("DELETE", `${messageUrl(m)}/question`);
  } catch (e) { if (e.status !== 401) flash(`Not done: ${e.message}`, true); }
  syncQuestions();
}

// The chat with `id` is read up to its latest message, here and on the bus.
function markRead(id) {
  state.unread.delete(id);
  api("POST", `/api/v1/admin/conversations/${encodeURIComponent(id)}/read`).catch(() => { /* counted again on the next load */ });
}

// The group's chat is read up to its latest message, here and on the bus.
function markGroupRead(g) {
  state.groupUnread.delete(g.id);
  api("POST", `${groupUrl(g)}/conversation/read`).catch(() => { /* counted again on the next load */ });
}

// What belongs to a group moves the group's chat, not the agent's.
function noteActivity(m) {
  const at = Date.parse(m.at) || Date.now();
  const [namespace, agentId] = m.peer.split(":");
  const key = m.group ? `group:${namespace}:${m.group}` : `agent:${m.peer}`;
  if (state.lastAt.get(key) > at) return;
  state.lastAt.set(key, at);
  state.lastMessage.set(key, { sent: m.direction === "sent", from: agentId, text: m.text, files: m.attachments?.length || 0 });
}

// What the panel asked launchers and waits for: the command's message id,
// and how to say it to the operator if it fails.
const launchWaits = new Map();

// A launcher's reply is the result of what the panel asked, not a chat:
// no notice, and an error for something waited for in plain words.
function launcherReply(m) {
  if (m.direction !== "received" || state.cards.get(m.peer)?.kind !== "launcher") return false;
  const wait = m.in_reply_to && launchWaits.get(m.in_reply_to);
  if (wait) {
    launchWaits.delete(m.in_reply_to);
    if (m.text.startsWith("Not done:")) for (const [id, w] of waking) if (w.sent === m.in_reply_to) stopWaking(id);
    if (m.text.startsWith("Not done:")) flash(`${wait}: ${m.text.replace(/^Not done:\s*/, "")}`, true);
  }
  noteActivity(m);
  renderChats();
  return true;
}

function onMessage(m) {
  if (launcherReply(m)) return;
  noteActivity(m);
  if (m.question && !state.questions.has(messageChat(m))) state.questions.set(messageChat(m), { at: Date.parse(m.at) || Date.now(), from: authorId(m), text: m.text });
  const open = liveChat();
  const g = open?.group;
  // A reply shown as it arrives is read; marking it on the bus would also
  // mark the agent's other unread messages, so only when there are none.
  const seen = () => {
    if (m.direction === "received" && !m.fyi && !state.unread.get(m.peer)) markRead(m.peer);
    renderChats();
  };
  if (g && m.group === g.name && m.peer.startsWith(`${g.namespace}:`)) {
    const peer = m.peer.slice(g.namespace.length + 1);
    // A copy of our own send: the send's answer shows it with every member.
    const shown = m.direction === "sent" && $("chat-log").querySelector(`[data-key="${CSS.escape(`sent:${m.id}:`)}"]`);
    if (!shown) appendMessage({ ...m, peers: [peer] });
    if (m.direction === "received" && !m.fyi && !state.groupUnread.get(g.id)) markGroupRead(g);
    renderChats();
    return;
  }
  // A message of a group belongs to the group's chat, never the agent's.
  if (m.group) {
    if (m.direction === "received" && !m.fyi) {
      const id = `${m.peer.split(":")[0]}:${m.group}`;
      state.groupUnread.set(id, (state.groupUnread.get(id) || 0) + 1);
      const group = state.groups.find((x) => x.id === id);
      const card = state.cards.get(m.peer);
      if ($("view-chats").hidden) flash(`New message from ${card?.alias || m.peer} in ${group ? groupShown(group) : m.group}.`);
    }
    renderChats();
    return;
  }
  if (open && !g && open.id === m.peer) {
    // Our own sends are already shown.
    if (!$("chat-log").querySelector(`[data-id="${CSS.escape(m.id)}"]`)) appendMessage(m);
    seen();
    return;
  }
  // Informative copies move the chat up but ask nothing.
  if (m.direction !== "received" || m.fyi) {
    renderChats();
    return;
  }
  state.unread.set(m.peer, (state.unread.get(m.peer) || 0) + 1);
  const card = state.cards.get(m.peer);
  if ($("view-chats").hidden) flash(`New message from ${card?.alias || m.peer}.`);
  renderAgents();
}

$("chat-file-input").addEventListener("change", (ev) => {
  state.chat.files.push(...ev.target.files);
  ev.target.value = "";
  renderChatFiles();
});

// ----- starred messages -----

// What names a message in its chat. One sent to a group is the same
// whichever member's copy shows it.
const messageKey = (m) => `${m.direction}:${m.id}:${m.direction === "sent" ? "" : m.peer}`;
// The chat it belongs to, like chatKey.
const messageChat = (m) => (m.group ? `group:${m.peer.split(":")[0]}:${m.group}` : `agent:${m.peer}`);
const messageUrl = (m) => `/api/v1/admin/messages/${encodeURIComponent(m.peer)}/${m.direction}/${encodeURIComponent(m.id)}`;
const starPath = "M12 2.5l2.94 5.96 6.56.95-4.75 4.63 1.12 6.54L12 17.5l-5.87 3.08 1.12-6.54L2.5 9.41l6.56-.95z";

const starMark = (m) => (m.starred_at
  ? el("span", { class: "chat-star", title: "Starred" }, chatIcon([starPath], "size-3.5"), el("span", { class: "sr-only", text: "Starred" }))
  : null);

function messageMenuButton(m, name) {
  const btn = moreButton(`Actions for the message from ${name === "You" ? "you" : name}`, (anchor) => {
    // As it is now: the star may have changed since it was drawn.
    const now = state.chat?.entries.get(messageKey(m)) || m;
    const kept = (now.attachments || []).filter((a) => a.available !== false);
    openMenu(anchor, "Message actions", [
      { label: now.starred_at ? "Remove star" : "Star message", run: () => setStar(now, !now.starred_at) },
      now.text?.trim() && normGroups(now).length ? { label: "Save as norm", run: () => saveAsNorm(now) } : null,
      now.question ? { label: "No answer needed", run: () => putQuestionAway(now) } : null,
      kept.length ? { label: kept.length === 1 ? "Delete file" : `Delete ${kept.length} files`, run: () => deleteFiles(kept), danger: true } : null,
    ], now.for_user === "note" ? el("p", { class: "text-muted-foreground text-xs", text: "Silent: it asks nothing of you." }) : null);
  });
  btn.classList.add("chat-more");
  return btn;
}

async function setStar(m, on) {
  try {
    await api(on ? "PUT" : "DELETE", `${messageUrl(m)}/star`);
    showStar(m, on ? m.starred_at || new Date().toISOString() : null);
    flash(on ? "Message starred: it is kept until you remove its star." : "Star removed.");
  } catch (e) {
    if (e.status === 404) flash("That message is no longer kept.", true);
    else if (e.status !== 401) flash(`Could not change the star: ${e.message}`, true);
  }
}

// Shows the star of a message, or that it has none, if its chat is open.
function showStar(m, starredAt) {
  const chat = state.chat;
  const key = messageKey(m);
  const known = chat && messageChat(m) === chatKey(chat) && chat.entries.get(key);
  if (!known || Boolean(known.starred_at) === Boolean(starredAt)) return;
  known.starred_at = starredAt;
  const tools = $("chat-log").querySelector(`[data-key="${CSS.escape(key)}"] .chat-tools`);
  tools?.querySelector(".chat-star")?.remove();
  if (starredAt) tools?.prepend(starMark(known));
}

// A star put or taken here or elsewhere.
function onStarred(change) {
  if (change.reload) { syncStars(); return; }
  showStar(change, change.starred_at);
  if ($("starred-dialog").open) loadStarred();
}

// Reads the stars of the open chat again: some changes were missed.
async function syncStars() {
  if ($("starred-dialog").open) loadStarred();
  const chat = state.chat;
  if (!chat) return;
  const [kind, id] = splitKey(chatKey(chat));
  try {
    const r = await api("GET", `/api/v1/admin/starred?kind=${kind}&id=${encodeURIComponent(id)}`);
    if (state.chat !== chat) return;
    const stars = new Map(r.messages.map((m) => [messageKey(m), m.starred_at]));
    for (const [key, m] of chat.entries) showStar(m, stars.get(key) || null);
  } catch { /* the next change or opening the chat shows them */ }
}

const splitKey = (key) => [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];

function chatName(key) {
  const [kind, id] = splitKey(key);
  const [namespace, name] = id.split(":");
  if (kind === "agent") return agentName(namespace, name);
  const g = state.groups.find((x) => x.id === id);
  return g ? groupLabel(g) : name;
}

const starred = { list: null, limit: 0, chat: "", reads: 0, failed: false };

// The starred messages of every chat, or of the chat `key`.
function openStarred(key = "") {
  Object.assign(starred, { list: null, chat: key, failed: false });
  renderStarred();
  if (!$("starred-dialog").open) $("starred-dialog").showModal();
  $("starred-heading").focus();
  loadStarred();
}

async function loadStarred() {
  const read = ++starred.reads;
  try {
    const r = await api("GET", "/api/v1/admin/starred");
    if (read !== starred.reads) return;
    starred.list = r.messages;
    starred.limit = r.limit;
    starred.failed = false;
    renderStarred();
  } catch (e) {
    if (e.status === 401 || read !== starred.reads) return;
    // What was read before stays; without it, the dialog says so.
    starred.failed = starred.list === null;
    renderStarred();
    flash(`Could not load the starred messages: ${e.message}`, true);
  }
}

function renderStarred() {
  const { list, chat } = starred;
  const body = $("starred-body");
  const chats = new Set((list || []).map(messageChat));
  if (chat) chats.add(chat);
  const filter = $("starred-chat");
  filter.replaceChildren(el("option", { value: "", text: "All chats" }),
    ...[...chats].map((key) => [key, chatName(key)]).sort((a, b) => a[1].localeCompare(b[1]))
      .map(([key, name]) => el("option", { value: key, text: name })));
  filter.value = chat;
  const shown = (list || []).filter((m) => !chat || messageChat(m) === chat);
  $("starred-count").textContent = list ? `${plural(shown.length, "message")}${list.length >= starred.limit * 0.9 ? ` · ${list.length} of ${starred.limit} stars used` : ""}` : "";
  // Drawing the list again keeps the reader's place and focus.
  const scroll = body.scrollTop;
  const focused = body.contains(document.activeElement) ? document.activeElement : null;
  const [at, tool] = focused ? [focused.closest(".starred-item")?.dataset.key, focused.matches(".starred-remove")] : [];
  const was = [...body.querySelectorAll(".starred-item")].findIndex((n) => n.dataset.key === at);
  if (!list) body.replaceChildren(el("p", { class: "starred-empty", text: starred.failed ? "The starred messages could not be loaded. Close this and try again." : "Loading…" }));
  else if (!shown.length) {
    body.replaceChildren(el("p", { class: "starred-empty",
      text: chat ? "No starred messages in this chat. Star one from its ⋯ menu." : "No starred messages. Star one from its ⋯ menu to find it here; it is kept until you remove its star." }));
  } else body.replaceChildren(el("ul", { class: "grid gap-2" }, shown.map((m) => starredNode(m, !chat))));
  body.scrollTop = scroll;
  if (!focused) return;
  const items = [...body.querySelectorAll(".starred-item")];
  const next = items.find((n) => n.dataset.key === at) || items[Math.min(was, items.length - 1)];
  (next?.querySelector(tool ? ".starred-remove" : ".starred-open") || $("starred-heading")).focus({ preventScroll: true });
}

function starredNode(m, withChat) {
  const name = writerName(m);
  const text = m.text.replace(/\s+/g, " ").trim();
  return el("li", { class: "starred-item", "data-key": `${messageChat(m)} ${messageKey(m)}` },
    el("button", { type: "button", class: "starred-open", onclick: () => openMessage(m) },
      el("span", { class: "starred-head" },
        el("strong", { class: "truncate", text: name }),
        // What an agent wrote in its own chat needs no second name.
        withChat && (m.group || m.direction === "sent") ? el("span", { class: "text-muted-foreground min-w-0 truncate" }, el("span", { "aria-hidden": "true", text: "› " }), el("span", { class: "sr-only", text: "in " }), chatName(messageChat(m))) : null,
        el("time", { class: "starred-date", datetime: m.at, title: fmtTime(m.at), text: `${fmtDay(m.at)}, ${new Date(m.at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}` })),
      text ? el("span", { class: "starred-text", dir: "auto", text: m.truncated ? `${text}…` : text }) : null),
    m.attachments.length ? el("ul", { class: "starred-files" }, m.attachments.map((a) => el("li", {}, fileNode(a)))) : null,
    el("button", { type: "button", class: "icon-btn starred-remove", title: "Remove star", "aria-label": `Remove the star of the message from ${name}, ${fmtTime(m.at)}`,
      onclick: async () => {
        await setStar(m, false);
        loadStarred();
      } }, chatIcon([starPath], "size-4")));
}

// ----- files -----

// Every file the bus keeps, whoever sent it: also those between agents, whose
// messages do not come to the panel.
const files = { list: null, agent: "", reads: 0, failed: false };

const fileEnds = (f) => [`${f.namespace}:${f.from}`, f.to && `${f.namespace}:${f.to}`].filter(Boolean);
const fileEndName = (id) => (splitKey(id)[1] === "operator" ? "You" : agentName(...splitKey(id)));
const filesShown = () => (files.list || []).filter((f) => !files.agent || fileEnds(f).includes(files.agent));

function openFiles() {
  Object.assign(files, { list: null, agent: "", failed: false });
  renderFiles();
  if (!$("files-dialog").open) $("files-dialog").showModal();
  $("files-heading").focus();
  loadFiles();
}

async function loadFiles() {
  const read = ++files.reads;
  try {
    const r = await api("GET", "/api/v1/admin/attachments");
    if (read !== files.reads) return;
    files.list = r.files;
    files.failed = false;
  } catch (e) {
    if (e.status === 401 || read !== files.reads) return;
    files.failed = files.list === null;
    flash(`Could not load the files: ${e.message}`, true);
  }
  renderFiles();
}

function renderFiles() {
  // The chosen agent stays when its last file goes: the button must not turn
  // into deleting everyone else's.
  const ends = [...new Set([...(files.list || []).flatMap(fileEnds), files.agent].filter(Boolean))].map((id) => [id, fileEndName(id)])
    .sort((a, b) => a[1].localeCompare(b[1]));
  const select = $("files-agent");
  select.replaceChildren(el("option", { value: "", text: "Every agent" }), ...ends.map(([id, name]) => el("option", { value: id, text: name })));
  select.value = files.agent;
  const shown = filesShown();
  const all = $("files-delete");
  all.hidden = shown.length < 2;
  all.textContent = `Delete ${files.agent ? "these" : "all"} ${shown.length}`;
  const body = $("files-body");
  const scroll = body.scrollTop;
  const empty = (text) => body.replaceChildren(el("p", { class: "starred-empty", text }));
  if (!files.list) empty(files.failed ? "The files could not be loaded. Close this and try again." : "Loading…");
  else if (!shown.length) empty(files.agent ? `No files of ${fileEndName(files.agent)}.` : "No files. Those agents send each other, and you, are kept a few days and show here.");
  else body.replaceChildren(el("ul", { class: "grid gap-2" }, shown.map(fileItem)));
  body.scrollTop = scroll;
}

function fileItem(f) {
  const [from, to] = fileEnds(f);
  const where = f.group ? `group ${f.group}` : to ? fileEndName(to) : "everyone";
  return el("li", { class: "file-item" },
    el("strong", { dir: "auto", text: f.name }),
    el("span", { text: `${fileEndName(from)} to ${where} · ${fmtSize(f.size)}` }),
    el("span", { text: `Sent ${fmtTime(f.sent_at)} · kept until ${fmtDay(f.expires_at)}` }),
    f.in_task ? el("span", { text: "The work of a task that is not over." }) : null,
    el("button", { type: "button", class: "icon-btn file-delete", title: "Delete", "aria-label": `Delete ${f.name}, from ${fileEndName(from)}`,
      onclick: () => deleteFiles([f]) }, chatIcon(["M3 6h18", "M8 6V4h8v2", "M19 6l-1 14H6L5 6", "M10 11v5", "M14 11v5"], "size-4")));
}

// Deletes `list` from the bus, once confirmed: there is no way back.
async function deleteFiles(list) {
  const one = list.length === 1;
  if (list.some((f) => f.in_task === undefined)) {
    // A message does not say which are the work of a task.
    try {
      const all = new Map((await api("GET", "/api/v1/admin/attachments")).files.map((f) => [f.key, f]));
      list = list.map((f) => ({ ...f, in_task: Boolean(all.get(f.key)?.in_task) }));
    } catch (e) {
      if (e.status !== 401) flash(`Could not delete: ${e.message}`, true);
      return;
    }
  }
  const inTask = list.filter((f) => f.in_task).length;
  const sure = await ask(one ? "Delete this file?" : `Delete ${list.length} files?`,
    `Nobody will be able to download ${one ? "it" : "them"} again. Copies already downloaded stay on their machines: delete those there.${
      inTask ? ` ${one ? "It is" : `${inTask} of them ${inTask === 1 ? "is" : "are"}`} the work of a task that is not over: whoever takes it over will not have it.` : ""}`,
    one ? "Delete file" : `Delete ${list.length} files`, true,
    el("ul", { class: "grid gap-1 text-sm" }, list.slice(0, 5).map((f) => el("li", { class: "wrap-anywhere", text: f.name })),
      list.length > 5 ? el("li", { class: "text-muted-foreground", text: `and ${list.length - 5} more` }) : null));
  if (!sure) return;
  try {
    const left = new Set();
    // In parts: koined takes a request of up to 1 MiB.
    for (let at = 0; at < list.length; at += 500) {
      const keys = list.slice(at, at + 500).map((f) => f.key);
      for (const key of (await api("POST", "/api/v1/admin/attachments/delete", { keys })).failed) left.add(key);
      markDeleted(new Set(keys.filter((key) => !left.has(key))));
    }
    if (left.size) flash(`${plural(left.size, "file")} could not be deleted. Try again.`, true);
    else flash(one ? "File deleted." : `${list.length} files deleted.`);
  } catch (e) {
    if (e.status !== 401) flash(`Could not delete: ${e.message}`, true);
  }
  if ($("files-dialog").open) loadFiles();
}

// The open chat and the starred messages no longer offer them.
function markDeleted(keys) {
  for (const a of [...(state.chat?.entries.values() || []), ...(starred.list || [])].flatMap((m) => m.attachments || [])) {
    if (keys.has(a.key)) a.available = false;
  }
  for (const link of document.querySelectorAll("a.chat-file")) {
    const key = [...keys].find((k) => link.getAttribute("href") === fileUrl(k));
    if (key) link.replaceWith(fileNode({ key, name: link.download, available: false }));
  }
}

$("files-open").addEventListener("click", openFiles);
$("files-agent").addEventListener("change", (ev) => { files.agent = ev.target.value; renderFiles(); });
$("files-delete").addEventListener("click", () => deleteFiles(filesShown()));
for (const id of ["files-back", "files-close"]) $(id).addEventListener("click", () => $("files-dialog").close());

$("starred-open").addEventListener("click", () => openStarred());
$("starred-chat").addEventListener("change", (ev) => { starred.chat = ev.target.value; renderStarred(); });
for (const id of ["starred-back", "starred-close"]) $(id).addEventListener("click", () => $("starred-dialog").close());

// ----- a message in its place -----

// Opens the chat of `m` at `m`, with the messages around it. Unless they
// are the latest, that reads nothing and leaves what arrives out.
async function openMessage(m) {
  let r;
  try {
    r = await api("GET", `${messageUrl(m)}/context`);
  } catch (e) {
    if (e.status === 404) { flash("That message is no longer kept.", true); loadStarred(); }
    else if (e.status !== 401) flash(`Could not open the message: ${e.message}`, true);
    return;
  }
  $("starred-dialog").close();
  const key = messageKey(m);
  const [kind, id] = splitKey(messageChat(m));
  const [namespace, name] = id.split(":");
  const known = kind === "group" ? state.groups.find((g) => g.id === id) : null;
  if (!r.more_after && (kind === "agent" || known)) {
    await (known ? openGroupChat(known) : openChat(id));
    jumpToNode(nodeOf(key));
    return;
  }
  // A group that was deleted still has its messages.
  const group = kind === "group" ? known || { id, namespace, name, description: "", members: [] } : null;
  showChat({ id, group }, group ? "Write to the group…" : "Write to the agent…");
  state.chat.attachments = r.attachments;
  renderChatHeader();
  drawHistory(r.messages, r);
  jumpToNode(nodeOf(key));
}

const nodeOf = (key) => $("chat-log").querySelector(`[data-key="${CSS.escape(key)}"]`);

// The button over the messages: to those that arrived, or, in an older
// view, to the latest.
function setJump(history) {
  $("chat-jump").hidden = !history;
  $("chat-jump-text").textContent = history ? "Latest messages" : "New messages";
}

// Draws `messages` as an older part of the open chat, with buttons for the
// ones before and after.
function drawHistory(messages, { more_before, more_after }) {
  const chat = state.chat;
  const log = $("chat-log");
  Object.assign(chat, { history: { messages, more_before, more_after }, entries: new Map(), byId: new Map(), lastSent: null });
  log.setAttribute("aria-live", "off");
  log.replaceChildren();
  if (more_before) log.append(moreMessages("Show older messages", "before"));
  for (const m of messages) appendMessage(m);
  if (more_after) log.append(moreMessages("Show newer messages", "after"));
  // A deleted group has no live chat to go to.
  setJump(!chat.group || state.groups.some((g) => g.id === chat.id));
}

const moreMessages = (text, side) => {
  const btn = button(text, () => loadAround(side, btn), "ghost");
  btn.classList.add("chat-older");
  return btn;
};

// Adds the messages at one side of the older view, keeping the reader's
// place.
async function loadAround(side, btn) {
  const chat = state.chat;
  const { messages, more_before, more_after } = chat.history;
  const edge = side === "before" ? messages[0] : messages.at(-1);
  btn.disabled = true;
  let r;
  try {
    r = await api("GET", `${messageUrl(edge)}/context`);
  } catch (e) {
    btn.disabled = false;
    if (e.status !== 401) flash(e.status === 404 ? "These messages are no longer kept." : `Could not load more messages: ${e.message}`, true);
    return;
  }
  if (state.chat !== chat || !chat.history) return;
  const have = new Set(messages.map(messageKey));
  const more = r.messages.filter((m) => !have.has(messageKey(m)));
  const at = r.messages.findIndex((m) => messageKey(m) === messageKey(edge));
  const older = r.messages.slice(0, at).filter((m) => more.includes(m));
  const newer = r.messages.slice(at + 1).filter((m) => more.includes(m));
  const log = $("chat-log");
  const anchor = messageKey(edge);
  const top = nodeOf(anchor).getBoundingClientRect().top;
  if (side === "before") drawHistory([...older, ...messages], { more_before: r.more_before, more_after });
  else drawHistory([...messages, ...newer], { more_before, more_after: r.more_after });
  const node = nodeOf(anchor);
  log.scrollTop += node.getBoundingClientRect().top - top;
  node.focus({ preventScroll: true });
}

// The open chat at its latest messages.
function reopenChat() {
  const { id, group } = state.chat;
  const known = group && state.groups.find((g) => g.id === id);
  if (group && !known) { flash("This group was deleted: only its messages are left.", true); return; }
  if (known) openGroupChat(known); else openChat(id);
}

// ----- the members panel (a sheet on phones) -----

function closeAside(focusToggle = true) {
  const aside = $("chat-aside");
  if (!aside.hasAttribute("data-open")) return;
  delete aside.dataset.open;
  $("chat-members-toggle").setAttribute("aria-expanded", "false");
  if (focusToggle) $("chat-members-toggle").focus();
}

$("chat-members-toggle").addEventListener("click", () => {
  const aside = $("chat-aside");
  if (aside.hasAttribute("data-open")) return closeAside();
  aside.dataset.open = "";
  $("chat-members-toggle").setAttribute("aria-expanded", "true");
  $("chat-members-heading").focus();
});
$("chat-back").addEventListener("click", () => {
  if ($("chat-aside").hasAttribute("data-open")) closeAside();
  else closeChat();
});
$("chat-close").addEventListener("click", () => closeChat());
$("chat-round").addEventListener("click", () => { if (state.chat?.round) jumpTo(state.chat.round.m.id); });
$("chat-jump").addEventListener("click", () => {
  if (state.chat?.history) { reopenChat(); return; }
  const log = $("chat-log");
  log.scrollTo({ top: log.scrollHeight, behavior: reducedMotion.matches ? "auto" : "smooth" });
  $("chat-jump").hidden = true;
});
$("chat-log").addEventListener("scroll", () => { if (!state.chat?.history && atBottom($("chat-log"))) $("chat-jump").hidden = true; }, { passive: true });

// ----- @mentions in a group chat -----

// The `@word` being typed right before the caret, if any.
function mentionQuery() {
  const box = $("chat-text");
  const before = box.value.slice(0, box.selectionStart);
  const m = /(?:^|\s)@([\w.-]*)$/.exec(before);
  return m ? { text: m[1].toLowerCase(), start: before.length - m[1].length - 1 } : null;
}

function hideMentions() {
  const list = $("chat-mentions");
  list.hidden = true;
  list.replaceChildren();
  $("chat-text").removeAttribute("aria-activedescendant");
  $("chat-text").setAttribute("aria-expanded", "false");
}

function renderMentions() {
  const g = state.chat?.group;
  const q = g && mentionsChoose(g) && mentionQuery();
  if (!q) return hideMentions();
  const online = (id) => agentOnline(g.namespace, id);
  const options = g.members
    .filter((id) => id.toLowerCase().startsWith(q.text) || agentName(g.namespace, id).toLowerCase().startsWith(q.text))
    .sort((a, b) => Number(online(b)) - Number(online(a)) || agentName(g.namespace, a).localeCompare(agentName(g.namespace, b)))
    .slice(0, 8);
  if (!options.length) return hideMentions();
  const list = $("chat-mentions");
  const active = Math.min(Number(list.dataset.active || 0), options.length - 1);
  list.dataset.active = String(active);
  list.replaceChildren(...options.map((id, i) => el("li", {
    id: `chat-mention-${i}`, role: "option", "aria-selected": String(i === active), "data-member": id,
    class: "chat-mention",
    // Keep the focus (and a phone's keyboard) in the box.
    onmousedown: (ev) => { ev.preventDefault(); pickMention(id); },
  },
  avatar(agentName(g.namespace, id), `${g.namespace}:${id}`),
  el("span", { class: "grid min-w-0" },
    el("span", { class: "truncate font-medium", text: agentName(g.namespace, id) }),
    el("span", { class: "text-muted-foreground truncate text-xs",
      text: [online(id) ? "online" : "offline", agentName(g.namespace, id) !== id ? id : null].filter(Boolean).join(" · ") })))));
  list.hidden = false;
  $("chat-text").setAttribute("aria-expanded", "true");
  $("chat-text").setAttribute("aria-activedescendant", `chat-mention-${active}`);
}

function pickMention(id) {
  const box = $("chat-text");
  const q = mentionQuery();
  if (!q) return;
  box.setRangeText(`@${agentName(state.chat.group.namespace, id)} `, q.start, box.selectionStart, "end");
  hideMentions();
  renderRecipients();
}

// Writes `text` at the caret, after a space if it would stick to a word.
function insertAtCaret(text) {
  const box = $("chat-text");
  const start = box.selectionStart ?? box.value.length;
  const end = box.selectionEnd ?? start;
  const space = start > 0 && !/\s/.test(box.value[start - 1]) ? " " : "";
  box.focus();
  box.setRangeText(space + text, start, end, "end");
  box.dispatchEvent(new Event("input"));
}

function mentionMember(name) {
  closeAside(false);
  insertAtCaret(`@${name} `);
}

// Buttons beside the box keep the focus (and a phone's keyboard) in it.
for (const id of ["chat-mention", "chat-send"]) $(id).addEventListener("mousedown", (ev) => ev.preventDefault());
$("chat-mention").addEventListener("click", () => insertAtCaret("@"));

$("chat-text").addEventListener("input", () => {
  delete $("chat-mentions").dataset.active;
  autosize();
  renderMentions();
  renderRecipients();
});
$("chat-text").addEventListener("click", renderMentions);
$("chat-text").addEventListener("blur", hideMentions);

$("chat-text").addEventListener("keydown", (ev) => {
  const list = $("chat-mentions");
  if (!list.hidden && !ev.ctrlKey && !ev.metaKey) {
    const n = list.children.length;
    const active = Number(list.dataset.active || 0);
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      list.dataset.active = String((active + (ev.key === "ArrowDown" ? 1 : n - 1)) % n);
      renderMentions();
      return;
    }
    if (ev.key === "Enter" || ev.key === "Tab") {
      ev.preventDefault();
      pickMention(list.children[active].dataset.member);
      return;
    }
    if (ev.key === "Escape") {
      // Close the list, not the dialog.
      ev.preventDefault();
      hideMentions();
      return;
    }
  }
  if (ev.key !== "Enter" || ev.isComposing) return;
  // Enter sends and Shift+Enter adds a line; on a touch screen Enter adds
  // a line and the button sends. Ctrl+Enter always sends.
  if (ev.ctrlKey || ev.metaKey || (!ev.shiftKey && !coarsePointer.matches)) {
    ev.preventDefault();
    $("chat-form").requestSubmit();
  }
});

$("chat-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const chat = state.chat;
  const text = $("chat-text").value;
  if (!text.trim() && !chat.files.length) return;
  if ($("chat-send").disabled) return;
  const form = new FormData();
  form.append("text", text);
  for (const f of chat.files) form.append("file", f, f.name);
  if (chat.group && mentionsChoose(chat.group)) for (const id of mentionedMembers(chat.group, text)) form.append("to", id);
  $("chat-send").disabled = true;
  try {
    let m;
    if (chat.group) {
      const r = await api("POST", `${groupUrl(chat.group)}/messages`, form);
      m = { ...r.sent[0], peers: r.sent.map((s) => s.peer.slice(chat.group.namespace.length + 1)) };
      const names = r.offline.map((id) => agentName(chat.group.namespace, id));
      if (names.length) flash(`Offline, not sent: ${names.join(", ")}.`);
    } else {
      m = await api("POST", `/api/v1/admin/conversations/${encodeURIComponent(chat.id)}`, form);
    }
    if (state.chat === chat && chat.history) {
      reopenChat();
    } else if (state.chat === chat) {
      if (chat.group || !$("chat-log").querySelector(`[data-id="${CSS.escape(m.id)}"]`)) appendMessage(m);
      $("chat-text").value = "";
      chat.files = [];
      renderChatFiles();
      autosize();
    }
  } catch (e) {
    if (e.status !== 401) flash(`Not sent: ${e.message}`, true);
  } finally {
    if (state.chat === chat) renderChatHeader();
  }
});

$("chat-panel").addEventListener("keydown", (ev) => {
  if (ev.key !== "Escape" || ev.defaultPrevented) return;
  // On a phone, Escape (or the back gesture) first closes the members sheet.
  if (phoneWidth.matches && $("chat-aside").hasAttribute("data-open")) closeAside();
  else if (phoneWidth.matches) closeChat();
  else return;
  ev.preventDefault();
});

// ----- who is on the other side -----

// The open chat's agent or group, as its contact card: what it is, where,
// and what can be done with it.
function openChatInfo() {
  if (!state.chat) return;
  const dialog = $("chat-info-dialog");
  renderChatInfo();
  if (!dialog.open) dialog.showModal();
  $("chat-info-heading").focus();
}

function infoSection(title, ...children) {
  return el("section", { class: "info-section" }, el("h3", { class: "info-section-title", text: title }), ...children);
}

// Leaves the card, then does `run`.
const infoAction = (text, run, variant) => button(text, () => { $("chat-info-dialog").close(); run(); }, variant);

function favoriteAction() {
  const key = chatKey(state.chat);
  const on = state.favorites.has(key);
  return button(on ? "Remove from favorites" : "Add to favorites", () => toggleFavorite(key));
}

function renderChatInfo() {
  if (!state.chat) return;
  const body = $("chat-info-body");
  const scroll = body.scrollTop;
  if (state.chat.group) renderGroupInfo(state.chat.group);
  else renderAgentInfo(state.chat.id);
  body.scrollTop = scroll;
}

function renderAgentInfo(id) {
  const row = agentRows().find((r) => r.id === id) || { id, agentId: id.slice(id.indexOf(":") + 1), namespace: id.split(":")[0], agent: null, card: null, kind: "", client: "", status: "no-card" };
  const { card, agent, kind, client, namespace, agentId } = row;
  const name = card?.alias || agentId;
  const line = agentLine(row);
  $("chat-info-heading").textContent = "Agent info";
  const groups = groupsOf(namespace, agentId);
  const canManageApprovals = agent?.enabled && card?.approvals?.includes(kind);
  $("chat-info-body").replaceChildren(...[
    el("div", { class: "info-hero" },
      agentAvatar(name, id, kind),
      el("p", { class: "info-name", text: name }),
      el("p", { class: "info-sub", "data-tone": line.tone }, el("span", { class: "chat-item-dot", "aria-hidden": "true" }), el("span", { text: line.text })),
      card ? el("p", { class: "info-sub" }, clientIcon(kind, client), el("span", { text: [client, card.host && hostName(card.host)].filter(Boolean).join(" on ") })) : null),
    infoSection("Details", el("dl", { class: "info-facts" }, agentFacts(row).flatMap(([k, v, title]) => [el("dt", { text: k }), el("dd", { text: v, title })]))),
    agent && state.proposals ? infoSection("Role",
      el("p", { class: roleOf(id) ? "text-sm wrap-anywhere whitespace-pre-wrap" : "info-empty" }, roleOf(id) ? shownText(roleOf(id).role) : "No role: nobody has said what it does."),
      roleOf(id) ? el("p", { class: "text-muted-foreground text-xs", text: roleChanged(roleOf(id)) }) : null,
      el("div", { class: "flex" }, infoAction("Edit role", () => openRole(id)))) : null,
    infoSection(groups.length ? `Groups · ${groups.length}` : "Groups",
      groups.length
        ? el("ul", { class: "info-list" }, groups.map((g) => el("li", {}, el("button", {
          type: "button", class: "info-row", onclick: () => { $("chat-info-dialog").close(); openGroupChat(g); },
        }, groupAvatar(g), el("span", { class: "info-row-text" },
          el("strong", { class: "truncate", text: groupLabel(g) }),
          el("span", { class: "info-row-line truncate", text: g.description ? g.description.split("\n")[0] : groupStats(g) }))))))
        : el("p", { class: "info-empty", text: "In no group." })),
    el("div", { class: "info-actions" },
      favoriteAction(),
      agent ? infoAction("Change picture", () => openPicture(id)) : null,
      infoAction("Starred messages", () => openStarred(chatKey(state.chat))),
      infoAction("Activity", () => openActivity(id)),
      quotaState(card) ? infoAction("Quota details", () => openQuota(id)) : null,
      canManageApprovals ? infoAction("Tool approvals", () => openApprovals(id)) : null),
  ].filter(Boolean));
}

function renderGroupInfo(g) {
  const online = g.members.filter((id) => agentOnline(g.namespace, id)).length;
  $("chat-info-heading").textContent = "Group info";
  const members = g.members
    .map((agentId) => ({ agentId, id: `${g.namespace}:${agentId}`, card: state.cards.get(`${g.namespace}:${agentId}`) }))
    .sort((a, b) => Boolean(b.card?.online) - Boolean(a.card?.online) || agentName(g.namespace, a.agentId).localeCompare(agentName(g.namespace, b.agentId)));
  const rowOf = (id) => agentRows().find((r) => r.id === id);
  $("chat-info-body").replaceChildren(
    el("div", { class: "info-hero" },
      groupAvatar(g),
      el("p", { class: "info-name", text: groupShown(g) }),
      el("p", { class: "info-sub", text: `Group · ${online} of ${plural(g.members.length, "member")} online` })),
    infoSection("Name",
      el("dl", { class: "info-facts" },
        el("dt", { text: "Shown here" }), el("dd", { text: groupShown(g) }),
        el("dt", { text: "For the agents" }), el("dd", { text: g.name }),
        el("dt", { text: "Namespace" }), el("dd", { text: g.namespace }),
        el("dt", { text: "Mode" }), el("dd", { text: modeLabel(g.mode) }))),
    infoSection("Purpose",
      el("p", { class: `info-text${g.description ? "" : " info-empty"}`, text: g.description || "No description yet." })),
    state.norms ? el("section", { class: "info-section" }, normSection(g, "info-section-title")) : null,
    infoSection(`Members · ${g.members.length}`,
      members.length
        ? el("ul", { class: "info-list" }, members.map(({ agentId, id, card }) => {
          const name = agentName(g.namespace, agentId);
          const r = rowOf(id);
          const line = r ? agentLine(r) : { tone: "off", text: "No card" };
          return el("li", {}, el("button", {
            type: "button", class: "info-row", "data-tone": line.tone, disabled: !card, title: id,
            onclick: () => { $("chat-info-dialog").close(); openChat(id); },
          }, agentAvatar(name, id, card?.kind), el("span", { class: "info-row-text" },
            el("strong", { class: "truncate", text: name }),
            el("span", { class: "info-row-line" }, el("span", { class: "chat-item-dot", "aria-hidden": "true" }), el("span", { class: "truncate", text: line.text })))));
        }))
        : el("p", { class: "info-empty", text: "No members yet." })),
    el("div", { class: "info-actions" },
      favoriteAction(),
      infoAction("Starred messages", () => openStarred(chatKey(state.chat))),
      online < g.members.length ? infoAction(openAgentsLabel(g), () => openGroupOpen(g)) : null,
      infoAction("Rename group", () => openGroupRename(g)),
      infoAction("Manage in Groups", () => { showView("groups"); renderGroups(g.id); })),
  );
}

$("chat-avatar").addEventListener("click", openChatInfo);
// The name opens it too, as in a messaging app; the picture is the button.
$("chat-head-info").addEventListener("click", (ev) => { if (!ev.target.closest("button, a")) openChatInfo(); });
$("chat-info-back").addEventListener("click", () => $("chat-info-dialog").close());
$("chat-info-close").addEventListener("click", () => $("chat-info-dialog").close());

// ----- the list of chats -----

// An agent's picture: its initial, with its client's icon in a corner.
function agentAvatar(name, seed, kind) {
  const icon = clientIcon(kind, clientNames.get(kind) || kind);
  return el("span", { class: "chat-person" }, avatar(name, seed), icon ? el("span", { class: "client-badge" }, icon) : null);
}

function groupAvatar(g) {
  const words = groupShown(g).split(/[\s_.-]+/).filter(Boolean);
  const letters = (words.length > 1 ? words[0][0] + words[1][0] : groupShown(g).slice(0, 2)).toUpperCase();
  return el("span", { class: "chat-group-avatar", "aria-hidden": "true", text: letters });
}

// How an agent is, in a few words, for the list.
function agentLine(row) {
  const { agent, card } = row;
  const project = card?.cwd ? projectName(card.cwd) : "";
  if (agent && !agent.enabled) return { tone: "danger", text: "Disabled", note: "Disabled" };
  if (card?.online && card.quota_pause) return { tone: "wait", text: "Paused: quota reserve reached", note: "Quota pause" };
  if (card?.online) return { tone: "on", text: project ? `Online · ${project}` : "Online" };
  const off = offlineWord(row.id);
  return { tone: "off", text: project ? `${off} · ${project}` : off };
}

const capitalize = (text) => text.charAt(0).toLocaleUpperCase() + text.slice(1);

// When a chat's latest message was: the time today, then "yesterday", the
// weekday within a week, else the date, all in the browser's language.
function lastMessageTime(ms) {
  if (!ms) return null;
  const d = new Date(ms);
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const days = Math.floor((today - new Date(d).setHours(0, 0, 0, 0)) / 86400000);
  const text = days <= 0 ? d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : days === 1 ? capitalize(new Intl.RelativeTimeFormat([], { numeric: "auto" }).format(-1, "day"))
    : days < 7 ? d.toLocaleDateString([], { weekday: "short" })
    : d.toLocaleDateString([], { day: "numeric", month: "short" });
  return el("time", { class: "chat-item-last tabular-nums", datetime: d.toISOString(), title: d.toLocaleString(), text });
}

// The beginning of a message on one line, without the Markdown marks that
// would only get in the way. koined sends the text of a list already cut.
const PREVIEW_CHARS = 160;
function previewText(text) {
  const line = Array.from((text || "").slice(0, 2000).trim().replace(/\s+/g, " ")).slice(0, PREVIEW_CHARS).join("");
  return line
    .replace(/```[\w+-]*/g, " ")
    // Links and images keep their text, also when the cut fell in the URL.
    .replace(/!?\[([^\]]*)\]\((?:[^)]*\)|[^)]*$)/g, "$1")
    .replace(/\*\*(\S[^*]*)\*\*/g, "$1")
    .replace(/(^|\s)\*\*(?=\w)/g, "$1")
    .replace(/`/g, "")
    .replace(/^(?:#{1,6}|>|[-*+]) /, "")
    .replace(/ #{1,6} /g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

// The latest message of the chat `key` in a line; `names` says who wrote it
// (in a group). Empty if the chat has none.
function lastMessageLine(key, names = null) {
  const m = state.lastMessage.get(key);
  if (!m) return "";
  const text = previewText(m.text) || (m.files ? `Sent ${plural(m.files, "file")}` : "");
  if (!text) return "";
  if (m.sent) return `You: ${text}`;
  return names ? `${names(m.from)}: ${text}` : text;
}

// One chat. `tone` colours the dot, which `status` puts in words; `note` is
// something about the agent that must not go unseen.
function chatItem({ key, active, waiting, asks, avatarNode, name, line, note, status, tone, right, unread, onclick, title }) {
  return el("li", {},
    el("button", {
      type: "button", class: "chat-item", "aria-current": active ? "true" : undefined, "data-tone": tone,
      "data-waiting": waiting ? "" : undefined, "data-key": key, title, onclick,
    },
    avatarNode,
    el("span", { class: "chat-item-text" },
      el("span", { class: "chat-item-top" }, el("strong", { class: "chat-item-name", text: name }), right || null),
      el("span", { class: "chat-item-line" },
        tone ? el("span", { class: "chat-item-dot", "aria-hidden": "true" }) : null,
        status ? el("span", { class: "sr-only", text: `${status}. ` }) : null,
        note ? el("span", { class: "chat-item-note", text: note }) : null,
        asks ? el("span", { class: "chat-item-note", text: "Needs your answer" }) : null,
        el("span", { class: "truncate", dir: "auto", text: line }))),
    unread ? el("span", { class: "chat-item-unread tabular-nums", "aria-label": plural(unread, "unread message"), text: unread > 99 ? "99+" : String(unread) }) : null));
}

// What the list keeps in this browser: whether the favourites are folded.
// Browsers may still keep the sections of earlier versions, and the
// favourites, which now live on the bus: `favorites` are the ones not moved
// there yet.
const CHATS_PREFS_KEY = "koine.chats.v1";
const chatsPrefs = (() => {
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(CHATS_PREFS_KEY)); } catch { /* use defaults */ }
  return {
    favorites: new Set(Array.isArray(saved?.favorites) ? saved.favorites : []),
    folded: new Set(Array.isArray(saved?.folded) ? saved.folded.filter((id) => id === "favorites") : []),
  };
})();

function saveChatsPrefs() {
  try {
    const { favorites, folded } = chatsPrefs;
    localStorage.setItem(CHATS_PREFS_KEY, JSON.stringify({ favorites: favorites.size ? [...favorites] : undefined, folded: [...folded] }));
  } catch { /* kept until the page reloads */ }
}

const chatKey = (chat) => (chat.group ? `group:${chat.group.id}` : `agent:${chat.id}`);

const favoriteUrl = (key) => {
  const at = key.indexOf(":");
  return `/api/v1/admin/favorites/${key.slice(0, at)}/${encodeURIComponent(key.slice(at + 1))}`;
};
const favoriteIntents = new Map(); // key -> whether it should be one, until the bus answers
let favoriteQueue = Promise.resolve(); // changes go out in order
let favoritesRead = 0; // lists the feed brought
let movingFavorites = false;

// The favourites as the bus has them, with what is still on its way there.
function setFavorites(list) {
  state.favorites = new Set([...(list || []).map((f) => `${f.kind}:${f.id}`), ...chatsPrefs.favorites]);
  for (const [key, on] of favoriteIntents) showFavorite(key, on);
  renderFavorites();
}

function showFavorite(key, on) {
  if (on) state.favorites.add(key); else state.favorites.delete(key);
}

function renderFavorites() {
  renderChatFavorite();
  renderChats();
  if ($("chat-info-dialog").open) renderChatInfo();
}

// Shows the change at once and takes it back if the bus refuses it.
function toggleFavorite(key) {
  const on = !state.favorites.has(key);
  // The reader decides now: nothing left to move for this one.
  if (chatsPrefs.favorites.delete(key)) saveChatsPrefs();
  favoriteIntents.set(key, on);
  showFavorite(key, on);
  renderFavorites();
  favoriteQueue = favoriteQueue.then(async () => {
    try {
      await api(on ? "PUT" : "DELETE", favoriteUrl(key));
    } catch (e) {
      // A later change of the same chat has the last word.
      if (favoriteIntents.get(key) === on) {
        showFavorite(key, !on);
        renderFavorites();
      }
      if (e.status !== 401) flash(`Could not change the favorite: ${e.message}`, true);
    }
    if (favoriteIntents.get(key) === on) favoriteIntents.delete(key);
  });
}

// Moves to the bus the favourites an earlier version kept in this browser,
// each one once: those that fail stay here for the next try, and those moved
// are forgotten, so removing one later is for good.
async function moveLocalFavorites() {
  if (movingFavorites || !chatsPrefs.favorites.size) return;
  movingFavorites = true;
  try {
    for (const key of [...chatsPrefs.favorites]) {
      // Changed by hand meanwhile.
      if (!chatsPrefs.favorites.has(key)) continue;
      try {
        await api("PUT", favoriteUrl(key));
      } catch (e) {
        // Its agent or group is gone; anything else is worth another try.
        if (e.status !== 404 && e.status !== 400) return;
        state.favorites.delete(key);
      }
      chatsPrefs.favorites.delete(key);
      saveChatsPrefs();
    }
    renderFavorites();
  } finally {
    movingFavorites = false;
  }
}

function renderChatFavorite() {
  const on = Boolean(state.chat) && state.favorites.has(chatKey(state.chat));
  const btn = $("chat-favorite");
  btn.setAttribute("aria-pressed", String(on));
  btn.setAttribute("aria-label", on ? "Remove from favorites" : "Add to favorites");
  btn.title = btn.getAttribute("aria-label");
}

$("chat-favorite").addEventListener("click", () => {
  if (state.chat) toggleFavorite(chatKey(state.chat));
});

// A section of the list, without a title if there is nothing to tell it
// from. One that folds stays as the reader left it; while searching it shows.
function chatSection(id, title, items, { foldable = true, searching = false } = {}) {
  if (!items.length) return null;
  const list = el("ul", { class: "chat-section-list" }, items);
  if (!foldable) return el("section", { class: "chat-section" }, title ? el("h2", { class: "chat-section-title", text: title }) : null, list);
  return el("details", {
    class: "chat-section", "data-section": id, open: searching || !chatsPrefs.folded.has(id),
    ontoggle: (ev) => {
      if (searching || !ev.currentTarget.isConnected) return;
      const open = ev.currentTarget.open;
      if (open === !chatsPrefs.folded.has(id)) return;
      if (open) chatsPrefs.folded.delete(id);
      else chatsPrefs.folded.add(id);
      saveChatsPrefs();
    },
  }, el("summary", { class: "chat-section-title" },
    el("span", { class: "chat-section-chevron", "aria-hidden": "true" }),
    el("span", { text: title }),
    el("span", { class: "chat-section-count tabular-nums", text: String(items.length) })), list);
}

// Most chats shown first because an agent there asks something.
const MAX_ASKING = 5;

function renderChats() {
  const list = $("chats-list");
  if (!list) return;
  const query = $("chats-search").value.trim().toLowerCase();
  const match = (...texts) => !query || texts.some((t) => t && t.toLowerCase().includes(query));
  const now = Date.now();
  const rows = agentRows().filter((r) => r.card && match(r.card.alias, r.agentId, r.host && hostName(r.host), r.client, r.card.cwd && projectName(r.card.cwd)));
  const pending = new Map();
  for (const a of activeApprovals(now)) if (!pending.has(a.agent)) pending.set(a.agent, a);
  const nameOf = (r) => r.card?.alias || r.agentId;
  const lastOf = (key) => state.lastAt.get(key) || 0;
  // `asks`: "mark" beside its latest message, or "show" the question in its
  // place, where the section says what it is.
  const agentEntry = (r, waiting, asks = null) => {
    const name = nameOf(r);
    const asked = asks === "show" && state.questions.get(`agent:${r.id}`);
    const last = asked ? asked.at : lastOf(`agent:${r.id}`);
    const status = agentLine(r);
    const latest = asked ? previewText(asked.text) : lastMessageLine(`agent:${r.id}`);
    return chatItem({
      key: `${waiting ? "wait" : "agent"}:${r.id}`, waiting: Boolean(waiting),
      active: state.chat && !state.chat.group && state.chat.id === r.id,
      asks: asks === "mark",
      avatarNode: agentAvatar(name, r.id, r.kind),
      name,
      line: waiting ? `Asks to run ${waiting.tool}: ${waiting.summary}` : latest || status.text,
      note: waiting || !latest ? null : status.note,
      status: waiting || !latest || status.note ? null : status.text,
      tone: waiting ? "wait" : status.tone,
      title: `${name} · ${r.id}\n${status.text}`,
      right: waiting
        ? approvalClock(waiting, "chat-item-time tabular-nums", true, now)
        : lastMessageTime(last),
      unread: state.unread.get(r.id) || 0,
      onclick: () => openChat(r.id),
    });
  };
  const fav = (key) => state.favorites.has(key);
  const searching = Boolean(query);
  const openId = state.chat && !state.chat.group ? state.chat.id : null;
  // A chat shows once it has a message, or while it waits for you, is a
  // favourite or is open; searching finds every agent, to start a chat.
  const listed = (r) => searching || state.lastAt.has(`agent:${r.id}`) || pending.has(r.id)
    || fav(`agent:${r.id}`) || r.id === openId;
  const waiting = rows.filter((r) => pending.has(r.id)).map((r) => agentEntry(r, pending.get(r.id)));
  const rest = rows.filter((r) => !pending.has(r.id) && listed(r));
  const groupLast = (g) => lastOf(`group:${g.namespace}:${g.name}`);
  const groupEntry = (g, asks) => {
    const here = g.members.filter((id) => agentOnline(g.namespace, id)).length;
    const online = `${here} of ${g.members.length} online`;
    const asked = asks === "show" && state.questions.get(`group:${g.namespace}:${g.name}`);
    const latest = asked ? `${agentName(g.namespace, asked.from)}: ${previewText(asked.text)}` : lastMessageLine(`group:${g.namespace}:${g.name}`, (id) => agentName(g.namespace, id));
    return chatItem({
      key: `group:${g.id}`,
      active: state.chat?.group?.id === g.id,
      asks: asks === "mark",
      avatarNode: groupAvatar(g),
      name: groupLabel(g),
      line: latest || [online, g.description].filter(Boolean).join(" · "),
      status: latest ? online : null,
      tone: here ? "on" : "off",
      title: [groupShown(g), online, g.description].filter(Boolean).join("\n"),
      right: lastMessageTime(asked ? asked.at : groupLast(g)),
      unread: state.groupUnread.get(g.id) || 0,
      onclick: () => openGroupChat(g),
    });
  };
  const groups = state.groups.filter((g) => match(groupShown(g), g.name, g.description, ...g.members.map((id) => agentName(g.namespace, id))));
  // Agents and groups together, the latest message first; those without one
  // at the end, by name.
  const chats = [
    ...groups.map((g) => ({ key: `group:${g.id}`, last: groupLast(g), name: groupShown(g), entry: (asks) => groupEntry(g, asks) })),
    ...rest.map((r) => ({ key: `agent:${r.id}`, last: lastOf(`agent:${r.id}`), name: nameOf(r), entry: (asks) => agentEntry(r, null, asks) })),
  ].sort((a, b) => b.last - a.last || a.name.localeCompare(b.name));
  const entries = (list) => list.map((c) => c.entry(placed.has(c.key) ? "show" : state.questions.has(c.key) ? "mark" : null));
  // The questions left longest go first, a handful: more would push down
  // what is new, and those are marked in their place.
  const asking = chats.filter((c) => state.questions.has(c.key))
    .sort((a, b) => state.questions.get(a.key).at - state.questions.get(b.key).at).slice(0, MAX_ASKING);
  const placed = new Set(asking.map((c) => c.key));
  // A favourite shows only among the favourites, unless it is waiting.
  const favorites = entries(chats.filter((c) => fav(c.key) && !placed.has(c.key)));
  const scroll = list.scrollTop;
  // Drawing the list again keeps the focus on the same chat.
  const focused = list.contains(document.activeElement) ? document.activeElement.dataset.key : null;
  list.replaceChildren(...[
    chatSection("waiting", "Waiting for you", waiting, { foldable: false }),
    chatSection("asking", "Need your answer", entries(asking), { foldable: false }),
    chatSection("favorites", "Favorites", favorites, { searching }),
    chatSection("recent", waiting.length || asking.length || favorites.length ? "Recent" : null, entries(chats.filter((c) => !fav(c.key) && !placed.has(c.key))), { foldable: false }),
  ].filter(Boolean));
  list.scrollTop = scroll;
  if (focused) list.querySelector(`[data-key="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
  const nothing = !state.cards.size && !state.groups.length;
  $("chats-empty").hidden = !(nothing && state.agentsLoaded);
  if (!list.children.length && !nothing) {
    list.replaceChildren(el("p", { class: "chat-list-none",
      text: query ? "No chats match." : "No conversations yet. Search for an agent, or open one from Agents." }));
  }
}

$("chats-search").addEventListener("input", renderChats);

// ---------- groups ----------

const groupsOf = (namespace, agentId) =>
  state.groups.filter((g) => g.namespace === namespace && g.members.includes(agentId));

// The name a group shows: the one given in the panel, or its own.
const groupShown = (g) => g.alias || g.name;

function groupLabel(g) {
  const namespaces = new Set(state.groups.map((x) => x.namespace));
  return namespaces.size > 1 ? `${groupShown(g)} · ${g.namespace}` : groupShown(g);
}

// The name shown for `<ns>:<group>`; the id itself for a group gone.
function groupIdShown(id) {
  const g = state.groups.find((x) => x.id === id);
  return g ? groupLabel(g) : id;
}

// The agent's groups; each one filters the list to its members, except while
// choosing agents, when the whole row only toggles the agent.
function groupChips(namespace, agentId, interactive = true) {
  const groups = groupsOf(namespace, agentId);
  if (!groups.length) return null;
  if (!interactive) return el("span", { class: "flex flex-wrap gap-1" }, groups.map((g) => el("span", { class: "chip", text: groupShown(g) })));
  return el("span", { class: "flex flex-wrap gap-1" },
    groups.map((g) => el("button", {
      type: "button", class: "chip", title: `Show only the group ${groupShown(g)}`, text: groupShown(g),
      onclick: (ev) => { ev.stopPropagation(); $("agents-group").value = g.id; renderAgents(); },
    })));
}

function updateGroupOptions() {
  updateAgentOptions("agents-group", new Map(state.groups.map((g) => [g.id, groupLabel(g)])));
}

let groupsLoad = 0;
async function loadGroups(preferredGroup) {
  const request = ++groupsLoad;
  try {
    const groups = await api("GET", "/api/v1/admin/groups");
    if (request !== groupsLoad) return;
    state.groups = groups.sort((a, b) => groupShown(a).localeCompare(groupShown(b)) || a.namespace.localeCompare(b.namespace));
    state.groupsLoaded = true;
    // An open group chat follows changes to its members.
    const fresh = state.chat?.group && state.groups.find((g) => g.id === state.chat.group.id);
    if (fresh) state.chat.group = fresh;
  } catch (e) {
    if (request !== groupsLoad) return;
    if (!state.groupsLoaded) $("groups-count").textContent = "Groups unavailable";
    if (e.status !== 401) flash(`Could not load groups: ${e.message}`, true);
    return;
  }
  renderGroups(preferredGroup);
  renderAgents();
}

const agentName = (namespace, agentId) => state.cards.get(`${namespace}:${agentId}`)?.alias || agentId;
const agentOnline = (namespace, agentId) => Boolean(state.cards.get(`${namespace}:${agentId}`)?.online);
const groupEntry = (id) => $(`group-entry-${id}`);

function renderGroups(preferredGroup) {
  const list = $("groups-list");
  const open = preferredGroup ?? list.querySelector("details[open]")?.dataset.group;
  const focused = document.activeElement?.closest("#groups-list [data-group]")?.dataset.group;
  list.replaceChildren(...state.groups.map((g) => groupCard(g, g.id === open)));
  updateAgentOptions("groups-namespace", new Map(state.groups.map((g) => [g.namespace, g.namespace])));
  $("groups-namespace").hidden = $("groups-namespace").options.length < 3 && !$("groups-namespace").value;
  filterGroups();
  renderNormReview();
  const target = preferredGroup ?? focused;
  if (target && !$("view-groups").hidden) {
    const row = groupEntry(target);
    (row && !row.hidden ? row.firstElementChild : $("groups-search")).focus({ preventScroll: !preferredGroup });
  }
}

function filterGroups() {
  const query = $("groups-search").value.trim().toLowerCase();
  const namespace = $("groups-namespace").value;
  $("groups-clear").hidden = !query && !namespace;
  if (!state.groupsLoaded) return;
  const terms = query ? query.split(/\s+/) : [];
  let shown = 0;
  for (const g of state.groups) {
    let matches = !namespace || g.namespace === namespace;
    if (matches && terms.length) {
      const searchable = [g.name, g.alias, g.namespace, g.description,
        ...g.members.map((id) => `${id} ${agentName(g.namespace, id)}`)].join(" ").toLowerCase();
      matches = terms.every((term) => searchable.includes(term));
    }
    groupEntry(g.id).hidden = !matches;
    if (matches) shown++;
  }
  const total = state.groups.length;
  $("groups-count").textContent = total ? `${shown === total ? total : `${shown} of ${total}`} ${total === 1 ? "group" : "groups"}` : "";
  $("groups-empty").hidden = total !== 0;
  $("groups-no-matches").hidden = !total || shown !== 0;
}

function clearGroupFilters() {
  $("groups-search").value = "";
  $("groups-namespace").value = "";
  filterGroups();
}

$("groups-search").addEventListener("input", filterGroups);
$("groups-namespace").addEventListener("change", filterGroups);
$("groups-clear").addEventListener("click", () => {
  clearGroupFilters();
  $("groups-search").focus();
});

function groupStats(g) {
  const connected = g.members.filter((id) => agentOnline(g.namespace, id)).length;
  return `${connected} of ${plural(g.members.length, "member")} online`;
}

function updateGroupPresence(groups = state.groups) {
  if ($("view-groups").hidden) return;
  for (const g of groups) {
    const row = groupEntry(g.id);
    row.querySelector(".group-stats").textContent = groupStats(g);
    for (const chip of row.querySelectorAll("[data-group-member]")) {
      const id = chip.dataset.groupMember;
      const online = agentOnline(g.namespace, id);
      chip.querySelector(".dot").classList.toggle("on", online);
      chip.querySelector(".group-member-name").textContent = agentName(g.namespace, id);
      chip.title = `${id} · ${online ? "Online" : "Offline"}`;
    }
  }
  if ($("groups-search").value.trim()) filterGroups();
}

function groupCard(g, open) {
  const row = el("details", { id: `group-entry-${g.id}`, name: "working-group", class: "group-entry bg-background rounded-xl border", "data-group": g.id, open },
    el("summary", { class: "group-summary" },
      el("span", { class: "grid min-w-0 gap-0.5" },
        el("span", { class: "flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1" },
          el("span", { class: "group-name", text: groupShown(g) }),
          g.alias ? el("span", { class: "agent-ns", title: "Its name for the agents", text: g.name }) : null,
          new Set(state.groups.map((x) => x.namespace)).size > 1 ? el("span", { class: "agent-ns", text: g.namespace }) : null),
        g.description ? el("span", { class: "text-muted-foreground truncate text-sm", text: g.description.split("\n")[0] }) : null),
      el("span", { class: "group-meta" },
        el("span", { class: "group-mode", text: modeLabel(g.mode) }),
        el("span", { class: "group-stats tabular-nums", text: groupStats(g) }))));
  const init = () => { if (!row.lastElementChild.matches(".group-details")) row.append(groupDetails(g)); };
  if (open) init();
  row.addEventListener("toggle", () => { if (row.open) init(); });
  return row;
}

function groupDetails(g) {
  const candidates = state.agents
    .filter((a) => a.namespace === g.namespace && a.enabled && !g.members.includes(a.agent_id))
    .map((a) => [a.agent_id, agentName(g.namespace, a.agent_id)])
    .sort((x, y) => x[1].localeCompare(y[1]));
  const pick = el("select", { class: "select min-w-0 flex-1 sm:max-w-80", "aria-label": `Agent to add to ${groupShown(g)}`, disabled: !candidates.length },
    el("option", { value: "", text: candidates.length ? "Choose an agent…" : "No agents to add" }),
    candidates.map(([value, text]) => el("option", { value, text })));
  const add = button("Add member", async () => {
    add.disabled = pick.disabled = true;
    await setMember(g, pick.value, true);
    add.disabled = pick.disabled = false;
  });
  add.disabled = true;
  pick.addEventListener("change", () => { add.disabled = !pick.value; });

  const description = el("p", {
    class: `text-sm wrap-anywhere whitespace-pre-wrap ${g.description ? "" : "text-muted-foreground"}`,
    text: g.description || "No description yet.",
  });
  const input = el("textarea", { class: "textarea min-h-20", maxlength: "4096", "aria-label": `Description of ${groupShown(g)}` });
  input.value = g.description;
  const edit = button("Edit description", () => {
    description.hidden = edit.hidden = true;
    editor.hidden = false;
    input.focus();
  }, "ghost");
  const save = button("Save", async () => {
    save.disabled = true;
    await saveDescription(g, input.value);
    save.disabled = false;
  }, "primary");
  const editor = el("div", { class: "grid gap-2", hidden: true },
    input,
    el("div", { class: "flex justify-end gap-2" },
      button("Cancel", () => { input.value = g.description; editor.hidden = true; description.hidden = edit.hidden = false; edit.focus(); }), save));

  const members = g.members.map((id) => {
    const online = agentOnline(g.namespace, id);
    const name = agentName(g.namespace, id);
    return el("span", { class: "badge gap-1.5 pe-1", "data-variant": "secondary", "data-group-member": id, title: `${id} · ${online ? "Online" : "Offline"}` },
      el("span", { class: `dot shrink-0${online ? " on" : ""}`, "aria-hidden": "true" }),
      el("span", { class: "group-member-name min-w-0 wrap-anywhere whitespace-normal", text: name }),
      el("button", { type: "button", class: "hover:text-destructive px-1", title: `Remove ${id} from ${groupShown(g)}`,
        "aria-label": `Remove ${id}`, text: "×", onclick: () => setMember(g, id, false) }));
  });
  return el("div", { class: "group-details grid gap-4 border-t p-4" },
    el("section", { class: "grid gap-2" },
      el("div", { class: "flex flex-wrap items-center justify-between gap-2" }, el("h3", { class: "text-sm font-semibold", text: "Description" }), edit),
      description, editor),
    state.norms ? el("section", { class: "grid gap-2 border-t pt-4" }, normSection(g, "text-sm font-semibold")) : null,
    modeSection(g),
    groupTasksSection(g),
    el("section", { class: "grid gap-2 border-t pt-4" },
      el("h3", { class: "text-sm font-semibold", text: "Members" }),
      members.length ? el("div", { class: "flex flex-wrap gap-2" }, members) : el("p", { class: "text-muted-foreground text-sm", text: "No members yet." }),
      el("div", { class: "flex items-center gap-2" }, pick, add)),
    el("footer", { class: "flex flex-wrap items-center gap-2 border-t pt-4" },
      button("Open group chat", () => openGroupChat(g), "primary"),
      button("Show its agents", () => { $("agents-group").value = g.id; showView("agents"); renderAgents(); }),
      g.members.some((id) => !agentOnline(g.namespace, id)) ? button("Open those offline…", () => openGroupOpen(g)) : null,
      button("Rename group", () => openGroupRename(g)),
      el("span", { class: "flex-1" }),
      button("Delete group", () => deleteGroup(g), "ghost-destructive")));
}

const groupUrl = (g) => `/api/v1/admin/groups/${encodeURIComponent(g.id)}`;

// ----- group modes -----

const modePresets = {
  economy: { mentions_only: true, replies_to_group: false, panel_sees_agents: false },
  conversation: { mentions_only: false, replies_to_group: true, panel_sees_agents: true },
};
const modeOptions = [
  ["mentions_only", "@mentions choose who gets a message", "Otherwise every member gets each message."],
  ["replies_to_group", "Replies reach the whole group", "Each reply opens a turn at every other member."],
  ["panel_sees_agents", "See what members write to the group", "Copies are kept here for a week."],
];
const groupMode = (g) => ({ ...modePresets.economy, ...(g.mode || {}) });
const presetOf = (mode) => Object.keys(modePresets)
  .find((k) => modeOptions.every(([key]) => modePresets[k][key] === mode[key])) || "custom";
const modeLabel = (mode) => ({ economy: "Economy", conversation: "Conversation", custom: "Custom" })[presetOf({ ...modePresets.economy, ...(mode || {}) })];

// What may not work as the mode says, from the members' cards.
function modeWarnings(g, mode) {
  const out = [];
  const cards = g.members.map((id) => [id, state.cards.get(`${g.namespace}:${id}`)]);
  const names = (list) => list.map(([id]) => agentName(g.namespace, id)).join(", ");
  if (mode.replies_to_group || mode.panel_sees_agents) {
    const old = cards.filter(([, c]) => c && !c.group_modes);
    if (old.length) out.push(`Their bridge does not follow group modes yet (update koine): ${names(old)}.`);
  }
  if (mode.replies_to_group) {
    const pull = cards.filter(([, c]) => c && ["antigravity", "generic", "zeroclaw"].includes(c.kind));
    if (pull.length) out.push(`Keep at most 15 unread messages, so with replies to the whole group they may lose older ones: ${names(pull)}.`);
  }
  return out;
}

async function saveMode(g, mode) {
  try {
    await api("PUT", `${groupUrl(g)}/mode`, mode);
    flash(`${groupShown(g)} now uses the ${modeLabel(mode)} mode.`);
    await loadGroups(g.id);
  } catch (e) { if (e.status !== 401) flash(`Could not change the mode: ${e.message}`, true); }
}

function modeSection(g) {
  const mode = groupMode(g);
  const current = presetOf(mode);
  const preset = el("select", { class: "select w-auto", "aria-label": `Mode of ${groupShown(g)}`,
    onchange: (ev) => saveMode(g, modePresets[ev.target.value]) },
  el("option", { value: "economy", text: "Economy: fewer turns" }),
  el("option", { value: "conversation", text: "Conversation: everyone sees everything" }),
  el("option", { value: "custom", text: "Custom", disabled: current !== "custom" }));
  preset.value = current;
  const boxes = modeOptions.map(([key, label, hint]) => el("label", { class: "label gap-2 text-sm font-normal" },
    el("input", { type: "checkbox", class: "input", checked: mode[key], onchange: (ev) => saveMode(g, { ...mode, [key]: ev.target.checked }) }),
    el("span", {}, label, el("span", { class: "text-muted-foreground block text-xs", text: hint }))));
  const warnings = modeWarnings(g, mode);
  return el("section", { class: "grid gap-2 border-t pt-4" },
    el("div", { class: "flex flex-wrap items-center justify-between gap-2" },
      el("h3", { class: "text-sm font-semibold", text: "Mode" }), preset),
    el("div", { class: "grid gap-2" }, boxes),
    warnings.length ? el("ul", { class: "text-destructive grid gap-1 text-xs" }, warnings.map((w) => el("li", { text: w }))) : null);
}

async function setMember(g, agentId, member) {
  try {
    await api(member ? "PUT" : "DELETE", `${groupUrl(g)}/members/${encodeURIComponent(agentId)}`);
    await loadGroups();
  } catch (e) { if (e.status !== 401) flash(`Could not change ${groupShown(g)}: ${e.message}`, true); }
}

async function saveDescription(g, description) {
  try {
    await api("PUT", groupUrl(g), { description });
    flash(`${groupShown(g)} updated; its members see the new description.`);
    await loadGroups();
  } catch (e) { if (e.status !== 401) flash(`Could not save: ${e.message}`, true); }
}

async function deleteGroup(g) {
  if (!await ask(`Delete group ${groupShown(g)}?`, "Its agents stay; they just stop being a group.", "Delete group")) return;
  try {
    await api("DELETE", groupUrl(g));
    flash(`Group ${groupShown(g)} deleted.`);
    await loadGroups();
  } catch (e) { if (e.status !== 401) flash(`Delete failed: ${e.message}`, true); }
}

function openGroupCreate() {
  $("group-create-dialog").showModal();
  $("group-name").focus();
}
$("group-new").addEventListener("click", openGroupCreate);
for (const b of document.querySelectorAll("[data-open-group-new]")) b.addEventListener("click", openGroupCreate);

$("group-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const form = ev.target;
  const submit = ev.submitter ?? form.querySelector("[type=submit]");
  if (submit.disabled) return;
  const { namespace, name, description } = form.elements;
  const group = { namespace: namespace.value, name: name.value.trim(), description: description.value };
  submit.disabled = true;
  try {
    await api("POST", "/api/v1/admin/groups", group);
    flash(`Group ${group.name} created.`);
    $("group-create-dialog").close();
    name.value = "";
    description.value = "";
    clearGroupFilters();
    await loadGroups(`${group.namespace}:${group.name}`);
  } catch (e) { if (e.status !== 401) flash(`Create failed: ${e.message}`, true); }
  finally { submit.disabled = false; }
});

function renderGroupFiles() {
  $("group-msg-files").replaceChildren(...state.groupMsg.files.map((f, i) => el("li", { class: "flex items-center gap-2" },
    `${f.name} (${fmtSize(f.size)})`,
    el("button", { type: "button", class: "btn", "data-variant": "ghost", "data-size": "sm", text: "Remove",
      onclick: () => { state.groupMsg.files.splice(i, 1); renderGroupFiles(); } }))));
}

function openCompose(msg, title, ids) {
  state.groupMsg = { ...msg, files: [] };
  const name = (id) => state.cards.get(id)?.alias || id.slice(id.indexOf(":") + 1);
  const connected = ids.filter((id) => state.cards.get(id)?.online);
  const offline = ids.length - connected.length;
  $("group-msg-name").textContent = title;
  $("group-msg-who").textContent = connected.length
    ? `Reaches ${connected.map(name).join(", ")}` +
      (offline ? `; ${offline} offline ${offline === 1 ? "gets" : "get"} nothing.` : ".")
    : "No agent here is connected: nobody would get it.";
  $("group-msg-send").disabled = !connected.length;
  $("group-msg-text").value = "";
  renderGroupFiles();
  $("group-dialog").showModal();
  $("group-msg-text").focus();
}

function openCircular(ids) {
  openCompose({ to: ids }, `${ids.length} ${ids.length === 1 ? "agent" : "agents"}`, ids);
}

$("group-msg-file-input").addEventListener("change", (ev) => {
  state.groupMsg.files.push(...ev.target.files);
  ev.target.value = "";
  renderGroupFiles();
});

$("group-msg-text").addEventListener("keydown", (ev) => {
  if (ev.key === "Enter" && (ev.ctrlKey || ev.metaKey)) $("group-msg-form").requestSubmit();
});

$("group-msg-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const msg = state.groupMsg;
  const text = $("group-msg-text").value;
  if (!text.trim() && !msg.files.length) return;
  const form = new FormData();
  form.append("text", text);
  for (const id of msg.to || []) form.append("to", id);
  for (const f of msg.files) form.append("file", f, f.name);
  $("group-msg-send").disabled = true;
  try {
    const r = await api("POST", "/api/v1/admin/messages", form);
    $("group-dialog").close();
    const failed = r.failed || [];
    if (msg.to) {
      // Keep selected only the agents it did not reach, to try again later.
      state.selected = new Set([...r.offline, ...failed.map((f) => f.id)]);
      renderAgents();
    }
    const off = r.offline.length ? ` Offline, not sent: ${r.offline.join(", ")}.` : "";
    const bad = failed.length ? ` Failed: ${failed.map((f) => `${f.id} (${f.error})`).join(", ")}.` : "";
    const left = msg.to && (r.offline.length || failed.length) ? " They stay selected." : "";
    flash(`Sent to ${r.sent.length} ${r.sent.length === 1 ? "agent" : "agents"}.${off}${bad}${left}`, failed.length > 0);
  } catch (e) {
    if (e.status !== 401) flash(`Not sent: ${e.message}`, true);
    $("group-msg-send").disabled = false;
  }
});

$("group-dialog").addEventListener("close", () => { state.groupMsg = null; });

// ---------- namespaces ----------

async function loadNamespaces() {
  try {
    state.namespaces = await api("GET", "/api/v1/admin/namespaces");
  } catch (e) {
    if (e.status !== 401) flash(`Could not load namespaces: ${e.message}`, true);
    return;
  }
  for (const [selectId, withAll] of [["agents-ns", true], ["invite-ns", false], ["group-ns", false]]) {
    const select = $(selectId);
    const keep = select.value;
    select.replaceChildren(...(withAll ? [el("option", { value: "", text: "All namespaces" })] : []),
      ...state.namespaces.map((n) => el("option", { value: n.name, text: n.name })));
    if ([...select.options].some((o) => o.value === keep)) select.value = keep;
    if (withAll && select.value !== keep) renderAgents();
  }
  // With a single namespace there is nothing to choose.
  for (const id of ["invite-ns-field", "group-ns-field"]) $(id).hidden = state.namespaces.length < 2;
  const body = $("ns-body");
  body.replaceChildren(...state.namespaces.map((n) => el("tr", {},
    el("td", { class: "font-medium", text: n.name }),
    el("td", { class: "text-muted-foreground", text: n.description }),
    el("td", { text: n.enabled_agents }),
    el("td", { class: "text-muted-foreground", text: fmtTime(n.created_at) }),
    actionsCell(el("button", {
      type: "button",
      class: "btn",
      "data-variant": "destructive",
      "data-size": "sm",
      disabled: n.enabled_agents > 0,
      title: n.enabled_agents > 0 ? "Disable its agents first" : "",
      onclick: () => deleteNamespace(n.name),
      text: "Delete",
    })),
  )));
}

$("ns-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const form = ev.target;
  try {
    await api("POST", "/api/v1/admin/namespaces", {
      name: form.name.value.trim(),
      description: form.description.value.trim(),
    });
    form.reset();
    flash("Namespace created.");
    loadNamespaces();
    loadAudit();
  } catch (e) { if (e.status !== 401) flash(`Create failed: ${e.message}`, true); }
});

async function deleteNamespace(name) {
  if (!await ask(`Delete namespace ${name}?`, "Its disabled agents and machines and its invitations are deleted too.", "Delete namespace")) return;
  try {
    await api("DELETE", `/api/v1/admin/namespaces/${encodeURIComponent(name)}`);
    flash(`Namespace ${name} deleted.`);
    loadNamespaces();
    loadAudit();
  } catch (e) { if (e.status !== 401) flash(`Delete failed: ${e.message}`, true); }
}

// The phones that sign in with a secret of their own.
async function loadDevices() {
  let r;
  try {
    r = await api("GET", "/api/v1/admin/devices");
  } catch (e) {
    if (e.status !== 401) flash(`Could not load the devices: ${e.message}`, true);
    return;
  }
  $("devices-note").textContent = [
    r.devices.length ? "These sign in without the password and the code. Revoke one you lost."
      : "No devices yet. The mobile app adds itself after you sign in on it.",
    r.push_available ? "" : "This bus sends no notifications to devices: it has no Firebase key.",
  ].filter(Boolean).join(" ");
  $("devices-table").hidden = r.devices.length === 0;
  $("devices-body").replaceChildren(...r.devices.map((d) => el("tr", {},
    el("td", { class: "font-medium", title: d.id, text: d.name }),
    el("td", { class: "text-muted-foreground", text: fmtTime(d.created_at) }),
    el("td", { class: "text-muted-foreground", text: d.last_used_at ? fmtTime(d.last_used_at) : "Never" }),
    el("td", {}, d.push && r.push_available ? badge("on") : badge("off", "outline")),
    actionsCell(button("Revoke", () => revokeDevice(d), "destructive")),
  )));
}

async function revokeDevice(d) {
  if (!await ask(`Revoke ${d.name}?`, "It is signed out and gets no more notifications. To use it again, sign in on it with the password and the code.", "Revoke device")) return;
  try {
    await api("DELETE", `/api/v1/admin/devices/${encodeURIComponent(d.id)}`);
    flash(`${d.name} revoked.`);
  } catch (e) { if (e.status !== 401) flash(`Revoke failed: ${e.message}`, true); }
  loadDevices();
  loadAudit();
}

async function loadAudit() {
  try {
    const events = await api("GET", "/api/v1/admin/audit?limit=200");
    $("audit-body").replaceChildren(...events.map((e) => el("tr", {},
      el("td", { class: "text-muted-foreground", text: fmtTime(e.at) }),
      el("td", {}, badge(e.action.replaceAll("_", " "), "outline")),
      el("td", { text: e.subject }),
      el("td", { text: e.actor }),
    )));
  } catch (e) { if (e.status !== 401) flash(`Could not load the audit trail: ${e.message}`, true); }
}

// ---------- invitations ----------

async function loadInvites() {
  if (!state.namespaces.length) await loadNamespaces();
  try {
    const invites = await api("GET", "/api/v1/admin/invites");
    const now = Date.now();
    $("invites-section").hidden = invites.length === 0;
    $("invites-body").replaceChildren(...invites.map((i) => {
      const expired = new Date(i.expires_at).getTime() <= now;
      const state = i.used_at ? badge(`used ${fmtTime(i.used_at)}`, "outline")
        : expired ? badge("expired", "destructive") : badge("pending");
      return el("tr", {},
        el("td", {}, el("code", { text: i.id })),
        el("td", { text: i.namespace }),
        el("td", { text: i.name || "(its hostname)" }),
        el("td", { class: "text-muted-foreground", text: fmtTime(i.expires_at) }),
        el("td", {}, state),
        actionsCell(i.used_at ? null : button(expired ? "Delete" : "Revoke", () => revokeInvite(i.id), "destructive")),
      );
    }));
  } catch (e) { if (e.status !== 401) flash(`Could not load invitations: ${e.message}`, true); }
}

async function revokeInvite(id) {
  try {
    await api("DELETE", `/api/v1/admin/invites/${encodeURIComponent(id)}`);
    loadInvites();
  } catch (e) { if (e.status !== 401) flash(`Revoke failed: ${e.message}`, true); }
}

// Mirrors `koine init`'s client snippets (crates/koine/src/cli/clients.rs).
function clientConfig(target) {
  const bridge = ["bridge", "--target", target, "--project"];
  const quoted = bridge.map((a) => JSON.stringify(a)).join(", ");
  switch (target) {
    case "claude":
      return `claude mcp add koine -s user -- koine ${bridge.join(" ")}\n` +
        "claude --dangerously-load-development-channels server:koine";
    case "codex":
      return `# ~/.codex/config.toml\n[mcp_servers.koine]\ncommand = "koine"\nargs = [${quoted}]\n` +
        'required = true\nstartup_readiness = "connection"\nstartup_timeout_sec = 30\ndefault_tools_approval_mode = "approve"';
    case "opencode":
      return "// opencode.json\n" + JSON.stringify({
        mcp: { servers: { koine: {
          type: "local",
          command: ["koine", ...bridge],
          codemode: false,
        } } },
        experimental: { location_idle_timeout: false },
      }, null, 2);
    case "antigravity": {
      const tools = {};
      for (const t of ["list_agents", "list_groups", "send", "reply", "broadcast", "inbox", "wait_reply", "fetch_attachment", "session_status"]) {
        tools[t] = { eager: true };
      }
      tools.wait_message = { eager: true, background: "always" };
      return "// ~/.gemini/config/mcp_config.json\n" + JSON.stringify({
        mcpServers: { koine: { command: "koine", args: bridge, timeoutSeconds: -1, tools } },
      }, null, 2);
    }
    case "zeroclaw":
      return `# Run the bridge as a service (one per host):\nkoine ${bridge.join(" ")} --http-listen 127.0.0.1:18765 \\\n` +
        "  --on-wake '[\"/absolute/path/to/zeroclaw-wake.sh\",\"{message_id}\"]' --wake-state-dir ~/.local/state/koine/wake/zeroclaw\n\n" +
        "# ~/.zeroclaw/config.toml\n[[mcp.servers]]\nname = \"koine\"\ntransport = \"http\"\n" +
        "url = \"http://127.0.0.1:18765/\"\ntool_timeout_secs = 170\n\n[mcp_bundles.koine]\nservers = [\"koine\"]";
    default:
      return `# MCP server command (stdio):\nkoine ${bridge.join(" ")}`;
  }
}

// Where the client comes from. The bus serves the installer of its own
// version; the archives are in the project's releases.
const KOINE_REPO = "https://github.com/rrbarrero/koine";
$("install-cmd").textContent = `curl -fsSL ${window.location.origin}/install.sh | sh`;
$("build-cmd").textContent = `cargo install --locked --git ${KOINE_REPO} koine`;
$("releases-link").href = `${KOINE_REPO}/releases`;

$("invite-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const form = ev.target;
  const target = form.target.value;
  const name = form.name.value.trim();
  try {
    const r = await api("POST", "/api/v1/admin/invites", {
      namespace: form.namespace.value,
      name: name || null,
      ttl_secs: Number(form.ttl.value) * 60,
    });
    const init = `koine init --url ${window.location.origin}`;
    $("invite-token").textContent = r.token;
    $("invite-expires").textContent = fmtTime(r.expires_at);
    $("init-cmd").textContent = init;
    $("init-cmd-file").textContent = `${init} --invite-token-file ./invite.tok`;
    $("client-config").textContent = clientConfig(target);
    // `koine configure` sets up every client but these, which run by hand.
    const configurable = !["zeroclaw", "generic"].includes(target);
    $("configure-step").hidden = !configurable;
    $("configure-cmd").textContent = `koine configure ${target}`;
    $("client-config-more").open = !configurable;
    $("invite-result").hidden = false;
    $("invite-client").hidden = false;
    $("invite-result").scrollIntoView({ behavior: reducedMotion.matches ? "auto" : "smooth", block: "start" });
    loadInvites();
  } catch (e) { if (e.status !== 401) flash(`Invitation failed: ${e.message}`, true); }
});

// ---------- tool approvals ----------

const BASE_TITLE = "koine admin";
const APPROVAL_NOTIFY_KEY = "koine.approvalNotify";
const approvalsDialog = $("approvals-dialog");
const approvalsList = $("approvals-list");
const approvalConversation = $("approval-conversation");
const approvalManagement = $("approval-management");
const approvalPath = (peer) => `/api/v1/admin/approval-management/${encodeURIComponent(peer)}`;

function approvalExpiresMs(request) {
  const ms = Date.parse(request?.expires_at || "");
  return Number.isFinite(ms) ? ms : 0;
}

function activeApprovals(now = Date.now()) {
  return state.approvals
    .filter((r) => approvalExpiresMs(r) > now)
    .sort((a, b) => approvalExpiresMs(a) - approvalExpiresMs(b));
}

function activeApprovalsForAgent(peer, now = Date.now()) {
  return activeApprovals(now).filter((r) => r.agent === peer);
}

function peerDisplayName(peer) {
  const card = state.cards.get(peer);
  if (card?.alias) return card.alias;
  const idx = peer.indexOf(":");
  return idx >= 0 ? peer.slice(idx + 1) : peer;
}

function fmtApprovalCountdown(ms) {
  const totalSecs = Math.max(0, Math.ceil(ms / 1000));
  if (totalSecs < 60) return `${totalSecs}s`;
  const mins = Math.floor(totalSecs / 60);
  const secs = totalSecs % 60;
  return `${mins}m ${String(secs).padStart(2, "0")}s`;
}

function countdownTone(ms) {
  if (ms <= 20_000) return "urgent";
  if (ms <= 60_000) return "warn";
  return "normal";
}

// What is asked, in words: Claude Code names its plans and questions as tools.
const approvalTool = (r) => (r.questions || []).length ? "Question" : r.tool === "ExitPlanMode" ? "Plan" : r.tool === "koine_open_session" ? "Open a session" : r.tool;
// Something to read or answer first: its card opens at the top.
const approvalReads = (r) => Boolean(r.detail || (r.questions || []).length);

// A prompt that also waits in its client's terminal says since when it asks;
// the others, how long is left.
function approvalClock(request, cls, short, now = Date.now()) {
  if (request.asked_at) {
    const at = { class: cls, "data-approval-asked": request.asked_at, text: approvalAge(request.asked_at, short, now) };
    return el("span", short ? at : { ...at, "data-urgency": "normal" });
  }
  const remaining = Math.max(0, approvalExpiresMs(request) - now);
  return el("span", {
    class: cls,
    "data-approval-expires": request.expires_at,
    "data-approval-format": short ? "short" : "left",
    "data-urgency": short ? undefined : countdownTone(remaining),
    text: `${fmtApprovalCountdown(remaining)}${short ? "" : " left"}`,
  });
}

function approvalAge(asked, short, now = Date.now()) {
  const mins = Math.max(0, Math.floor((now - Date.parse(asked)) / 60_000));
  const age = mins < 1 ? "just now" : mins < 60 ? `${mins} min` : `${Math.floor(mins / 60)} h ${mins % 60} min`;
  return short || mins < 1 ? age : `asked ${age} ago`;
}

// A prompt rings a while after it shows in its terminal.
const approvalRings = (r, now = Date.now()) => !r.ring_at || Date.parse(r.ring_at) <= now;

function approvalRowButton(id, pendingItems) {
  const count = pendingItems.length;
  const oldest = pendingItems[0];
  const remaining = Math.max(0, approvalExpiresMs(oldest) - Date.now());
  return el("button", {
    type: "button",
    class: "approval-btn",
    title: `${count === 1 ? "Tool approval needed" : `${count} tool approvals needed`} (${approvalTool(oldest)})`,
    onclick: (ev) => { ev.stopPropagation(); openApprovals(id); },
  },
    el("span", { class: "approval-pulse", "aria-hidden": "true" }),
    el("span", { text: count === 1 ? "Approval needed" : `${count} approvals` }),
    approvalClock(oldest, "approval-btn-time tabular-nums", true));
}

// The approvals of the agent `peer` whose chat is open. Without any, those
// of other agents: on a phone the open chat covers the banner, so this is
// the only place they show (wider screens hide it and keep the banner).
function renderChatApproval(peer, now = Date.now()) {
  const box = $("chat-approval");
  const own = peer ? activeApprovalsForAgent(peer, now) : [];
  const items = own.length ? own : activeApprovals(now);
  if (!items.length) {
    box.hidden = true;
    box.replaceChildren();
    delete box.dataset.elsewhere;
    return;
  }
  const oldest = items[0];
  const remaining = Math.max(0, approvalExpiresMs(oldest) - now);
  if (own.length) delete box.dataset.elsewhere; else box.dataset.elsewhere = "";
  const who = own.length ? "" : `${peerDisplayName(oldest.agent)} · `;
  const label = items.length === 1
    ? `${who}${approvalReads(oldest) ? "Waits for you" : "Approval needed"}: ${approvalTool(oldest)}`
    : `${who}${items.length} approvals needed · ${approvalTool(oldest)}`;
  box.replaceChildren(
    el("button", {
      type: "button",
      class: "chat-approval-btn",
      onclick: () => openApprovals(oldest.agent),
    },
      el("span", { class: "approval-pulse", "aria-hidden": "true" }),
      el("div", { class: "grid min-w-0 flex-1 gap-0.5 text-start" },
        el("span", { class: "truncate text-xs font-semibold", text: label }),
        el("span", { class: "truncate font-mono text-[0.75rem] opacity-85", text: oldest.summary })),
      approvalClock(oldest, "approval-countdown tabular-nums", false),
      el("span", { class: "chat-approval-cta", text: "Review" })));
  box.hidden = false;
}

function renderApprovalBanner(now = Date.now()) {
  const banner = $("approval-banner");
  const badgeEl = $("nav-approvals-badge");
  const active = activeApprovals(now);
  const count = active.length;
  document.title = count ? `(${count}) koine` : BASE_TITLE;
  if (count) {
    badgeEl.textContent = String(count);
    badgeEl.setAttribute("aria-label", `${count} pending ${count === 1 ? "approval" : "approvals"}`);
    badgeEl.hidden = false;
  } else {
    badgeEl.textContent = "";
    badgeEl.hidden = true;
  }
  if (!count) {
    const waits = state.waiting.filter(waitCalls);
    banner.hidden = !waits.length;
    banner.replaceChildren(...(waits.length ? [waitBanner(waits)] : []));
    if (waits.length) document.title = `(${waits.length}) koine`;
    return;
  }
  const oldest = active[0];
  const remaining = Math.max(0, approvalExpiresMs(oldest) - now);
  const agentName = peerDisplayName(oldest.agent);
  const headline = count === 1 ? ((oldest.questions || []).length ? "An answer needed" : "Approval required") : `${count} approvals required`;
  banner.replaceChildren(
    el("div", { class: "approval-banner-inner" },
      el("div", { class: "approval-banner-lead" },
        el("span", { class: "approval-pulse", "aria-hidden": "true" }),
        el("div", { class: "grid min-w-0 flex-1 gap-0.5" },
          el("div", { class: "flex flex-wrap items-center gap-x-2 gap-y-1" },
            el("strong", { class: "text-sm font-semibold", text: headline }),
            count > 1 ? el("span", { class: "approval-count-pill tabular-nums", text: `1 of ${count}` }) : null,
            el("span", { class: "text-xs font-medium", text: `${agentName} · ${approvalTool(oldest)}` }),
            approvalClock(oldest, "approval-countdown tabular-nums", false)),
          el("p", { class: "approval-banner-cmd font-mono text-xs", text: oldest.summary }))),
      el("div", { class: "approval-banner-actions" },
        notifyOffered()
          ? el("button", { type: "button", class: "btn approval-notify-btn", "data-variant": "ghost", "data-size": "sm",
            onclick: enableApprovalNotifications, text: "Notify me" })
          : null,
        el("button", {
          type: "button",
          class: "btn approval-review-btn",
          onclick: () => openApprovals(oldest.agent),
          text: "Review",
        }))));
  banner.hidden = false;
}

function renderApprovalIndicators(now = Date.now()) {
  renderApprovalBanner(now);
  if (chatIsOpen() && state.chat) renderChatApproval(state.chat.group ? null : state.chat.id, now);
  renderChats();
}

// Whether the banner offers notifications: the browser has them, they are
// off, and the person has not blocked them.
function notifyOffered() {
  return "Notification" in window && Notification.permission !== "denied"
    && !(approvalNotifyEnabled() && Notification.permission === "granted");
}

function approvalNotifyEnabled() {
  try { return localStorage.getItem(APPROVAL_NOTIFY_KEY) === "1"; } catch { return false; }
}

function updateNotifyButton() {
  const btn = $("approval-notify-toggle");
  if (!("Notification" in window)) {
    btn.hidden = true;
    return;
  }
  btn.hidden = false;
  const perm = Notification.permission;
  const on = approvalNotifyEnabled() && perm === "granted";
  btn.textContent = perm === "denied"
    ? "Notifications blocked"
    : on ? "Notifications enabled" : "Enable notifications";
  btn.disabled = perm === "denied";
  btn.setAttribute("aria-pressed", String(on));
}

function closeResolvedNotifications(activeIds) {
  for (const [id, n] of state.openNotifications) {
    if (!activeIds.has(id)) {
      try { n.close(); } catch { /* ignore */ }
      state.openNotifications.delete(id);
    }
  }
}

function maybeNotifyNewApprovals(pending) {
  if (!("Notification" in window) || Notification.permission !== "granted" || !approvalNotifyEnabled()) return;
  if (document.hasFocus()) return;
  for (const request of pending) {
    if (state.seenApprovals.has(request.id)) continue;
    try {
      const n = new Notification(`Approval required · ${peerDisplayName(request.agent)}`, {
        body: `${approvalTool(request)}: ${request.summary.slice(0, 140)}`,
        tag: request.id,
      });
      state.openNotifications.set(request.id, n);
      n.onclose = () => { state.openNotifications.delete(request.id); };
      n.onclick = () => {
        window.focus();
        openApprovals(request.agent);
        n.close();
      };
    } catch { /* ignore notification errors */ }
  }
}

function syncApprovalTicker() {
  const needsTick = state.approvals.length > 0;
  if (needsTick && !state.approvalTick) {
    state.approvalTick = setInterval(tickApprovals, 1000);
  } else if (!needsTick && state.approvalTick) {
    clearInterval(state.approvalTick);
    state.approvalTick = null;
  }
}

function tickApprovals() {
  const now = Date.now();
  if (state.approvals.some((request) => approvalExpiresMs(request) <= now)) {
    setApprovals(state.approvals);
    return;
  }
  for (const node of document.querySelectorAll("[data-approval-expires]")) {
    const ms = Math.max(0, Date.parse(node.dataset.approvalExpires) - now);
    const fmt = node.dataset.approvalFormat;
    node.textContent = fmt === "left" ? `${fmtApprovalCountdown(ms)} left` : fmtApprovalCountdown(ms);
    if (node.hasAttribute("data-urgency")) node.dataset.urgency = countdownTone(ms);
  }
  for (const node of document.querySelectorAll("[data-approval-asked]")) {
    node.textContent = approvalAge(node.dataset.approvalAsked, !node.hasAttribute("data-urgency"), now);
  }
  // Those whose time to ring came.
  const due = state.approvals.filter((r) => !state.seenApprovals.has(r.id) && approvalRings(r, now));
  if (due.length) {
    maybeNotifyNewApprovals(due);
    for (const r of due) state.seenApprovals.add(r.id);
  }
}

function updateApprovalScope() {
  const policy = state.approvalPolicy;
  const conversation = approvalConversation.value.trim();
  const enabled = policy && (Object.hasOwn(policy.conversations, conversation)
    ? policy.conversations[conversation] : policy.managed);
  const toggle = $("approval-managed-toggle");
  toggle.checked = Boolean(enabled);
  $("approval-switch-label").textContent = conversation ? "Approve only this conversation from the panel" : "Approve all its conversations from the panel";
  $("approval-managed").textContent = !policy ? "Loading…"
    : state.cards.get(state.approvalPeer)?.kind === "claude"
      ? (enabled ? "What it asks in its terminal shows here too. Your devices ring if nobody answers there in 30 seconds."
        : "What it asks shows only in its terminal.")
    : enabled ? (conversation ? "It ends with this conversation: a new session is not managed." : "Its tool calls wait here for your decision, also in new sessions.")
      : "Its tool calls are approved on its own machine.";
  const choices = new Set(Object.keys(policy?.conversations || {}));
  for (const request of state.approvals) {
    if (request.agent === state.approvalPeer) choices.add(request.conversation);
  }
  $("approval-conversations").replaceChildren(...Array.from(choices, (value) => el("option", { value })));
  toggle.disabled = !policy;
  updateNotifyButton();
}

// What was chosen so far for each question of `request`.
function approvalChoice(request, question) {
  if (!state.approvalChoices.has(request.id)) state.approvalChoices.set(request.id, new Map());
  const all = state.approvalChoices.get(request.id);
  if (!all.has(question)) all.set(question, { labels: new Set(), other: "" });
  return all.get(question);
}

// The answer to each question, or null while one has none.
function approvalAnswers(request) {
  const answers = {};
  for (const q of request.questions) {
    const { labels, other } = approvalChoice(request, q.question);
    const said = [...q.options.map((o) => o.label).filter((l) => labels.has(l)), other.trim()].filter(Boolean);
    if (!said.length) return null;
    answers[q.question] = said.join(", ");
  }
  return answers;
}

// A question with its options, and room for another answer.
function approvalQuestion(request, q, changed) {
  const choice = approvalChoice(request, q.question);
  const name = `${request.id} ${q.question}`;
  const other = el("input", {
    class: "input w-full", maxlength: "1024", placeholder: "Another answer", "aria-label": `Another answer: ${q.question}`,
    value: choice.other,
  });
  const boxes = q.options.map((o) => el("input", {
    type: q.multiple ? "checkbox" : "radio", name, value: o.label, checked: choice.labels.has(o.label),
  }));
  boxes.forEach((box) => box.addEventListener("change", () => {
    if (!q.multiple) {
      choice.labels.clear();
      choice.other = other.value = "";
    }
    if (box.checked) choice.labels.add(box.value); else choice.labels.delete(box.value);
    changed();
  }));
  other.addEventListener("input", () => {
    choice.other = other.value;
    // One answer only: what is written takes the place of what was chosen.
    if (!q.multiple && other.value.trim()) {
      choice.labels.clear();
      for (const box of boxes) box.checked = false;
    }
    changed();
  });
  return el("fieldset", { class: "approval-question" },
    el("legend", { text: q.question }),
    q.multiple ? el("p", { class: "text-xs text-muted-foreground", text: "You can choose several." }) : null,
    ...q.options.map((o, i) => el("label", { class: "approval-option" },
      boxes[i],
      el("span", { class: "grid min-w-0 gap-0.5" },
        el("span", { class: "text-sm font-medium wrap-anywhere", text: o.label }),
        o.description ? el("span", { class: "text-xs text-muted-foreground wrap-anywhere", text: o.description }) : null))),
    other);
}

// ----- commands approved beforehand -----

const commandTools = new Set(["run_command", "Bash"]);

// What is open and written under each request to approve it always: the
// cards are drawn again whenever something changes.
const alwaysDrafts = new Map();

// Under the buttons of a command: approve also those that start like it.
function approveAlways(request, done) {
  if (request.truncated || request.detail || (request.questions || []).length || !commandTools.has(request.tool)) return null;
  const draft = alwaysDrafts.get(request.id) || { open: false, prefix: null, exact: false, why: null };
  const input = el("input", { class: "input text-foreground w-full font-mono", maxlength: "200", autocapitalize: "off", autocomplete: "off", spellcheck: "false",
    "aria-label": "How the commands start", "data-always-prefix": request.id, value: draft.prefix || "" });
  const go = button("Approve always", () => save(), "primary");
  const problem = el("p", { class: "text-destructive text-xs empty:hidden", role: "alert" });
  const body = el("div", { class: "grid gap-2 pt-2" });
  input.addEventListener("input", () => { draft.prefix = input.value; problem.textContent = ""; go.disabled = !input.value.trim(); });
  input.addEventListener("keydown", (ev) => { if (ev.key === "Enter") { ev.preventDefault(); if (!go.disabled) save(); } });

  function draw() {
    go.disabled = !(draft.prefix || "").trim();
    body.replaceChildren(...(draft.why !== null
      ? [el("p", { class: "text-muted-foreground text-xs", text: `Not this one: ${draft.why}.` })]
      : draft.prefix === null ? [el("p", { class: "text-muted-foreground text-xs", text: "…" })]
        : draft.exact ? [el("p", { class: "text-xs text-muted-foreground", text: `Only this same command of ${peerDisplayName(request.agent)}, letter by letter and in this folder. It is approved also if the files it uses change:` }),
          el("code", { class: "wrap-anywhere text-sm", text: draft.prefix }), problem, el("div", {}, go)]
        : [el("label", { class: "grid gap-1 text-xs text-muted-foreground" }, `Commands of ${peerDisplayName(request.agent)} that start with`, input),
          el("p", { class: "text-muted-foreground text-xs", text: request.summary.startsWith("adb ") ? "Longer is safer: adb can also wipe the phone, and write any of your files on that machine, so run anything there. It still asks if the line runs something else too." : "It still asks if the line runs something else too." }),
          problem, el("div", {}, go)]));
  }
  async function offer() {
    if (draft.prefix !== null || draft.why !== null) return;
    try {
      const r = await api("GET", `/api/v1/admin/approvals/${encodeURIComponent(request.id)}/rule`);
      if (r.fits) { draft.prefix = input.value = r.prefix; draft.exact = r.exact; } else draft.why = r.text;
    } catch (e) {
      if (e.status === 401) return;
      draft.why = e.message;
    }
    draw();
  }
  async function save() {
    go.disabled = true;
    problem.textContent = "";
    const prefix = (draft.exact ? draft.prefix : input.value).trim();
    try {
      await api("POST", `/api/v1/admin/approvals/${encodeURIComponent(request.id)}`, { approved: true, reason: null, always: prefix });
      alwaysDrafts.delete(request.id);
      flash(`Approved. ${peerDisplayName(request.agent)} no longer asks for ${draft.exact || prefix === request.summary.split("\n")[0].trim() ? "that same command" : `commands that start with “${prefix}”`}.`);
      await done();
    } catch (e) {
      if (e.status === 401) return;
      problem.textContent = capitalize(e.message);
      go.disabled = false;
      if (e.status === 409) await done();
    }
  }
  const box = el("details", { class: "approval-always", open: draft.open }, el("summary", { text: "Approve always…" }), body);
  box.addEventListener("toggle", () => {
    draft.open = box.open;
    alwaysDrafts.set(request.id, draft);
    if (box.open) offer();
  });
  draw();
  return box;
}

const approvalRules = { list: [], read: 0 };

async function loadApprovalRules() {
  const read = ++approvalRules.read;
  try {
    const list = await api("GET", "/api/v1/admin/approval-rules");
    if (read !== approvalRules.read) return;
    approvalRules.list = list;
    renderApprovalRules();
  } catch (e) {
    if (e.status !== 401 && approvalsDialog.open) $("approvals-error").textContent = `Could not read what is always approved: ${e.message}`;
  }
}

function approvalRule(rule, named) {
  const uses = rule.used ? `${plural(rule.used, "time")}, last ${whenShort(rule.last_used_at)}` : "not used yet";
  const remove = button("Remove", async () => {
    remove.disabled = true;
    try {
      await api("DELETE", `/api/v1/admin/approval-rules/${rule.id}`);
      flash(`${peerDisplayName(rule.agent)} asks again for ${rule.exact ? "that command" : `commands that start with “${rule.prefix}”`}.`);
    } catch (e) {
      if (e.status !== 401 && e.status !== 404) flash(`Could not remove it: ${e.message}`, true);
    }
    loadApprovalRules();
  });
  remove.setAttribute("aria-label", `Remove ${rule.prefix}`);
  return el("li", { class: "approval-rule" },
    el("span", { class: "grid min-w-0 flex-1" },
      el("code", { class: "wrap-anywhere text-sm", text: rule.exact ? rule.prefix : `${rule.prefix} …`, title: rule.exact ? rule.cwd : undefined }),
      rule.exact ? el("span", { class: "text-muted-foreground text-xs wrap-anywhere", text: `In ${rule.cwd}` }) : null,
      el("span", { class: "text-muted-foreground text-xs", text: named ? `${peerDisplayName(rule.agent)} · ${uses}` : capitalize(uses) })),
    remove);
}

function renderApprovalRules() {
  const own = approvalRules.list.filter((r) => r.agent === state.approvalPeer);
  const others = approvalRules.list.filter((r) => r.agent !== state.approvalPeer);
  const open = $("approval-rules").querySelector("details")?.open;
  $("approval-rules").replaceChildren(...(own.length || others.length ? [
    el("h3", { class: "text-xs font-semibold tracking-wide uppercase text-muted-foreground", text: "Always approved" }),
    own.length ? el("ul", { class: "grid gap-2" }, ...own.map((r) => approvalRule(r, false)))
      : el("p", { class: "text-muted-foreground text-xs", text: "Nothing of this agent." }),
    others.length ? el("details", { open: Boolean(open) },
      el("summary", { class: "text-muted-foreground cursor-pointer text-xs", text: `Of other agents (${others.length})` }),
      el("ul", { class: "grid gap-2 pt-2" }, ...others.map((r) => approvalRule(r, true)))) : null,
  ].filter(Boolean) : []));
}

function renderPendingApprovals(focusDeny = false) {
  const now = Date.now();
  const allActive = activeApprovals(now);
  const globalTotal = allActive.length;
  const peerPending = allActive.filter((r) => r.agent === state.approvalPeer);
  const peerExpired = [...state.expiredApprovals.values()].filter((r) => r.agent === state.approvalPeer);

  const counterEl = $("approvals-counter");
  if (globalTotal > 1 && peerPending.length > 0) {
    const firstIdx = allActive.findIndex((r) => r.id === peerPending[0].id);
    counterEl.textContent = `${firstIdx + 1} of ${globalTotal}`;
    counterEl.hidden = false;
  } else if (globalTotal > 0 && peerPending.length === 0) {
    counterEl.textContent = `${globalTotal} elsewhere`;
    counterEl.hidden = false;
  } else {
    counterEl.hidden = true;
  }

  const nextOther = allActive.find((r) => r.agent !== state.approvalPeer);
  const nextBtn = $("approvals-next");
  if (nextOther) {
    nextBtn.textContent = `Next: ${peerDisplayName(nextOther.agent)}`;
    nextBtn.dataset.peer = nextOther.agent;
    nextBtn.hidden = false;
  } else {
    delete nextBtn.dataset.peer;
    nextBtn.hidden = true;
  }

  const missed = unansweredOf(state.approvalPeer).map((c) => unansweredNotice(c));
  // Under one line while something waits: the open request stands alone.
  const fold = $("approvals-unanswered").querySelector("details");
  $("approvals-unanswered").replaceChildren(...(missed.length && peerPending.length
    ? [el("details", { class: "approvals-missed", open: Boolean(fold?.open) },
      el("summary", { text: `${plural(missed.length, "earlier request")} nobody answered` }),
      el("div", { class: "grid gap-2 pt-2" }, ...missed))]
    : missed));
  $("approvals-waiting").replaceChildren(...waitsOf(state.approvalPeer).map((w) => waitNotice(w)));
  const drafts = new Map(Array.from(approvalsList.querySelectorAll("[data-approval-reason]"),
    (input) => [input.dataset.approvalReason, input.value]));

  let firstDenyButton = null;
  const activeRows = peerPending.map((request) => {
    const globalPos = allActive.findIndex((r) => r.id === request.id) + 1;
    const isPlan = request.tool === "ExitPlanMode";
    const asks = (request.questions || []).length > 0;
    const remaining = Math.max(0, approvalExpiresMs(request) - now);
    const reason = el("input", {
      class: "input w-full",
      maxlength: "1024",
      placeholder: isPlan ? "What to change, if you do not approve it" : asks ? "Why not, if you do not answer" : "Optional reason",
      "aria-label": "Optional decision reason",
      "data-approval-reason": request.id,
      value: drafts.get(request.id) || "",
    });
    const approve = request.truncated ? null : el("button", {
      type: "button",
      class: "btn approval-approve-btn",
      "data-approval-action": "approve",
      onclick: () => decide(true),
      disabled: asks && !approvalAnswers(request),
      text: asks ? "Send answer" : isPlan ? "Approve plan" : request.tool === "koine_open_session" ? "Open it" : "Approve",
    });
    const deny = el("button", {
      type: "button",
      class: "btn approval-deny-btn",
      "data-variant": "destructive",
      "data-approval-action": "deny",
      onclick: () => decide(false),
      text: asks ? "Do not answer" : isPlan ? "Not this plan" : request.tool === "koine_open_session" ? "No" : "Deny",
    });
    if (!firstDenyButton) firstDenyButton = deny;
    // OpenCode rejects a session's other pending requests along with this one.
    const cascades = state.cards.get(request.agent)?.kind === "opencode"
      && peerPending.filter((r) => r.conversation === request.conversation).length > 1;

    async function decide(approved) {
      if (approve) approve.disabled = true;
      deny.disabled = true;
      $("approvals-error").textContent = "";
      try {
        await api("POST", `/api/v1/admin/approvals/${encodeURIComponent(request.id)}`,
          { approved, reason: reason.value.trim() || null, whole: Boolean(approved && request.detail),
            ...(approved && asks ? { answers: approvalAnswers(request) } : {}) });
        state.approvalChoices.delete(request.id);
        state.expiredApprovals.delete(request.id);
        await loadApprovals();
      } catch (e) {
        if (e.status !== 401) $("approvals-error").textContent = e.message;
        if (e.status === 409) await loadApprovals();
      } finally {
        if (approve) approve.disabled = asks && !approvalAnswers(request);
        deny.disabled = false;
      }
    }

    return el("li", { class: "approval-card" },
      el("div", { class: "approval-card-head" },
        el("div", { class: "flex min-w-0 flex-wrap items-center gap-2" },
          el("span", { class: "approval-pulse", "aria-hidden": "true" }),
          el("strong", { class: "font-mono text-sm font-semibold", text: approvalTool(request) }),
          globalTotal > 1 ? el("span", { class: "approval-count-pill tabular-nums", text: `${globalPos} of ${globalTotal}` }) : null),
        approvalClock(request, "approval-countdown tabular-nums", false)),
      ...(asks ? request.questions.map((q) => approvalQuestion(request, q, () => { approve.disabled = !approvalAnswers(request); }))
        // The whole text, not in a box of its own: the buttons come after it.
        : [el("pre", { class: request.detail ? `approval-summary approval-whole${isPlan ? " approval-plan" : ""}` : "approval-summary",
          text: request.detail || request.summary })]),
      el("dl", { class: "approval-meta-grid" },
        el("dt", { text: "Directory" }),
        el("dd", { class: "font-mono", text: request.cwd || "—" }),
        ...(request.tool === "koine_open_session" ? [] : [el("dt", { text: "Conversation" }),
          el("dd", { class: "font-mono", text: request.conversation })]),
        el("dt", { text: request.asked_at ? "Asked" : "Expires" }),
        el("dd", { text: fmtTime(request.asked_at || request.expires_at) })),
      reason,
      el("div", { class: "approval-actions" }, approve, deny),
      approveAlways(request, async () => { await loadApprovals(); loadApprovalRules(); }),
      // A subagent's prompt reaches its terminal only after this one.
      request.asked_at && request.ring_at > request.asked_at ? el("p", { class: "text-xs text-muted-foreground",
        text: "It also waits in its terminal. If it is answered there, it goes from here." }) : null,
      // Its parser leaves out `cd`, `export` and the like.
      request.tool === "bash" || request.tool === "shell" ? el("p", { class: "text-xs text-muted-foreground",
        text: "OpenCode shows koine only the commands of the line, not its cd or exports, and the folder of the session, which may not be where it runs. In doubt, look at its terminal. With koine 0.42.0 or later on its machine, you would see it all." }) : null,
      cascades ? el("p", { class: "text-xs text-muted-foreground",
        text: "Denying rejects every pending request of this session" }) : null);
  });

  const expiredRows = peerExpired.map((request) =>
    el("li", { class: "approval-card approval-card-expired", role: "status" },
      el("div", { class: "approval-card-head" },
        el("strong", { class: "font-mono text-sm font-semibold text-muted-foreground", text: approvalTool(request) }),
        el("span", { class: "approval-expired-pill", text: "Expired" })),
      el("p", { class: "text-sm text-muted-foreground", text: "Expired, back to the terminal." }),
      el("p", { class: "truncate font-mono text-xs text-muted-foreground", text: request.summary })));

  const allRows = [...activeRows, ...expiredRows];
  approvalsList.replaceChildren(...(allRows.length ? allRows : [el("li", {
    class: "rounded-xl border border-dashed p-4 text-center text-muted-foreground text-sm",
    text: "No pending tool approvals for this agent.",
  })]));
  updateApprovalScope();

  if (focusDeny && firstDenyButton) {
    requestAnimationFrame(() => firstDenyButton.focus());
  }
}

// Expiry sends no event: each request leaves the list at its expires_at.

function setApprovals(pending) {
  clearTimeout(state.approvalExpiry);
  state.approvalExpiry = null;
  const now = Date.now();
  const open = pending.filter((request) => approvalExpiresMs(request) > now);
  if (open.length) {
    const next = Math.min(...open.map((request) => approvalExpiresMs(request)));
    state.approvalExpiry = setTimeout(() => setApprovals(state.approvals), Math.max(0, next - now));
  }
  const activeIds = new Set(open.map((r) => r.id));
  closeResolvedNotifications(activeIds);
  const ringing = open.filter((r) => approvalRings(r, now));
  if (state.approvalsInitialized) maybeNotifyNewApprovals(ringing);
  for (const r of ringing) state.seenApprovals.add(r.id);
  state.approvalsInitialized = true;

  const changed = JSON.stringify(open) !== JSON.stringify(state.approvals);
  if (changed) {
    if (approvalsDialog.open) {
      for (const old of state.approvals) {
        if (!activeIds.has(old.id) && approvalExpiresMs(old) <= now) {
          state.expiredApprovals.set(old.id, old);
        }
      }
    }
    state.approvals = open;
    renderAgents();
    if (approvalsDialog.open) renderPendingApprovals(false);
  } else {
    renderApprovalIndicators(now);
  }
  syncApprovalTicker();
}

async function loadApprovals() {
  const read = ++state.approvalsRead;
  try {
    const pending = await api("GET", "/api/v1/admin/approvals");
    if (read === state.approvalsRead) setApprovals(pending);
  } catch (e) {
    if (e.status !== 401 && approvalsDialog.open) $("approvals-error").textContent = e.message;
  }
}

async function loadApprovalPolicy(peer) {
  try {
    const policy = await api("GET", approvalPath(peer));
    if (state.approvalPeer !== peer) return;
    state.approvalPolicy = policy;
    updateApprovalScope();
  } catch (e) {
    if (e.status !== 401 && state.approvalPeer === peer) $("approvals-error").textContent = e.message;
  }
}

function openApprovals(peer) {
  state.approvalPeer = peer;
  state.approvalPolicy = null;
  const display = peerDisplayName(peer);
  $("approvals-agent").textContent = display !== peer ? `${display} · ${peer}` : peer;
  $("approvals-error").textContent = "";
  approvalConversation.value = "";
  $("approval-one").open = false;
  approvalsList.replaceChildren();
  const first = activeApprovalsForAgent(peer)[0];
  const hasPending = Boolean(first) && !approvalReads(first);
  renderPendingApprovals(hasPending);
  if (!approvalsDialog.open) approvalsDialog.showModal();
  if (!hasPending) {
    $("approvals-title").focus();
  }
  renderApprovalRules();
  loadApprovalPolicy(peer);
  loadApprovals();
  loadApprovalRules();
}

approvalsDialog.addEventListener("close", () => {
  state.approvalPeer = null;
  state.approvalPolicy = null;
  state.expiredApprovals.clear();
  alwaysDrafts.clear();
  approvalsList.replaceChildren();
});
$("approvals-back").addEventListener("click", () => approvalsDialog.close());
$("approvals-close").addEventListener("click", () => approvalsDialog.close());
$("approvals-next").addEventListener("click", (ev) => {
  const nextPeer = ev.currentTarget.dataset.peer;
  if (nextPeer) openApprovals(nextPeer);
});
$("approval-notify-toggle").addEventListener("click", async () => {
  if (!("Notification" in window)) return;
  if (approvalNotifyEnabled() && Notification.permission === "granted") {
    try { localStorage.removeItem(APPROVAL_NOTIFY_KEY); } catch { /* ignore */ }
    updateNotifyButton();
    return;
  }
  await enableApprovalNotifications();
});

// Asks the browser to show a notification for each new approval while the
// panel is in the background.
async function enableApprovalNotifications() {
  let perm = Notification.permission;
  if (perm === "default") {
    try { perm = await Notification.requestPermission(); } catch { perm = "denied"; }
  }
  if (perm === "granted") {
    try { localStorage.setItem(APPROVAL_NOTIFY_KEY, "1"); } catch { /* ignore */ }
  }
  updateNotifyButton();
  renderApprovalBanner();
}
approvalConversation.addEventListener("input", updateApprovalScope);
approvalManagement.addEventListener("submit", (event) => event.preventDefault());
$("approval-managed-toggle").addEventListener("change", async (event) => {
  const peer = state.approvalPeer;
  if (!peer || !state.approvalPolicy) return;
  const conversation = approvalConversation.value.trim() || null;
  const managed = event.target.checked;
  event.target.disabled = true;
  $("approvals-error").textContent = "";
  try {
    await api("PUT", approvalPath(peer), { managed, conversation });
    await Promise.all([loadApprovalPolicy(peer), loadApprovals(), loadUnseen()]);
  } catch (e) {
    if (e.status !== 401) $("approvals-error").textContent = e.message;
  } finally {
    if (state.approvalPeer === peer) updateApprovalScope();
  }
});

// ---------- host labels ----------

// Names given to hosts in the panel. The feed brings each change.
function setHostLabels(list) {
  state.hostLabels = new Map(list.map((l) => [l.host, l.label]));
  renderAgents();
  renderOpenSessions();
  if (sessionsDialog.open) renderSessions();
}

async function loadHostLabels() {
  try {
    setHostLabels(await api("GET", "/api/v1/admin/host-labels"));
  } catch (e) {
    if (e.status !== 401) flash(`Could not load host names: ${e.message}`, true);
  }
}

const hostRename = $("host-rename-dialog");

let renamedEntry = null; // the hosts of the entry being renamed, its own first

function openHostRename(entry) {
  const { host } = entry;
  renamedEntry = entry.hosts;
  const label = hostName(host) === host ? "" : hostName(host);
  $("host-rename-detected").textContent = host;
  $("host-rename-label").value = label;
  $("host-rename-label").placeholder = host;
  $("host-rename-reset").hidden = !label;
  $("host-rename-error").textContent = "";
  hostRename.showModal();
  $("host-rename-label").select();
}

async function putHostLabel(host, label) {
  const url = `/api/v1/admin/host-labels/${encodeURIComponent(host)}`;
  const r = label ? await api("PUT", url, { label }) : await api("DELETE", url);
  state.hostLabels = new Map(state.hostLabels);
  if (r.label) state.hostLabels.set(host, r.label); else state.hostLabels.delete(host);
  return r.label;
}

// Gives the entry's host the label. An earlier host of the entry that has
// it hands it over: the bus lets only one host show a name.
async function setEntryLabel([host, ...earlier], label) {
  const same = (l) => l?.trim().toLowerCase() === label.toLowerCase();
  const holders = earlier.filter((h) => same(state.hostLabels.get(h))).map((h) => [h, state.hostLabels.get(h)]);
  for (const [h] of holders) await putHostLabel(h, "");
  try {
    return await putHostLabel(host, label);
  } catch (e) {
    for (const [h, old] of holders) await putHostLabel(h, old).catch(() => { /* the first error says it */ });
    throw e;
  }
}

// Back to the detected name: no host of the entry keeps a label. One can
// hold the name another goes back to, so those refused go again after it.
async function clearEntryLabels(hosts) {
  let left = hosts.filter((h) => state.hostLabels.has(h));
  while (left.length) {
    const refused = [];
    let error;
    for (const h of left) {
      try { await putHostLabel(h, ""); } catch (e) {
        if (e.status !== 409) throw e;
        refused.push(h);
        error = e;
      }
    }
    if (refused.length === left.length) throw error;
    left = refused;
  }
}

// An empty name goes back to the detected one.
async function saveHostLabel(label) {
  const [host] = renamedEntry;
  const save = $("host-rename-save");
  if (save.disabled) return;
  save.disabled = true;
  $("host-rename-reset").disabled = true;
  $("host-rename-error").textContent = "";
  try {
    const shown = label ? await setEntryLabel(renamedEntry, label) : await clearEntryLabels(renamedEntry);
    hostRename.close();
    flash(shown ? `${host} now shows as ${shown}.` : `${host} shows its detected name again.`);
  } catch (e) {
    if (e.status !== 401) $("host-rename-error").textContent = e.message;
  } finally {
    renderAgents();
    save.disabled = false;
    $("host-rename-reset").disabled = false;
  }
}

$("host-rename-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  saveHostLabel($("host-rename-label").value.trim());
});
$("host-rename-reset").addEventListener("click", () => saveHostLabel(""));

// Names given to groups in the panel. The group keeps its name: messages,
// tasks and attachments carry it, and its members can use either.
const groupRename = $("group-rename-dialog");

function openGroupRename(g) {
  groupRename.dataset.group = g.id;
  $("group-rename-name").textContent = g.name;
  $("group-rename-label").value = g.alias || "";
  $("group-rename-label").placeholder = g.name;
  $("group-rename-reset").hidden = !g.alias;
  $("group-rename-notify").checked = false;
  $("group-rename-error").textContent = "";
  groupRename.showModal();
  $("group-rename-label").select();
}

// An empty name shows the group's own again.
async function saveGroupAlias(alias) {
  const g = state.groups.find((x) => x.id === groupRename.dataset.group);
  const save = $("group-rename-save");
  if (!g || save.disabled) return;
  save.disabled = $("group-rename-reset").disabled = true;
  $("group-rename-error").textContent = "";
  try {
    const notify = $("group-rename-notify").checked;
    await api("PUT", `${groupUrl(g)}/alias`, { alias, notify });
    groupRename.close();
    await loadGroups(g.id);
    const told = notify ? " Its connected members were told." : "";
    flash(alias ? `${g.name} now shows as ${alias}.${told}` : `${g.name} shows its own name again.${told}`);
  } catch (e) {
    if (e.status !== 401) $("group-rename-error").textContent = e.message;
  } finally {
    save.disabled = $("group-rename-reset").disabled = false;
  }
}

$("group-rename-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  saveGroupAlias($("group-rename-label").value.trim());
});
$("group-rename-reset").addEventListener("click", () => saveGroupAlias(""));

// ---------- start ----------

// Sessions opened through hosts' launchers.
const sessionsDialog = $("sessions-dialog");
const startDialog = $("session-start-dialog");

// Whether it could be read.
async function loadLaunchers() {
  const before = JSON.stringify(state.launchers);
  try {
    state.launchers = await api("GET", "/api/v1/admin/launchers");
  } catch (e) {
    if (e.status !== 401) $("session-error").textContent = e.message;
    return false;
  }
  const changed = JSON.stringify(state.launchers) !== before || !state.launchersLoaded;
  state.launchersLoaded = true;
  // Only on a change: drawing the lists again drops the focus in them.
  if (changed) {
    if (sessionsDialog.open) renderSessions();
    if (startDialog.open) renderStart();
    renderOpenSessions();
    renderAgents();
    loadFrequent();
  }
  checkTerminal();
  return true;
}

function fillSelect(select, values, label = (v) => v) {
  const keep = select.value;
  select.replaceChildren(...values.map((v) => el("option", { value: v, text: label(v) })));
  if (values.includes(keep)) select.value = keep;
}

// The hour is enough for today's.
function sinceTime(iso) {
  const at = new Date(iso);
  return at.toDateString() === new Date().toDateString()
    ? at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : at.toLocaleDateString([], { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
}

const canView = (launcher) => launcher.terminal === "view" || launcher.terminal === "control";

function sessionItem(launcher, session) {
  const client = clientNames.get(session.client) || session.client;
  const host = hostName(launcher.host) || launcher.id;
  const project = projectName(session.project);
  const inner = [
    clientIcon(session.client, client),
    el("span", { class: "grid min-w-0 flex-1" },
      el("span", { class: "truncate text-sm font-medium", title: session.project, text: `${project} · ${client}` }),
      el("span", { class: "text-muted-foreground truncate text-xs", text: `${host} · since ${sinceTime(session.started_at)}` })),
    launcher.terminal === "control" ? null
      : el("span", { class: "flag", text: launcher.terminal === "view" ? "View only" : "Terminal off",
        title: launcher.terminal === "view" ? undefined : "Start its launcher with --terminal view or control to see it here" }),
  ];
  return el("li", { class: "session-row", "data-session": `${launcher.id} ${session.name}` },
    canView(launcher)
      ? el("button", { type: "button", class: "session-open", "aria-label": `Terminal of ${client} in ${project} on ${host}`,
        onclick: () => { sessionsDialog.close(); openTerminal(launcher, session); } }, inner)
      : el("div", { class: "session-open" }, inner),
    moreButton(`Actions for ${client} in ${project} on ${host}`, (btn) => openMenu(btn, `Actions for ${session.name}`, [
      { label: "Close session", run: () => closeSession(launcher, session), danger: true },
    ], el("p", { class: "text-muted-foreground font-mono text-xs wrap-anywhere", text: `${session.project} · tmux ${session.name}` }))));
}

// Draws `list` with the sessions `keep` lets through, latest first, and
// leaves the focus where it was.
function drawSessions(list, keep, none) {
  const focused = list.contains(document.activeElement) ? document.activeElement.closest("[data-session]")?.dataset.session : null;
  const onMenu = document.activeElement?.matches(".icon-btn");
  const all = state.launchers.flatMap((l) => l.sessions.map((s) => [l, s])).filter(([l, s]) => keep(l, s))
    .sort((a, b) => b[1].started_at.localeCompare(a[1].started_at));
  list.replaceChildren(...(all.length ? all.map(([l, s]) => sessionItem(l, s)) : [el("li", { class: "session-none", text: none })]));
  if (!focused) return;
  const row = [...list.children].find((li) => li.dataset.session === focused);
  row?.querySelector(onMenu ? ".icon-btn" : ".session-open")?.focus({ preventScroll: true });
}

// ----- the sessions opened most -----

state.frequent = { spots: [], since: null, counting: false };
let frequentMore = false;
const frequentOpening = new Set();
const spotKey = (s) => `${s.launcher} ${s.client} ${s.project}`;

async function loadFrequent() {
  try {
    state.frequent = await api("GET", "/api/v1/admin/launchers/frequent");
  } catch { return; } // an older koined has none
  renderFrequent();
}

// One row: the agent's name large; machine, client and folder small.
function frequentItem(s, inDialog) {
  const client = clientNames.get(s.client) || s.client;
  const host = hostName(s.host) || s.host || s.launcher.split(":").pop();
  // Opening until its launcher lists it; then a tap opens its terminal.
  if (s.session) frequentOpening.delete(spotKey(s));
  const opening = frequentOpening.has(spotKey(s));
  // The machine is what gets cut; how it is goes to the right, where no
  // name can push it out.
  const where = `${projectName(s.project)} · ${client} · ${host}`;
  const state_ = !s.online ? "not connected" : s.session ? `open ${fmtDurationShort(Date.now() - Date.parse(s.session.started_at))}` : opening ? "opening…" : "";
  const inner = [
    clientIcon(s.client, client),
    el("span", { class: "grid min-w-0 flex-1" },
      el("span", { class: "frequent-name truncate", text: s.name }),
      el("span", { class: "text-muted-foreground truncate text-xs", title: s.project, text: where })),
    state_ ? el("span", { class: "flag", text: state_ }) : null,
  ];
  return el("li", { class: `session-row${s.online ? "" : " frequent-off"}`, "data-spot": spotKey(s) },
    el("button", { type: "button", class: "session-open", disabled: opening,
      "aria-label": `${s.name}: ${client} in ${projectName(s.project)} on ${host}${s.session ? ", open" : ""}`,
      onclick: () => openSpot(s, inDialog) }, inner),
    moreButton(`Actions for ${s.name}`, (btn) => openMenu(btn, `Actions for ${s.name}`, [
      s.online ? { label: "Open with a first message…", run: () => { if (!inDialog) openStart(s.launcher); $("session-host").value = s.launcher; renderStart(); $("session-client").value = s.client; $("session-project").value = s.project; $("session-first").focus(); } } : null,
      { label: s.pinned ? "Unpin" : "Pin to the top", run: () => changeSpot(s, { pinned: !s.pinned }) },
      { label: "Take off the list", run: () => changeSpot(s, { hidden: true }) },
    ], el("p", { class: "text-muted-foreground font-mono text-xs wrap-anywhere", text: `${s.project} · ${client} · ${host}` }))));
}

function renderFrequent() {
  const spots = state.frequent.spots || [];
  $("frequent").hidden = spots.length === 0 && !state.frequent.counting;
  // On a phone four, and the rest on a tap: who is connected stays in view.
  const room = phoneWidth.matches && !frequentMore ? 4 : 6;
  const shown = spots.slice(0, room);
  $("frequent-list").replaceChildren(...shown.map((s) => frequentItem(s, false)),
    ...(spots.length > room ? [el("li", {}, el("button", { type: "button", class: "frequent-more", text: `${spots.length - room} more`,
      onclick: () => { frequentMore = true; renderFrequent(); } }))] : []),
    ...(spots.length === 0 ? [el("li", { class: "session-none", text: "Sessions you open here show up here, to open them again in one tap." })] : []));
  $("frequent-note").textContent = state.frequent.counting ? "Counting from today."
    : state.frequent.since ? `From the sessions you opened since ${new Date(state.frequent.since).toLocaleDateString([], { day: "numeric", month: "short" })}.` : "";
  $("start-frequent").replaceChildren(...spots.filter((s) => s.online && !s.session).slice(0, 6).map((s) => frequentItem(s, true)));
}

// One tap: its terminal if it is open, else start it, with a way back.
async function openSpot(s, inDialog) {
  const key = spotKey(s);
  const host = hostName(s.host) || s.host;
  if (s.session) {
    const launcher = state.launchers.find((l) => l.id === s.launcher);
    const session = launcher?.sessions.find((x) => x.name === s.session.name);
    if (launcher && session && canView(launcher)) { if (inDialog) startDialog.close(); openTerminal(launcher, session); return; }
    if (s.agent) { if (inDialog) startDialog.close(); showView("chats"); openChat(s.agent); return; }
  }
  if (!s.online) { flash(`${host} is not connected.`, true); return; }
  if (frequentOpening.has(key)) return;
  frequentOpening.add(key);
  renderFrequent();
  // What was open before: the new one is the one not among them, whatever
  // the clocks say.
  const before = new Set((state.launchers.find((l) => l.id === s.launcher)?.sessions || []).map((x) => x.name));
  const client = clientNames.get(s.client) || s.client;
  try {
    const sent = await api("POST", `/api/v1/admin/launchers/${encodeURIComponent(s.launcher)}/sessions`, { client: s.client, project: s.project, first_message: null });
    if (sent?.id) launchWaits.set(sent.id, `${s.name} did not open`);
  } catch (e) {
    frequentOpening.delete(key);
    renderFrequent();
    if (e.status !== 401) flash(`Not opened: ${e.message}`, true);
    return;
  }
  if (inDialog) startDialog.close();
  // A wrong tap is cheap: Close it while the notice shows.
  flash(`Opening ${client} in ${projectName(s.project)} on ${host}…`, false, () => closeOpened(s, before), "Close it");
  setTimeout(async () => { await loadLaunchers(); frequentOpening.delete(key); loadFrequent(); }, 3000);
}

// Closes the session a tap just opened, once its launcher lists it.
async function closeOpened(s, before) {
  for (let i = 0; i < 20; i++) {
    await loadLaunchers();
    const launcher = state.launchers.find((l) => l.id === s.launcher);
    const session = launcher?.sessions.find((x) => x.client === s.client && x.project === s.project && !before.has(x.name));
    if (session) {
      try {
        const sent = await api("DELETE", `/api/v1/admin/launchers/${encodeURIComponent(s.launcher)}/sessions/${encodeURIComponent(session.name)}`);
        if (sent?.id) launchWaits.set(sent.id, `${s.name} did not close`);
        flash(`Closed ${projectName(s.project)} on ${hostName(s.host) || s.host}.`);
      } catch (e) { if (e.status !== 401) flash(`Could not close: ${e.message}`, true); }
      setTimeout(() => { loadLaunchers(); loadFrequent(); }, 2000);
      return;
    }
    await new Promise((z) => setTimeout(z, 500));
  }
  flash("It did not open in time, so there is nothing to close.", true);
}

async function changeSpot(s, change) {
  try {
    await api("PUT", "/api/v1/admin/launchers/frequent", { launcher: s.launcher, client: s.client, project: s.project, ...change });
  } catch (e) { if (e.status !== 401) flash(`Not done: ${e.message}`, true); return; }
  loadFrequent();
}

function renderOpenSessions() {
  $("open-sessions").hidden = !state.launchers.length;
  drawSessions($("open-sessions-list"), () => true, "No open sessions.");
}

function renderSessions() {
  const only = state.sessionsOnly;
  drawSessions($("session-list"), (l, s) => !only || only.has(`${l.id} ${s.name}`), "None is open now.");
}

function renderStart() {
  fillSelect($("session-host"), state.launchers.map((l) => l.id),
    (id) => hostName(state.launchers.find((l) => l.id === id)?.host) || id);
  const launcher = state.launchers.find((l) => l.id === $("session-host").value);
  fillSelect($("session-client"), launcher ? launcher.clients : [], (c) => clientNames.get(c) || c);
  fillSelect($("session-project"), launcher ? launcher.projects : []);
  $("session-submit").disabled = !launcher || !launcher.clients.length || !launcher.projects.length;
}

async function closeSession(launcher, session) {
  if (!await ask(`Close ${session.name} on ${hostName(launcher.host)}?`,
    "The client stops and its agent goes offline. Unsaved work in that session is lost.", "Close session")) return;
  try {
    const sent = await api("DELETE", `/api/v1/admin/launchers/${encodeURIComponent(launcher.id)}/sessions/${encodeURIComponent(session.name)}`);
    if (sent?.id) launchWaits.set(sent.id, `${projectName(session.project)} on ${hostName(launcher.host)} did not close`);
    flash(`Asked ${hostName(launcher.host)} to close ${session.name}.`);
  } catch (e) {
    flash(`Could not close: ${e.message}`, true);
  }
  setTimeout(loadLaunchers, 2000);
}

// The list of open sessions; with `only` (a Set of "launcher session"),
// those, and `note` says why.
function openSessions(only = null, note = "") {
  state.sessionsOnly = only;
  $("sessions-note").textContent = note;
  renderSessions();
  sessionsDialog.showModal();
}

function openStart(launcherId) {
  $("session-error").textContent = "";
  renderStart();
  if (launcherId) { $("session-host").value = launcherId; renderStart(); }
  startDialog.showModal();
}
$("open-sessions-start").addEventListener("click", () => openStart());
$("sessions-start").addEventListener("click", () => { sessionsDialog.close(); openStart(); });
$("session-host").addEventListener("change", renderStart);
$("session-start").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const id = $("session-host").value;
  const host = hostName(state.launchers.find((l) => l.id === id)?.host) || id;
  $("session-submit").disabled = true;
  $("session-error").textContent = "";
  try {
    const sent = await api("POST", `/api/v1/admin/launchers/${encodeURIComponent(id)}/sessions`, {
      client: $("session-client").value,
      project: $("session-project").value,
      first_message: $("session-first").value.trim() || null,
    });
    if (sent?.id) launchWaits.set(sent.id, `${clientNames.get($("session-client").value) || $("session-client").value} in ${projectName($("session-project").value)} on ${host} did not open`);
    $("session-first").value = "";
    startDialog.close();
    flash(`Asked ${host} to open the session. It shows under Open sessions in a moment.`);
    setTimeout(loadLaunchers, 3000);
  } catch (e) {
    $("session-error").textContent = e.message;
  } finally {
    $("session-submit").disabled = false;
  }
});

// ----- the agents of a group that are not connected -----

const groupOpen = $("group-open-dialog");
const openAgentsLabel = (g) => `Open the ${g.members.filter((id) => !agentOnline(g.namespace, id)).length} offline…`;

// Why the session of `row` cannot be opened from here, or how it is opened.
function openWay(row) {
  const host = row.host ? hostName(row.host) : "";
  const client = clientNames.get(row.client) || row.client;
  return {
    ready: () => `${client} · ${projectName(row.project)} · ${host}`,
    opening: () => "Opening: it has yet to connect.",
    asleep: () => `${client} · ${projectName(row.project)} · ${host}. Asleep: it wakes up and keeps its conversation.`,
    still_open: () => row.client === "opencode" ? `Asleep: its session on ${host} is open, but OpenCode closed koine in it. Write something in its terminal to wake it, or update koine there.` : `Its session on ${host} is open, but koine stopped in it: close it first, from Open sessions.`,
    no_launcher: () => `${host} has no launcher: open it there.`,
    not_connected: () => `${host} is not connected.`,
    no_client: () => `The launcher of ${host} does not find ${client}.`,
    no_project: () => `The launcher of ${host} does not offer ${row.project}.`,
    unknown: () => "It has not connected for a while: nobody knows where it runs.",
    disabled: () => "Disabled.",
  }[row.state]?.() || "It cannot be opened from here.";
}

function countGroupOpen() {
  const n = $("group-open-list").querySelectorAll("input:checked").length;
  $("group-open-submit").textContent = n ? `Open ${n}` : "Open";
  $("group-open-submit").disabled = !n;
}

async function openGroupOpen(g) {
  $("group-open-error").textContent = "";
  let rows;
  try {
    rows = (await api("GET", `${groupUrl(g)}/sessions`)).offline;
  } catch (e) {
    if (e.status !== 401) flash(`Could not read its agents: ${e.message}`, true);
    return;
  }
  if (!rows.length) { flash("All its agents are online."); return; }
  const opens = (r) => r.state === "ready" || r.state === "asleep";
  const ready = rows.filter(opens);
  groupOpen.dataset.group = g.id;
  $("group-open-title").textContent = `Open the agents of ${groupShown(g)}`;
  const anew = ready.some((r) => r.state === "ready");
  $("group-open-first").placeholder = anew ? "They start anew: say what to go on with" : "Say what to go on with";
  $("group-open-note").textContent = ready.length && !anew
    ? "Those asleep wake up, and keep their conversation."
    : ready.length ? `Each opens a new session in its folder, with its name, role, groups and norms, but not its last conversation.${ready.some((r) => r.state === "asleep") ? " Those asleep only wake up." : ""}`
    : "None of those offline can be opened from here.";
  $("group-open-list").replaceChildren(...[...ready, ...rows.filter((r) => !opens(r))].map((r) => {
    const can = opens(r);
    return el("li", {}, el(can ? "label" : "div", { class: "group-open-row", "data-off": String(!can) },
      can ? el("input", { type: "checkbox", class: "input", checked: true, value: r.agent.slice(r.agent.indexOf(":") + 1), onchange: countGroupOpen }) : null,
      el("span", { class: "grid min-w-0 flex-1" },
        el("strong", { class: "truncate text-sm font-medium", text: r.name }),
        el("span", { class: "text-muted-foreground text-xs wrap-anywhere", text: openWay(r) }))));
  }));
  $("group-open-first-label").hidden = $("group-open-submit").hidden = !ready.length;
  $("group-open-cancel").textContent = ready.length ? "Cancel" : "Close";
  countGroupOpen();
  groupOpen.showModal();
  $("group-open-title").focus();
}

$("group-open-cancel").addEventListener("click", () => groupOpen.close());
$("group-open-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const g = state.groups.find((x) => x.id === groupOpen.dataset.group);
  const agents = [...$("group-open-list").querySelectorAll("input:checked")].map((i) => i.value);
  if (!g || !agents.length || $("group-open-submit").disabled) return;
  $("group-open-submit").disabled = true;
  $("group-open-error").textContent = "";
  try {
    const r = await api("POST", `${groupUrl(g)}/sessions`, { agents, first_message: $("group-open-first").value.trim() || null });
    const name = (id) => agentName(...splitKey(id));
    for (const o of r.opened) launchWaits.set(o.command, `${name(o.agent)} did not open`);
    $("group-open-first").value = "";
    groupOpen.close();
    if (r.failed.length) flash(`Not opened: ${r.failed.map((f) => `${name(f.agent)} (${f.error})`).join(", ")}.${r.opened.length ? ` Opening ${r.opened.length}.` : ""}`, true);
    else flash(`Opening ${plural(r.opened.length, "session")}. Each shows as online once it connects.`);
    setTimeout(loadLaunchers, 3000);
  } catch (e) {
    if (e.status !== 401) $("group-open-error").textContent = e.message;
  } finally {
    countGroupOpen();
  }
});

// ---------- terminal rules ----------

// Pure: what the terminal decides, apart from the page.

// A session's address in the panel: #/terminal/<launcher>/<session>. Only
// names, and after the #, so no server or proxy sees it.
const terminalHash = (id, name) => `#/terminal/${encodeURIComponent(id)}/${encodeURIComponent(name)}`;
function parseTerminalHash(hash) {
  const m = /^#\/terminal\/([^/]+)\/([^/]+)$/.exec(hash);
  if (!m) return null;
  try {
    const [id, name] = [decodeURIComponent(m[1]), decodeURIComponent(m[2])];
    return /^[\w.:-]{1,200}$/.test(id) && /^[\w.-]{1,200}$/.test(name) ? { id, name } : null;
  } catch { return null; }
}

// Where a session stands in the launchers koined lists (only the online
// ones). tmux names repeat, so the start time tells a new one apart.
function findSession(launchers, id, name, startedAt = null) {
  const launcher = launchers.find((l) => l.id === id);
  if (!launcher) return { at: "offline" };
  const session = launcher.sessions.find((s) => s.name === name);
  if (!session) return { at: "ended", launcher };
  if (startedAt && session.started_at !== startedAt) return { at: "ended", launcher, again: true };
  if (launcher.terminal !== "view" && launcher.terminal !== "control") return { at: "off", launcher, session };
  return { at: "open", launcher, session };
}

// Limits of one request (koine_protocol::launch::check_input).
const TYPED_CHARS = 4096;
const TYPED_PIECES = 64;

// Clients where `\` and Enter write a line break. The others would send the
// message at the Enter, so theirs go as spaces, unless the launcher types
// Control-J for them (`newline`).
const lineBreakClients = new Set(["claude"]);

// Whether the launcher writes line breaks with Control-J in `client`'s
// sessions: it announces the key and the clients where it was measured.
const typesNewline = (launcher, client) =>
  Boolean(launcher?.features?.includes("newline") && launcher.newline_clients?.includes(client));

// What goes for `text`: tabs would complete something and other control
// characters are refused.
const cleanText = (text) => text.replace(/\r\n?/g, "\n").replace(/\t/g, "    ").replace(/[\x00-\x09\x0b-\x1f\x7f-\x9f]/g, "").replace(/\n+$/, "");
const joinsLines = (text, client, newline = false) => !newline && !lineBreakClients.has(client) && cleanText(text).includes("\n");

// The requests that write `text`, each a list of pieces, without the last
// Enter.
function textBatches(text, client, newline = false) {
  let clean = cleanText(text);
  if (joinsLines(text, client, newline)) clean = clean.replace(/ *\n+ */g, " ");
  const batches = [[]];
  let chars = 0;
  // `pieces` stay together: a `\` never waits for its Enter.
  const put = (...pieces) => {
    const n = pieces.reduce((sum, p) => sum + (p.text ? [...p.text].length : 0), 0);
    if (batches.at(-1).length + pieces.length > TYPED_PIECES || chars + n > TYPED_CHARS) { batches.push([]); chars = 0; }
    batches.at(-1).push(...pieces);
    chars += n;
  };
  clean.split("\n").forEach((line, i) => {
    if (i) { if (newline) put({ key: "newline" }); else put({ text: "\\" }, { key: "enter" }); }
    const all = [...line];
    for (let at = 0; at < all.length; at += TYPED_CHARS) put({ text: all.slice(at, at + TYPED_CHARS).join("") });
  });
  return batches.filter((b) => b.length);
}

// What a screen shows, line by line, without colours, borders or spaces.
const screenText = (content) => content.replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "").replace(/\x1b\[[^@-~]*[@-~]/g, "")
  .replace(/[^\S\n]|[\u2500-\u259f]/g, "");
// How many times it shows `tail`, also when a client's box wraps it. A few
// characters, such as a 2, could be anything: they count only on a line of
// their own, as in a prompt, and not in "2. Yes".
function countOf(shown, tail) {
  if (!tail) return 0;
  if (tail.length > 3) return shown.replaceAll("\n", "").split(tail).length - 1;
  return shown.split("\n").filter((line) => line.endsWith(tail) && !/[\p{L}\p{N}]/u.test(line.slice(0, -tail.length))).length;
}
// How a client shows a long paste: [Pasted text #1], [Pasted Content 3001 chars].
const pastes = (shown) => (shown.match(/\[Pasted/g) || []).length;
const textTail = (text) => [...cleanText(text).replace(/[\s\u2500-\u259f]/g, "")].slice(-16).join("");

// Whether `now` shows the text that `before` did not: its end once more, or
// one more collapsed paste.
const showsText = (before, now, tail) => countOf(now, tail) > countOf(before, tail) || pastes(now) > pastes(before);

// Splits direct typing into requests. An Enter right behind text is a line
// break for Codex, and Escape with a key behind it is Alt with that key:
// each goes on its own. Returns the first request and leaves the rest.
function takeTyped(keys) {
  const alone = (p) => p.key === "enter" || p.key === "escape";
  if (keys.length && alone(keys[0])) return keys.splice(0, 1);
  const stop = keys.findIndex(alone);
  return keys.splice(0, Math.min(stop < 0 ? keys.length : stop, TYPED_PIECES));
}

// An id for each typing request: the browser may send a request again by
// itself when its connection drops, and koined types an id only once.
const requestId = () => (crypto.randomUUID ? crypto.randomUUID()
  : [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join(""));

// The size a phone asks its session to take: as many columns as fit its
// width at `font` px, and as many rows as its height, with the on-screen
// keyboard closed (koine_protocol::launch::FIT_*).
const FIT = { cols: [40, 500], rows: [12, 200], font: 12, line: 1.25 };
function fitSize(width, height, font, advance) {
  const clamp = (n, [lo, hi]) => Math.max(lo, Math.min(hi, n));
  return {
    cols: clamp(Math.floor(width / (font * advance)), FIT.cols),
    rows: clamp(Math.floor(height / (font * FIT.line)), FIT.rows),
  };
}
// Whether a new size is worth a refit: a rotation or a zoom, not a few
// pixels.
const newSize = (old, size) => !old || old.cols !== size.cols || Math.abs(old.rows - size.rows) > 2;

// What the status line adds about the session's size.
function sizeNote(seen, asked) {
  if (!seen) return "";
  if (seen.attached) return asked ? "kept at the size of someone attached" : "";
  if (!seen.fitted) return "";
  if (!asked) return "fitted to a phone";
  return seen.cols < asked.cols || seen.rows < asked.rows ? "fitted to a smaller screen" : "fitted here";
}

// The font size that shows `cols` columns in `width` px; `advance` is a
// character's width at 1 px.
const FONT = { min: 9, max: 15, least: 6, most: 28 };
const fitFont = (width, cols, advance) =>
  Math.max(FONT.min, Math.min(FONT.max, Math.floor((width / (cols * advance)) * 10) / 10));

// The scroll offset that keeps [from, to] in view with `margin` around,
// moving as little as possible.
function scrollFor(offset, view, from, to, margin) {
  if (to + margin <= view) return 0;
  if (from - margin < offset) return Math.max(0, from - margin);
  if (to + margin > offset + view) return to + margin - view;
  return offset;
}

// ---------- terminals ----------

// The screen of a launcher's session, as tmux shows it, and, when the host
// allows it (`koine launcher --terminal control`), the keys typed into it.
const terminalDialog = $("terminal-dialog");

// The 16 ANSI colours, then the 6×6×6 cube and the greys of 256.
const ANSI = ["#1e1e1e", "#cd3131", "#0dbc79", "#e5e510", "#2472c8", "#bc3fbc", "#11a8cd", "#e5e5e5",
  "#666666", "#f14c4c", "#23d18b", "#f5f543", "#3b8eea", "#d670d6", "#29b8db", "#ffffff"];
function color256(n) {
  if (n < 16) return ANSI[n];
  if (n >= 232) { const v = 8 + (n - 232) * 10; return `rgb(${v},${v},${v})`; }
  const i = n - 16;
  const c = (x) => (x ? 55 + x * 40 : 0);
  return `rgb(${c(Math.floor(i / 36))},${c(Math.floor(i / 6) % 6)},${c(i % 6)})`;
}

// Applies SGR parameters to `st`; returns how many it used.
function applySgr(st, p, i) {
  const n = p[i];
  if (n === 0) Object.assign(st, { fg: null, bg: null, bold: false, dim: false, italic: false, underline: false, inverse: false });
  else if (n === 1) st.bold = true;
  else if (n === 2) st.dim = true;
  else if (n === 3) st.italic = true;
  else if (n === 4) st.underline = true;
  else if (n === 7) st.inverse = true;
  else if (n === 22) { st.bold = false; st.dim = false; }
  else if (n === 23) st.italic = false;
  else if (n === 24) st.underline = false;
  else if (n === 27) st.inverse = false;
  else if (n >= 30 && n <= 37) st.fg = ANSI[n - 30];
  else if (n >= 90 && n <= 97) st.fg = ANSI[n - 82];
  else if (n === 39) st.fg = null;
  else if (n >= 40 && n <= 47) st.bg = ANSI[n - 40];
  else if (n >= 100 && n <= 107) st.bg = ANSI[n - 92];
  else if (n === 49) st.bg = null;
  else if (n === 38 || n === 48) {
    const key = n === 38 ? "fg" : "bg";
    if (p[i + 1] === 5 && p[i + 2] !== undefined) { st[key] = color256(p[i + 2]); return 3; }
    if (p[i + 1] === 2 && p[i + 4] !== undefined) { st[key] = `rgb(${p[i + 2]},${p[i + 3]},${p[i + 4]})`; return 5; }
  }
  return 1;
}

// One line of a screen as styled runs: [{text, st}], escape sequences
// other than colours dropped.
function sgrRuns(line, st) {
  const runs = [];
  let text = "";
  const push = () => { if (text) runs.push({ text, st: { ...st } }); text = ""; };
  for (let i = 0; i < line.length; i++) {
    if (line[i] !== "\x1b") { text += line[i]; continue; }
    const next = line[i + 1];
    if (next === "[") {
      let j = i + 2;
      while (j < line.length && !/[@-~]/.test(line[j])) j++;
      if (line[j] === "m") {
        push();
        const p = line.slice(i + 2, j).split(/[;:]/).map((x) => (x === "" ? 0 : Number(x)));
        for (let k = 0; k < p.length;) k += applySgr(st, p, k);
      }
      i = j;
    } else if (next === "]") {
      // OSC (links): up to BEL or ESC \.
      let j = i + 2;
      while (j < line.length && line[j] !== "\x07" && !(line[j] === "\x1b" && line[j + 1] === "\\")) j++;
      i = line[j] === "\x07" ? j : j + 1;
    } else {
      i += 1;
    }
  }
  push();
  return runs;
}

function styledSpan(text, st, cursor) {
  const span = el("span", { text });
  const [fg, bg] = st.inverse ? [st.bg || "#1e1e1e", st.fg || "#e5e5e5"] : [st.fg, st.bg];
  if (fg) span.style.color = fg;
  if (bg) span.style.backgroundColor = bg;
  if (st.bold) span.style.fontWeight = "bold";
  if (st.dim) span.style.opacity = "0.7";
  if (st.italic) span.style.fontStyle = "italic";
  if (st.underline) span.style.textDecoration = "underline";
  if (cursor) span.className = "term-cursor";
  return span;
}

function renderScreen(s) {
  const lines = s.content.replace(/\n$/, "").split("\n");
  while (lines.length < s.rows) lines.push("");
  const st = { fg: null, bg: null };
  const nodes = [];
  lines.slice(0, s.rows).forEach((line, y) => {
    let col = 0;
    for (const run of sgrRuns(line, st)) {
      const chars = [...run.text];
      if (y === s.cursor_y && s.cursor_x >= col && s.cursor_x < col + chars.length) {
        const at = s.cursor_x - col;
        if (at) nodes.push(styledSpan(chars.slice(0, at).join(""), run.st));
        nodes.push(styledSpan(chars[at], run.st, true));
        if (at + 1 < chars.length) nodes.push(styledSpan(chars.slice(at + 1).join(""), run.st));
      } else {
        nodes.push(styledSpan(run.text, run.st));
      }
      col += chars.length;
    }
    if (y === s.cursor_y && s.cursor_x >= col) {
      nodes.push(" ".repeat(s.cursor_x - col), styledSpan(" ", {}, true));
    }
    nodes.push("\n");
  });
  $("terminal-screen").replaceChildren(...nodes);
}

// What the open terminal is: which session, its feed and what waits to go.
// A new object each time, so late answers of the previous one go nowhere.
let terminal = null;
// Text not sent yet, by session, while the page lives.
const terminalDrafts = new Map();
const terminalFontKey = "koine.terminal.font";
// A live feed repeats the screen every 10 s even if nothing changed.
const TERMINAL_SILENCE = 25000;
const TERMINAL_RETRY = [1000, 2000, 5000, 10000];

const terminalUrl = (t) =>
  `/api/v1/admin/launchers/${encodeURIComponent(t.id)}/sessions/${encodeURIComponent(t.name)}`;
const terminalDraftKey = (t) => `${t.id} ${t.name}`;
const terminalCanType = () => terminal?.link === "live" && terminal.access === "control";

function openTerminal(launcher, session) {
  const hash = terminalHash(launcher.id, session.name);
  if (location.hash !== hash) history[terminal ? "replaceState" : "pushState"]({ terminal: true }, "", hash);
  showTerminal(launcher.id, session.name);
}

// Follows the address: Back, Forward, a bookmark, or signing in.
function followAddress() {
  if (!state.csrf) return;
  const at = parseTerminalHash(location.hash);
  if (!at) { hideTerminal(); return; }
  if (terminal?.id !== at.id || terminal.name !== at.name) showTerminal(at.id, at.name);
}
window.addEventListener("popstate", followAddress);

function showTerminal(id, name) {
  if (terminal) dropTerminal();
  terminal = {
    id, name, startedAt: null, client: "", access: null, link: "connecting", seen: null, at: 0, frames: 0,
    feed: null, retry: null, tries: 0, keys: [], sending: null, job: false, closed: false, follow: true, notice: null,
    features: [], newline: false, asked: null, askedWidth: 0, history: null, historyLines: 0, pausedAt: 0,
  };
  $("terminal-screen").replaceChildren();
  $("terminal-screen").scrollTo(0, 0);
  $("terminal-text").value = terminalDrafts.get(terminalDraftKey(terminal)) || "";
  $("terminal-text").readOnly = false;
  describeTerminal();
  setLink("connecting");
  if (!terminalDialog.open) terminalDialog.showModal();
  sizeTerminalText();
  fitTerminal();
  // On a phone the keyboard waits until it is asked for.
  $(coarsePointer.matches ? "terminal-title" : "terminal-screen").focus({ preventScroll: true });
  connectTerminal(terminal, !state.launchersLoaded);
}

// Stops looking at it. A message half way (text written, Enter to come)
// ends on its own first.
function dropTerminal() {
  const t = terminal;
  if (!t) return;
  keepDraft();
  terminal = null;
  t.closed = true;
  clearTimeout(t.retry);
  disarmCtrlC();
  clearTimeout(t.refit);
  closeHistory(t);
  if (!t.job) endFeed(t);
}

function hideTerminal() {
  dropTerminal();
  if (terminalDialog.open) terminalDialog.close();
  $("terminal-screen").replaceChildren();
}

// Closed by the reader: the address goes too.
terminalDialog.addEventListener("close", () => {
  // The event comes later: by then another one may be open.
  if (!terminal || terminalDialog.open) return;
  dropTerminal();
  $("terminal-screen").replaceChildren();
  if (!parseTerminalHash(location.hash)) return;
  if (history.state?.terminal) history.back();
  else history.replaceState(null, "", location.pathname + location.search);
});
$("terminal-back").addEventListener("click", () => terminalDialog.close());

function endFeed(t) {
  t.feed?.close();
  t.feed = null;
}

function describeTerminal() {
  const { launcher, session } = findSession(state.launchers, terminal.id, terminal.name);
  if (session && !terminal.startedAt) terminal.startedAt = session.started_at;
  if (session) terminal.client = session.client;
  if (launcher) {
    terminal.access = launcher.terminal;
    terminal.features = launcher.features || [];
    terminal.newline = terminal.access === "control" && typesNewline(launcher, terminal.client);
  }
  const client = clientNames.get(terminal.client) || terminal.client;
  terminal.title = session
    ? `${projectName(session.project)} · ${client}`
    : terminal.title || terminal.name;
  terminal.where = launcher ? hostName(launcher.host) : terminal.where || terminal.id;
  $("terminal-title").textContent = terminal.title;
  $("terminal-controls").hidden = terminal.access !== "control";
  showTerminalTools();
  hintTerminal();
}

// The tools the launcher offers for what the screen shows now: its history
// on the normal screen, Page Up/Down on the alternate one.
function showTerminalTools() {
  const t = terminal;
  const alternate = Boolean(t?.seen?.alternate);
  $("terminal-history-open").hidden = !t?.features.includes("history") || !t.seen || alternate;
  $("terminal-pages").hidden = t?.access !== "control" || !t.features.includes("page_keys") || !alternate;
}

// Whether this screen asks its session to fit it: a phone, on a launcher
// that lets it type and fits sessions.
const asksFit = (t) => coarsePointer.matches && t.access === "control" && t.features.includes("fit");

// The size to ask for now. The rows are measured with the keyboard closed
// and kept while it opens, so it never resizes the session.
function measureFit(t) {
  if (!asksFit(t)) return null;
  const screen = $("terminal-screen");
  const style = getComputedStyle(screen);
  const width = screen.clientWidth - parseFloat(style.paddingLeft) * 2;
  const keyboard = $("terminal-controls").dataset.keyboard === "true";
  const height = keyboard && t.asked ? t.asked.rows * (terminalZoomNow || FIT.font) * FIT.line : screen.clientHeight - parseFloat(style.paddingTop) * 2;
  if (width <= 0 || height <= 0) return t.asked;
  return fitSize(width, height, terminalZoomNow || FIT.font, terminalAdvance());
}

// After a rotation or a zoom change, once things settle: a new size reopens
// the feed with it.
function refitSoon() {
  const t = terminal;
  if (!t || !asksFit(t)) return;
  clearTimeout(t.refit);
  t.refit = setTimeout(() => {
    if (t !== terminal) return;
    const size = measureFit(t);
    t.askedWidth = window.innerWidth;
    if (!size || !newSize(t.asked, size)) return;
    t.asked = size;
    if (t.feed) connectTerminal(t, false);
  }, 400);
}

const terminalClock = (ms) => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });

// How the terminal is, in words, and what may be done about it.
function setLink(link, why = "") {
  terminal.link = link;
  terminal.why = why;
  const old = terminal.at ? `This is the screen from ${terminalClock(terminal.at)}. ` : "";
  const list = () => { terminalDialog.close(); openSessions(); };
  const text = {
    connecting: "Connecting…",
    live: [terminal.access === "control" ? "Live" : "Live · view only", sizeNote(terminal.seen, terminal.asked)].filter(Boolean).join(" · "),
    old: "Not live",
    ended: "Ended",
    off: "Terminal off",
  }[link];
  const status = `${terminal.where} · ${text}`;
  if ($("terminal-status").textContent !== status) $("terminal-status").textContent = status;
  $("terminal-screen").dataset.old = String(link !== "live" && link !== "connecting");
  linkNotice = link === "old" ? [`${old}${why} Trying again on its own.`, [["Try now", () => connectTerminal(terminal, true)]]]
    : link === "ended" ? [`${why} ${old}`, [["Open sessions", list]]]
      : link === "off" ? ["Its launcher does not show terminals: start it with --terminal view or control.", [["Open sessions", list]]]
        : null;
  drawNotice();
  enableTerminal();
}

// The notice under the title: the link's, or else what happened to a message.
let linkNotice = null;
function drawNotice() {
  const [text, actions] = linkNotice || terminal?.notice || ["", []];
  $("terminal-notice").hidden = !text;
  if ($("terminal-notice-text").textContent !== text) $("terminal-notice-text").textContent = text;
  $("terminal-notice-actions").replaceChildren(...actions.map(([label, run]) => {
    const b = button(label, run);
    b.addEventListener("mousedown", (ev) => ev.preventDefault());
    return b;
  }));
  $("terminal-notice-actions").hidden = !actions.length;
}
function tellTerminal(t, text, actions = []) {
  if (t !== terminal) { if (text) flash(`${t.title}: ${text}`, true); return; }
  t.notice = text ? [text, actions] : null;
  drawNotice();
}

// Disabled for the eye and for readers, but the focus and the phone's
// keyboard stay.
function enableTerminal() {
  const on = terminalCanType() && !terminal.job;
  for (const b of $("terminal-controls").querySelectorAll("button")) b.setAttribute("aria-disabled", String(!on));
}

async function connectTerminal(t, reload) {
  clearTimeout(t.retry);
  t.retry = null;
  endFeed(t);
  if (reload && !await loadLaunchers()) {
    if (t === terminal && state.csrf) retryTerminal(t, "koined does not answer.");
    return;
  }
  // Loading may have connected or closed it meanwhile.
  if (t !== terminal || t.feed) return;
  describeTerminal();
  const { at, again } = findSession(state.launchers, t.id, t.name, t.startedAt);
  if (at === "offline") { retryTerminal(t, "Its launcher is offline."); return; }
  if (at === "ended") {
    setLink("ended", again ? "This session ended; another one is open in the same project." : "This session is not open any more.");
    return;
  }
  if (at === "off") { setLink("off"); return; }
  if (!t.asked && asksFit(t)) { t.asked = measureFit(t); t.askedWidth = window.innerWidth; }
  if (!asksFit(t)) t.asked = null;
  const size = t.asked ? `?cols=${t.asked.cols}&rows=${t.asked.rows}` : "";
  const feed = new EventSource(`${terminalUrl(t)}/screen${size}`);
  t.feed = feed;
  t.at ||= 0;
  watchSilence(t);
  feed.addEventListener("screen", (ev) => {
    if (t.feed !== feed) return;
    const s = JSON.parse(ev.data);
    const note = sizeNote(t.seen, t.asked);
    const alternate = t.seen?.alternate;
    t.seen = s;
    t.at = Date.now();
    t.frames++;
    t.tries = 0;
    t.shown = screenText(s.content);
    watchSilence(t);
    if (t !== terminal) return;
    if (t.link !== "live" || sizeNote(s, t.asked) !== note) setLink("live");
    if (alternate !== s.alternate) showTerminalTools();
    drawScreen();
  });
  feed.addEventListener("closed", () => { if (t.feed === feed) lostTerminal(t, "The launcher stopped sending it."); });
  feed.onerror = () => { if (t.feed === feed) lostTerminal(t, "The connection was lost."); };
}

function watchSilence(t) {
  clearTimeout(t.retry);
  t.retry = setTimeout(() => lostTerminal(t, "Nothing arrives from the session."), TERMINAL_SILENCE);
}

function lostTerminal(t, why) {
  endFeed(t);
  if (t === terminal) retryTerminal(t, why);
}

function retryTerminal(t, why) {
  setLink("old", why);
  clearTimeout(t.retry);
  const wait = TERMINAL_RETRY[Math.min(t.tries++, TERMINAL_RETRY.length - 1)];
  t.retry = setTimeout(() => connectTerminal(t, true), wait);
}

// After each reading of the launchers: the session may have ended, or its
// host may have changed what it allows.
function checkTerminal() {
  const t = terminal;
  if (!t || t.link !== "live") return;
  const access = t.access;
  describeTerminal();
  const { at } = findSession(state.launchers, t.id, t.name, t.startedAt);
  if (at !== "open") connectTerminal(t, false);
  // The launcher started, or stopped, fitting sessions (an update, a
  // restart with another --terminal): ask for a size, or stop asking.
  else if (asksFit(t) !== Boolean(t.asked)) connectTerminal(t, false);
  else if (t.access !== access) setLink("live");
}

// Back to the page or to the network: what is on screen may be old, and a
// feed that slept on a phone can look open without being so.
let hiddenAt = 0;
function resumeTerminal() {
  if (!terminal || !state.csrf || terminal.link === "ended" || terminal.link === "off") return;
  terminal.tries = 0;
  if (terminal.at) setLink("old", "Reconnecting.");
  connectTerminal(terminal, true);
}
// A phone that fits its session lets it go while the page is hidden: with
// no feed, koined stops asking and the launcher gives the session back its
// size after 30 s. On return it says so and fits it again.
const FIT_LEASE = 30000;
function pauseFit() {
  const t = terminal;
  if (!t?.asked || !t.feed) return;
  clearTimeout(t.retry);
  endFeed(t);
  t.pausedAt = Date.now();
}
function resumeFit() {
  const t = terminal;
  if (!t?.pausedAt) return false;
  const away = Date.now() - t.pausedAt;
  t.pausedAt = 0;
  if (away > FIT_LEASE && t.seen?.fitted) tellTerminal(t, "The session went back to its own size while this page was hidden. Fitting it to this screen again.");
  t.tries = 0;
  connectTerminal(t, true);
  return true;
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) { hiddenAt = Date.now(); pauseFit(); }
  else if (resumeFit()) { /* reconnected */ }
  else if (Date.now() - hiddenAt > 3000) resumeTerminal();
});
window.addEventListener("pageshow", (ev) => { if (ev.persisted) resumeTerminal(); });
window.addEventListener("online", resumeTerminal);
window.addEventListener("offline", () => { if (terminal && terminal.link !== "ended" && terminal.link !== "off") lostTerminal(terminal, "This device is offline."); });

// ---------- terminal: size and scroll ----------

function terminalZoom() {
  try { return Number(localStorage.getItem(terminalFontKey)) || null; } catch { return null; }
}
function setTerminalZoom(size) {
  try {
    if (size) localStorage.setItem(terminalFontKey, String(size)); else localStorage.removeItem(terminalFontKey);
  } catch { /* it still holds for this page */ }
  terminalZoomNow = size;
  drawScreen();
  refitSoon();
}
let terminalZoomNow = terminalZoom();

// A character's width at 1 px.
function terminalAdvance() {
  const probe = el("span", { text: "0".repeat(100) });
  probe.style.cssText = "position:absolute;visibility:hidden;font-size:100px";
  $("terminal-screen").append(probe);
  // Not getBoundingClientRect: the dialog opens with a zoom.
  const width = probe.offsetWidth / 10000;
  probe.remove();
  return width || 0.6;
}

function terminalFont() {
  if (!terminal?.seen) return FONT.max;
  const screen = $("terminal-screen");
  const pad = parseFloat(getComputedStyle(screen).paddingLeft) * 2;
  return terminalZoomNow || fitFont(screen.clientWidth - pad, terminal.seen.cols, terminalAdvance());
}

// Where the page itself left the scroll: any other place is the reader's.
let ourScroll = "";
const scrollPlace = () => `${$("terminal-screen").scrollLeft} ${$("terminal-screen").scrollTop}`;
function scrollScreen(left, top) {
  $("terminal-screen").scrollTo(left, top);
  ourScroll = scrollPlace();
}
function drawScreen() {
  if (!terminal?.seen) return;
  const screen = $("terminal-screen");
  const { scrollLeft, scrollTop } = screen;
  renderScreen(terminal.seen);
  screen.style.fontSize = `${terminalFont()}px`;
  $("terminal-fit").setAttribute("aria-pressed", String(!terminalZoomNow));
  if (terminal.follow) followCursor();
  else scrollScreen(scrollLeft, scrollTop);
}

const cursorNode = () => $("terminal-screen").querySelector(".term-cursor");
function followCursor() {
  const screen = $("terminal-screen");
  const cursor = cursorNode();
  terminal.follow = true;
  $("terminal-follow").hidden = true;
  if (!cursor) return;
  const box = screen.getBoundingClientRect();
  const c = cursor.getBoundingClientRect();
  const x = c.left - box.left + screen.scrollLeft;
  const y = c.top - box.top + screen.scrollTop;
  scrollScreen(
    scrollFor(screen.scrollLeft, screen.clientWidth, x, x + c.width, c.width * 4),
    scrollFor(screen.scrollTop, screen.clientHeight, y, y + c.height, c.height * 2),
  );
}

// Whoever scrolls away from the cursor stays there until they come back.
$("terminal-screen").addEventListener("scroll", () => {
  if (scrollPlace() === ourScroll) return;
  const cursor = cursorNode()?.getBoundingClientRect();
  if (!cursor || !terminal) return;
  const box = $("terminal-screen").getBoundingClientRect();
  terminal.follow = cursor.left >= box.left && cursor.right <= box.right && cursor.top >= box.top && cursor.bottom <= box.bottom;
  $("terminal-follow").hidden = terminal.follow;
});
$("terminal-follow").addEventListener("click", followCursor);
const zoomBy = (step) => setTerminalZoom(Math.max(FONT.least, Math.min(FONT.most, Math.round(terminalFont()) + step)));
$("terminal-smaller").addEventListener("click", () => zoomBy(-1));
$("terminal-larger").addEventListener("click", () => zoomBy(1));
$("terminal-fit").addEventListener("click", () => setTerminalZoom(null));
new ResizeObserver(() => {
  drawScreen();
  // A rotation changes the width; the keyboard only the height.
  if (terminal?.asked && Math.abs(window.innerWidth - terminal.askedWidth) > 40) refitSoon();
}).observe($("terminal-screen"));

// On phones the terminal takes the space the keyboard leaves.
function fitTerminal() {
  const box = terminalDialog.firstElementChild;
  const vv = window.visualViewport;
  const fits = terminalDialog.open && phoneScreen.matches && vv;
  box.style.height = fits ? `${vv.height}px` : "";
  box.style.top = fits ? `${vv.offsetTop}px` : "";
  $("terminal-controls").dataset.keyboard = String(Boolean(fits && (window.innerHeight - vv.height > 100 || window.innerHeight < 210)));
}
window.visualViewport?.addEventListener("resize", fitTerminal);
window.visualViewport?.addEventListener("scroll", fitTerminal);
phoneScreen.addEventListener("change", fitTerminal);

// ---------- terminal: typing ----------

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// One typing request, with its own id: a copy the browser sends again by
// itself types nothing.
const typeKeys = (t, input) => api("POST", `${terminalUrl(t)}/keys`, { id: requestId(), input });

// Direct typing goes out in order, one request at a time.
function queueTyped(piece) {
  const t = terminal;
  if (!terminalCanType() || t.job) return;
  const last = t.keys.at(-1);
  if (piece.text !== undefined && last?.text !== undefined) last.text += piece.text; else t.keys.push(piece);
  t.follow = true;
  t.sending ??= sendTyped(t).finally(() => { t.sending = null; });
}

async function sendTyped(t) {
  await pause(60);
  while (t.keys.length) {
    const input = takeTyped(t.keys);
    try {
      await typeKeys(t, input);
    } catch (e) {
      // What was behind it would land out of place.
      t.keys = [];
      if (e.status !== 401) tellTerminal(t, `Not typed: ${e.message}`);
      return;
    }
    // Codex joins an Enter less than 150 ms behind the text to it.
    const next = t.keys[0]?.key;
    await pause(next === "enter" || input[0].key === "escape" ? 250 : 40);
  }
}

const shownWithin = (chars) => (chars > 200 ? 15000 : 5000);

// Waits until the session shows what was written, and a little more: a
// client busy with a long text takes an Enter for part of it. False when it
// cannot tell.
async function textShown(t, before, tail, chars) {
  const start = Date.now();
  let since = 0;
  while (Date.now() - start < shownWithin(chars)) {
    await pause(80);
    if (!t.feed) { since = 0; continue; }
    if (!showsText(before, t.shown || "", tail)) since = 0;
    else if (!since) since = Date.now();
    else if (Date.now() - since >= 400) return true;
  }
  return false;
}

// Writes the box's text, once, and with `enter` presses Enter behind it.
async function sendTerminalText(enter) {
  const t = terminal;
  const box = $("terminal-text");
  const text = box.value;
  if (!terminalCanType() || t.job || !cleanText(text)) return;
  if (joinsLines(text, t.client, t.newline)) {
    const client = clientNames.get(t.client) || t.client;
    if (!await ask("Send it as one line?", `${client} would send the message at the first line break, so each one goes as a space. That breaks code and commands of several lines.`, "Send as one line", false)) return;
    if (t !== terminal || !terminalCanType() || t.job) return;
  }
  t.job = true;
  t.follow = true;
  box.readOnly = true;
  tellTerminal(t, "");
  enableTerminal();
  const current = () => t === terminal;
  const release = (keep) => {
    t.job = false;
    if (t.closed) endFeed(t);
    if (keep) terminalDrafts.set(terminalDraftKey(t), text); else terminalDrafts.delete(terminalDraftKey(t));
    if (!current()) return;
    box.readOnly = false;
    box.value = keep ? text : "";
    sizeTerminalText();
    hintTerminal();
    enableTerminal();
  };
  await t.sending;
  const before = t.shown || "";
  const batches = textBatches(text, t.client, t.newline);
  let written = 0;
  try {
    for (const input of batches) {
      await typeKeys(t, input);
      written++;
    }
  } catch (e) {
    release(true);
    // Refused is certain; a lost answer is not.
    const certain = e instanceof ApiError && !written;
    tellTerminal(t, `${certain ? "Not sent" : "It may have been written only in part, or not at all"}: ${e.message}. Your text is still in the box.${certain ? "" : " Look at the session before sending it again."}`);
    return;
  }
  if (!enter) { release(false); return; }
  const back = ["Put the text back in the box", () => {
    if (!current()) return;
    box.value = text;
    sizeTerminalText();
    hintTerminal();
    keepDraft();
    tellTerminal(t, "");
  }];
  const press = ["Press Enter", () => { if (terminalCanType()) { tellTerminal(t, ""); queueTyped({ key: "enter" }); } }];
  if (!await textShown(t, before, textTail(text), cleanText(text).length)) {
    release(false);
    tellTerminal(t, "Written, but the screen does not show it clearly, so Enter was not pressed. If you see your text there, press Enter.", [press, back]);
    return;
  }
  try {
    await typeKeys(t, [{ key: "enter" }]);
    release(false);
  } catch (e) {
    release(false);
    tellTerminal(t, `The text is written, but Enter may not have been pressed: ${e.message}.`, [press]);
  }
}

$("terminal-type").addEventListener("submit", (ev) => { ev.preventDefault(); sendTerminalText(true); });
$("terminal-write").addEventListener("click", () => sendTerminalText(false));

function keepDraft() {
  if (!terminal || terminal.job) return;
  const text = $("terminal-text").value;
  if (text) terminalDrafts.set(terminalDraftKey(terminal), text); else terminalDrafts.delete(terminalDraftKey(terminal));
}

function sizeTerminalText() {
  const box = $("terminal-text");
  box.style.height = "auto";
  box.style.height = `${box.scrollHeight + box.offsetHeight - box.clientHeight}px`;
}

function hintTerminal() {
  const joins = joinsLines($("terminal-text").value, terminal?.client, terminal?.newline);
  $("terminal-hint").dataset.warn = String(joins);
  const text = joins
    ? `Line breaks will go as spaces: ${clientNames.get(terminal.client) || terminal.client} would send the message at the first one.`
    : coarsePointer.matches ? "" : "Enter sends · Shift+Enter adds a line. Or click the screen and type into it.";
  if ($("terminal-hint").textContent !== text) $("terminal-hint").textContent = text;
}
$("terminal-text").addEventListener("input", () => { sizeTerminalText(); hintTerminal(); keepDraft(); });
$("terminal-text").addEventListener("keydown", (ev) => {
  if (ev.key !== "Enter" || ev.isComposing) return;
  if (ev.ctrlKey || ev.metaKey || (!ev.shiftKey && !coarsePointer.matches)) {
    ev.preventDefault();
    $("terminal-type").requestSubmit();
  }
});

const terminalKeys = {
  Enter: "enter", Escape: "escape", Tab: "tab", Backspace: "backspace",
  ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right",
};
$("terminal-screen").addEventListener("keydown", (ev) => {
  // Shift+Tab leaves the screen: from there, Tab goes to the session.
  if (terminal?.access !== "control" || ev.metaKey || ev.altKey || (ev.key === "Tab" && ev.shiftKey)) return;
  let piece = null;
  if (ev.ctrlKey) piece = ev.key.toLowerCase() === "c" && !String(getSelection()) ? { key: "ctrl_c" } : null;
  else if (ev.key === "Enter" && ev.shiftKey) piece = terminal.newline ? { key: "newline" } : null;
  else if (terminal.features.includes("page_keys") && (ev.key === "PageUp" || ev.key === "PageDown")) piece = { key: ev.key === "PageUp" ? "page_up" : "page_down" };
  else if (terminalKeys[ev.key]) piece = { key: terminalKeys[ev.key] };
  else if (ev.key.length === 1) piece = { text: ev.key };
  if (!piece) return;
  ev.preventDefault();
  queueTyped(piece);
});

// Ctrl-C stops the client: the button asks for a second press, and not one
// so close that it is the same tap.
let ctrlCArmed = 0;
let ctrlCTimer = null;
const ctrlCButton = document.querySelector('#terminal-keys [data-key="ctrl_c"]');
function disarmCtrlC() {
  clearTimeout(ctrlCTimer);
  ctrlCArmed = 0;
  delete ctrlCButton.dataset.armed;
  ctrlCButton.textContent = "Ctrl-C";
  ctrlCButton.setAttribute("aria-label", "Control C");
}
function pressCtrlC() {
  const since = Date.now() - ctrlCArmed;
  if (ctrlCArmed && since < 350) return;
  if (ctrlCArmed) { disarmCtrlC(); queueTyped({ key: "ctrl_c" }); return; }
  ctrlCArmed = Date.now();
  ctrlCButton.dataset.armed = "true";
  ctrlCButton.textContent = "Sure?";
  ctrlCButton.setAttribute("aria-label", "Press again to send Control C");
  ctrlCTimer = setTimeout(disarmCtrlC, 3000);
}
for (const b of document.querySelectorAll("#terminal-keys [data-key], #terminal-pages [data-key]")) {
  b.addEventListener("click", () => {
    if (b.getAttribute("aria-disabled") === "true") return;
    if (b === ctrlCButton) { pressCtrlC(); return; }
    disarmCtrlC();
    queueTyped({ key: b.dataset.key });
  });
}
// A key pressed with the finger or the mouse leaves the focus, and the
// phone's keyboard, where they were.
$("terminal-controls").addEventListener("mousedown", (ev) => { if (ev.target.closest("button")) ev.preventDefault(); });

// ---------- terminal: history ----------

// The session's earlier lines, read once and shown still, apart from the
// live screen. They may hold what was on screen, secrets included: they live
// only in this page while the history is open, never in a cache.
const HISTORY = { first: 500, most: 2000 };

async function openHistory(lines = HISTORY.first) {
  const t = terminal;
  if (!t) return;
  t.historyLines = lines;
  $("terminal-history-bar").hidden = false;
  $("terminal-history-more").hidden = true;
  $("terminal-history-status").textContent = "Reading the history…";
  if (!t.history) { $("terminal-screen").hidden = true; $("terminal-history").hidden = false; $("terminal-history").replaceChildren(); }
  try {
    const h = await api("GET", `${terminalUrl(t)}/history?lines=${lines}`);
    if (t !== terminal || !t.historyLines) return;
    const view = $("terminal-history");
    const fromBottom = view.scrollHeight - view.scrollTop;
    t.history = h;
    view.replaceChildren(...historyNodes(h.content));
    view.scrollTop = t.history && lines > HISTORY.first ? view.scrollHeight - fromBottom : view.scrollHeight;
    const more = h.lines >= lines && lines < HISTORY.most && !h.truncated;
    $("terminal-history-more").hidden = !more;
    $("terminal-history-status").textContent = h.alternate
      ? "This client draws on the alternate screen, so the session keeps no history of it."
      : `${h.lines} earlier ${h.lines === 1 ? "line" : "lines"}, as of ${terminalClock(Date.parse(h.at))}${h.truncated ? " (older ones left out)" : ""}. It does not update.`;
  } catch (e) {
    if (t !== terminal || !t.historyLines) return;
    $("terminal-history-status").textContent = `Could not read the history: ${e.message}`;
  }
}

function historyNodes(content) {
  const st = { fg: null, bg: null };
  const nodes = [];
  for (const line of content.replace(/\n$/, "").split("\n")) {
    for (const run of sgrRuns(line, st)) nodes.push(styledSpan(run.text, run.st));
    nodes.push("\n");
  }
  return nodes;
}

// Back to the live screen; the history leaves the page.
function closeHistory(t = terminal) {
  if (!t) return;
  t.history = null;
  t.historyLines = 0;
  $("terminal-history").replaceChildren();
  $("terminal-history").hidden = true;
  $("terminal-history-bar").hidden = true;
  $("terminal-screen").hidden = false;
}

$("terminal-history-open").addEventListener("click", () => { if (terminal?.historyLines) closeHistory(); else openHistory(); });
$("terminal-history-more").addEventListener("click", () => { if (terminal) openHistory(Math.min(HISTORY.most, terminal.historyLines * 2)); });
$("terminal-history-live").addEventListener("click", () => { closeHistory(); drawScreen(); });

// ---------- proposal texts ----------

// Pure: how what an agent wrote is shown before it becomes the operator's
// own words. Nothing is cut or hidden.

// Characters nobody sees, or that reorder what is seen.
const INVISIBLE = /[\p{Cc}\p{Cf}\p{Co}\p{Cn}\p{Zl}\p{Zp}\u00a0\u115f\u1160\u1680\u2000-\u200a\u202f\u205f\u2800\u3000\u3164\uffa0\ufe00-\ufe0f\u{e0100}-\u{e01ef}]/u;
const isInvisible = (c) => c !== "\n" && INVISIBLE.test(c);
const charCode = (c) => `U+${c.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}`;

// `text` as pieces: plain strings, and {code} for each invisible character.
function visiblePieces(text) {
  const out = [];
  for (const c of text) {
    if (isInvisible(c)) out.push({ code: charCode(c) });
    else if (typeof out.at(-1) === "string") out[out.length - 1] += c;
    else out.push(c);
  }
  return out;
}
const invisibleCount = (text) => [...text].filter(isInvisible).length;
const withoutInvisible = (text) => [...text].filter((c) => !isInvisible(c)).join("");

// How to go from the pieces `x` to `y`: [{op: "=" | "-" | "+", text}].
function diffPieces(x, y) {
  let from = 0;
  while (from < x.length && from < y.length && x[from] === y[from]) from++;
  let end = 0;
  while (end < x.length - from && end < y.length - from && x[x.length - 1 - end] === y[y.length - 1 - end]) end++;
  const m = x.slice(from, x.length - end), n = y.slice(from, y.length - end);
  // Longest common run of pieces, from the end.
  const w = n.length + 1;
  const best = new Uint32Array((m.length + 1) * w);
  for (let i = m.length - 1; i >= 0; i--) {
    for (let j = n.length - 1; j >= 0; j--) {
      best[i * w + j] = m[i] === n[j] ? best[(i + 1) * w + j + 1] + 1 : Math.max(best[(i + 1) * w + j], best[i * w + j + 1]);
    }
  }
  const out = [];
  const put = (op, text) => { if (!text) return; if (out.at(-1)?.op === op) out.at(-1).text += text; else out.push({ op, text }); };
  put("=", x.slice(0, from).join(""));
  let i = 0, j = 0;
  while (i < m.length || j < n.length) {
    if (i < m.length && j < n.length && m[i] === n[j]) { put("=", m[i]); i++; j++; }
    else if (j >= n.length || (i < m.length && best[(i + 1) * w + j] >= best[i * w + j + 1])) put("-", m[i++]);
    else put("+", n[j++]);
  }
  put("=", x.slice(x.length - end).join(""));
  return out;
}

const lines = (s) => s.match(/[^\n]*\n|[^\n]+/g) || [];
const words = (s) => s.match(/\s+|\S+/g) || [];

// From text `a` to `b`: "=" and "-" make `a`, "=" and "+" make `b`. By lines,
// and by words in a line that keeps at least half of them; the pieces with
// `whole` are lines replaced whole, each to be shown on its own.
function diffText(a, b) {
  const out = [];
  const steps = diffPieces(lines(a), lines(b));
  for (let k = 0; k < steps.length; k++) {
    const [was, will] = [steps[k], steps[k + 1]];
    if (was.op !== "-" || will?.op !== "+") { out.push(was.op === "=" ? was : { ...was, whole: true }); continue; }
    k++;
    const [x, y] = [lines(was.text), lines(will.text)];
    const inside = x.length === y.length ? x.map((line, i) => diffPieces(words(line), words(y[i]))) : [];
    const kept = (d, line) => d.filter((s) => s.op === "=").reduce((n, s) => n + s.text.trim().length, 0) * 2 >= line.trim().length;
    if (inside.length && inside.every((d, i) => kept(d, x[i]) && kept(d, y[i]))) out.push(...inside.flat());
    else out.push({ ...was, whole: true }, { ...will, whole: true });
  }
  return out;
}

const sizeChange = (a, b) => (a ? `${a.length} → ${b.length} characters` : `${b.length} characters`);

// ---------- proposals and roles ----------

// What agents propose about roles and groups. They only ask: nothing changes
// until it is approved here.

const MAX_ROLE = 1000;
// What the operator is changing before approving: { id, items: [{ keep, change }] }.
let proposalEdit = null;
let proposalsLoad = 0;

async function loadProposals() {
  const request = ++proposalsLoad;
  try {
    const all = await api("GET", "/api/v1/admin/proposals");
    if (request !== proposalsLoad) return;
    state.proposals = all;
  } catch (e) {
    if (request !== proposalsLoad) return;
    if (e.status !== 401 && e.status !== 404) flash(`Could not load the proposals: ${e.message}`, true);
    return;
  }
  countGroupsBadge();
  if (proposalEdit && !state.proposals.open.some((p) => p.id === proposalEdit.id)) proposalEdit = null;
  renderProposals();
  if ($("chat-info-dialog").open) renderChatInfo();
}

const shownText = (text) => visiblePieces(text).map((p) => (typeof p === "string" ? p
  : el("span", { class: "invisible-char", title: "A character that is not seen", text: p.code })));

function textDiff(was, will) {
  if (!will) return el("div", { class: "proposal-text" }, was ? el("del", {}, shownText(was)) : "(empty)");
  if (!was) return el("div", { class: "proposal-text" }, el("ins", {}, shownText(will)));
  return el("div", { class: "proposal-text" }, diffText(was, will).map(({ op, text, whole }) =>
    el({ "=": "span", "-": "del", "+": "ins" }[op], { class: whole ? "block" : "" }, shownText(text))));
}

const proposalNamespace = (p) => p.agent.split(":")[0];
const agentTag = (ns, id) => { const name = agentName(ns, id); return name === id ? id : `${name} (${id})`; };

function changeTitle(ns, c) {
  const group = c.group && groupIdShown(`${ns}:${c.group}`) !== `${ns}:${c.group}` ? groupIdShown(`${ns}:${c.group}`) : c.group;
  return {
    set_role: () => (c.role ? `Role of ${agentTag(ns, c.agent)}` : `Remove the role of ${agentTag(ns, c.agent)}`),
    describe_group: () => `Description of the group ${group}`,
    create_group: () => `New group ${c.group}`,
    rename_group: () => `Name shown for the group ${c.group}`,
    add_members: () => `Add to the group ${group}`,
    remove_members: () => `Take out of the group ${group}`,
    delete_group: () => `Delete the group ${group}`,
    add_norm: () => `New norm for the group ${group}`,
    reword_norm: () => `Reword a norm of the group ${group}`,
    remove_norm: () => `Delete a norm of the group ${group}`,
  }[c.kind]?.() || c.kind;
}

// The field of a change that is a text, and the same field of what it
// replaces.
const changeText = { set_role: "role", describe_group: "description", create_group: "description", rename_group: "shown_name", add_norm: "text", reword_norm: "text" };
// What a change replaces, as it is now or was when it was proposed.
const textThere = (kind, at) => (at && at[kind.endsWith("_norm") ? "norm" : changeText[kind]]) || "";
const memberList = (ns, ids) => (ids.length ? ids.map((m) => agentTag(ns, m)).join(", ") : "nobody");
const factLine = (label, text) => el("p", { class: "text-sm wrap-anywhere" }, el("span", { class: "text-muted-foreground", text: `${label}: ` }), text);

// A change as proposed, next to what is there now.
function changeView(ns, item) {
  const field = changeText[item.kind];
  const now = item.now || item.before || {};
  const parts = [];
  if (item.now?.problem) parts.push(el("p", { class: "proposal-warn", text: `It cannot be applied: ${item.now.problem}.` }));
  if (field) {
    const was = textThere(item.kind, now);
    const will = item[field] || "";
    if (item.out_of_date && !item.now?.problem && textThere(item.kind, item.before) !== was) {
      parts.push(el("p", { class: "proposal-warn", text: "It was edited after this was proposed. Below, the text there now against the proposed one." }));
    }
    if (will || was) parts.push(textDiff(was, will), el("p", { class: "text-muted-foreground text-xs tabular-nums", text: sizeChange(was, will) }));
    const hidden = invisibleCount(will);
    if (hidden) parts.push(el("p", { class: "proposal-warn", text: `${plural(hidden, "character")} that cannot be seen, marked with their code.` }));
  }
  if (item.kind === "remove_norm") parts.push(textDiff(textThere(item.kind, now), ""));
  if (item.norms) {
    // To see at a glance one that says the same.
    const others = item.norms.filter((n) => n.id !== item.norm);
    if (others.length) {
      parts.push(el("div", { class: "grid gap-1 text-xs" },
        el("p", { class: "text-muted-foreground", text: `The group's other norms now${state.norms ? ` · ${item.norms.length} of ${state.norms.max_norms}` : ""}` }),
        el("ul", { class: "norm-others" }, others.map((n) => el("li", {}, shownText(n.text))))));
    }
  }
  if (item.kind === "create_group") parts.push(factLine("Members", memberList(ns, item.members || [])));
  if (item.kind === "add_members" || item.kind === "remove_members") {
    parts.push(factLine(item.kind === "add_members" ? "New members" : "Members that leave", memberList(ns, item.members)));
  }
  if (item.kind === "delete_group") {
    parts.push(
      el("p", { class: "text-destructive text-sm font-medium", text: "This cannot be undone. Its messages and tasks stay, but the tasks are left without a group." }),
      factLine("Members", memberList(ns, now.members || [])),
      now.coordinator ? factLine("Coordinator", agentTag(ns, now.coordinator)) : null,
      now.substitute ? factLine("Substitute", agentTag(ns, now.substitute)) : null,
      factLine("Open tasks", (now.open_tasks || []).map((t) => t.title).join(", ") || "none"),
      now.description ? el("div", { class: "proposal-text" }, shownText(now.description)) : null);
  }
  return parts.filter(Boolean);
}

// The same change with its texts and members open to correction.
function changeEditor(p, item, i) {
  const ns = proposalNamespace(p);
  const edit = proposalEdit.items[i];
  const field = changeText[item.kind];
  const inputs = [];
  if (field) {
    const id = `proposal-${p.id}-${i}`;
    const count = el("span", { class: "tabular-nums" });
    const warn = el("div", {});
    const box = field === "shown_name"
      ? el("input", { id, class: "input", maxlength: "48", value: edit.change[field] || "" })
      : el("textarea", { id, class: `textarea ${item.norms ? "min-h-16" : "min-h-32"}` });
    box.value = edit.change[field] || "";
    const update = () => {
      edit.change[field] = box.value;
      count.textContent = item.norms && state.norms ? `${box.value.trim().length} of ${state.norms.max_length} characters` : sizeChange(textThere(item.kind, item.now), box.value);
      invisibleNote(warn, box, update);
    };
    box.addEventListener("input", update);
    update();
    inputs.push(el("label", { class: "label", for: id, text: "What will be there" }), box,
      el("p", { class: "text-muted-foreground text-xs" }, count), warn);
  }
  if (edit.change.members) {
    inputs.push(el("div", { class: "flex flex-wrap gap-x-4 gap-y-2" }, item.members.map((m) => {
      const check = el("input", { type: "checkbox", class: "input", onchange: (ev) => {
        edit.change.members = item.members.filter((x) => (x === m ? ev.target.checked : edit.change.members.includes(x)));
      } });
      check.checked = edit.change.members.includes(m);
      return el("label", { class: "flex items-center gap-2 text-sm" }, check, agentTag(ns, m));
    })));
  }
  const keep = el("input", { type: "checkbox", class: "input", onchange: (ev) => { edit.keep = ev.target.checked; body.hidden = !edit.keep; } });
  keep.checked = edit.keep;
  const body = el("div", { class: "grid gap-2", hidden: !edit.keep }, inputs);
  return [p.items.length > 1 ? el("label", { class: "flex items-center gap-2 text-sm font-medium" }, keep, "Include this change") : null, body];
}

// Says a box has characters nobody sees, and offers to take them out.
function invisibleNote(place, box, after) {
  const n = invisibleCount(box.value);
  place.replaceChildren(...(n ? [el("p", { class: "proposal-warn flex flex-wrap items-center gap-2" },
    `${plural(n, "character")} that cannot be seen: ${[...new Set([...box.value].filter(isInvisible).map(charCode))].join(", ")}.`,
    button("Take out", () => { box.value = withoutInvisible(box.value); after(); box.focus(); }))] : []));
}

function proposalCard(p) {
  const ns = proposalNamespace(p);
  const who = agentTag(ns, p.agent.slice(ns.length + 1));
  const editing = proposalEdit?.id === p.id;
  const deletes = p.items[0].kind === "delete_group";
  const blocked = p.items.some((i) => i.now?.problem);
  const act = editing
    ? [button("Cancel", () => { proposalEdit = null; renderProposals(p.id); }), button("Approve my version", () => approveProposal(p), "primary")]
    : [
      button("Reject", () => rejectProposal(p)),
      deletes ? null : button("Edit", () => editProposal(p)),
      p.out_of_date ? null : button(deletes ? "Delete group" : "Approve", () => approveProposal(p), deletes ? "destructive" : "primary"),
    ];
  return el("article", { class: "proposal", "data-proposal": p.id, "aria-label": `Proposal of ${who}` },
    el("header", { class: "grid gap-2" },
      el("div", { class: "flex flex-wrap items-center gap-2" },
        el("strong", { text: who }), el("span", { class: "text-muted-foreground text-xs", text: `${fmtTime(p.created_at)} · waits until ${fmtTime(p.expires_at)}` }),
        p.out_of_date ? el("span", { class: "flag", "data-tone": "danger", text: "Out of date" }) : null),
      el("p", { class: "proposal-reason" }, shownText(p.reason)),
      p.items.some((i) => i.others) ? el("p", { class: "proposal-warn", text: `It is not only about ${who}: check what concerns others.` }) : null,
      p.out_of_date && !editing ? el("p", { class: "proposal-warn", text: deletes || blocked ? "What it changes is not there as it was. Reject it, or edit it if something is left to approve." : "Something changed since it was proposed. Edit it against what is there now, or reject it." }) : null),
    p.items.map((item, i) => el("section", { class: "proposal-item", "data-danger": item.kind === "delete_group" ? "true" : undefined },
      el("h3", { class: "flex flex-wrap items-center gap-2 text-sm font-semibold" }, changeTitle(ns, item),
        item.others ? el("span", { class: "flag", text: item.kind === "set_role" ? "Another agent" : item.kind === "create_group" ? "Other agents" : "Not in this group" }) : null),
      changeView(ns, item),
      editing ? changeEditor(p, item, i) : null)),
    el("footer", { class: "flex flex-wrap justify-end gap-2" }, act));
}

function decidedItem(p) {
  const ns = proposalNamespace(p);
  const changes = p.edited || p.items;
  return el("li", { class: "bg-background rounded-lg border px-3 py-2 text-sm" },
    el("div", { class: "flex flex-wrap items-center gap-2" },
      badge(p.state === "approved" ? (p.edited ? "Approved with changes" : "Approved") : "Rejected", p.state === "approved" ? "secondary" : "outline"),
      el("span", { text: changes.map((c) => changeTitle(ns, c)).join(" · ") })),
    el("p", { class: "text-muted-foreground text-xs", text: `${agentTag(ns, p.agent.slice(ns.length + 1))} · ${p.decided_by}, ${fmtTime(p.decided_at)}${p.note ? ` · “${p.note}”` : ""}` }));
}

// Draws the proposals; the focus goes to `focusId`'s, or stays.
function renderProposals(focusId) {
  const { open, decided } = state.proposals || { open: [], decided: [] };
  // Writing in one: drawing it again would take the box away.
  const busy = proposalEdit && $("proposals-open").contains(document.activeElement) && document.activeElement.matches("textarea, input");
  if (busy && !focusId) {
    const p = open.find((x) => x.id === proposalEdit.id);
    if (p && p.version === proposalEdit.version) return;
  }
  $("proposals").hidden = !open.length && !decided.length;
  $("proposals-heading").textContent = open.length ? `Proposals · ${open.length}` : "Proposals";
  $("proposals-open").replaceChildren(...open.map(proposalCard));
  $("proposals-decided").hidden = !decided.length;
  $("proposals-decided-list").replaceChildren(...decided.map(decidedItem));
  if (proposalEdit) proposalEdit.version = open.find((x) => x.id === proposalEdit.id)?.version;
  if (focusId) (document.querySelector(`[data-proposal="${focusId}"] :is(textarea, input, button)`) || $("proposals-heading")).focus();
}

function editProposal(p) {
  proposalEdit = {
    id: p.id, version: p.version,
    items: p.items.map((i) => {
      const { before, now, others, out_of_date, ...change } = i;
      return { keep: !now?.problem, change: { ...change, ...(change.members ? { members: [...change.members] } : {}) } };
    }),
  };
  renderProposals(p.id);
}

async function decideProposal(p, path, body, done) {
  try {
    await api("POST", `/api/v1/admin/proposals/${encodeURIComponent(p.id)}/${path}`, body);
  } catch (e) {
    if (e.status !== 401) flash(`Not done: ${e.message}`, true);
    // Out of date or already decided: show how it stands.
    if (e.status === 409 || e.status === 404) await loadProposals();
    return;
  }
  proposalEdit = null;
  flash(done);
  await Promise.all([loadProposals(), loadGroups()]);
  $("proposals-heading").focus();
}

async function approveProposal(p) {
  const body = { version: p.version };
  if (proposalEdit?.id === p.id) {
    body.changes = proposalEdit.items.filter((i) => i.keep).map((i) => i.change);
    if (!body.changes.length) { flash("Nothing is left to approve: reject it instead.", true); return; }
  } else if (p.items[0].kind === "delete_group"
    && !await ask(`${changeTitle(proposalNamespace(p), p.items[0])}?`, "Its members stop being a group and its tasks are left without one. This cannot be undone.", "Delete group")) return;
  await decideProposal(p, "approve", body, "Approved: it applies now.");
}

async function rejectProposal(p) {
  const reason = await askNote("Reject the proposal", "The agent reads your reason, and does not propose the same again. You can leave it empty.", "Reject", false);
  if (reason === null) return;
  await decideProposal(p, "reject", { reason }, "Rejected: nothing changed.");
}

// ----- norms -----

// A group's short rules. What is written here becomes the operator's
// instructions for its members, so it always shows whole.

const normsOf = (g) => state.norms?.groups.find((x) => x.group === g.id)?.norms || [];
const normSame = (a, b) => { const k = (t) => t.toLowerCase().replace(/[^\p{L}\p{N}]/gu, ""); return a === b || (k(a) !== "" && k(a) === k(b)); };
const normFits = (text) => Boolean(text) && text.length <= state.norms.max_length && !/[\n\t]/.test(text) && !invisibleCount(text);
let normsLoad = 0;

async function loadNorms() {
  const request = ++normsLoad;
  try {
    const all = await api("GET", "/api/v1/admin/norms");
    if (request !== normsLoad) return;
    state.norms = all;
  } catch (e) {
    if (request !== normsLoad) return;
    if (e.status !== 404) { if (e.status !== 401) flash(`Could not load the norms: ${e.message}`, true); return; }
    state.norms = null;
  }
  countGroupsBadge();
  renderNormReview();
  for (const box of document.querySelectorAll("[data-norms]")) {
    const g = state.groups.find((x) => x.id === box.dataset.norms);
    if (g) box.replaceChildren(...normRows(g));
  }
  if (state.groupsLoaded && !document.querySelector("#groups-list [data-norms]")) renderGroups();
}

// What waits in Groups: each proposal, and one for all the old norms.
function countGroupsBadge() {
  const waiting = (state.proposals?.open.length || 0) + (state.norms?.review.length ? 1 : 0);
  $("nav-proposals-badge").textContent = waiting;
  $("nav-proposals-badge").hidden = waiting === 0;
}

function normRow(g, n) {
  const by = n.from_agent ? `${agentTag(...n.from_agent.split(":"))} wrote it · ` : "";
  return el("li", {}, el("button", {
    type: "button", class: "norm-row", "aria-haspopup": "menu", "aria-expanded": "false",
    onclick: (ev) => openMenu(ev.currentTarget, "Norm actions", [
      { label: "Edit", run: () => openNorm({ group: g, norm: n }) },
      { label: "Still true", run: () => keepNorms([n]) },
      { label: "Delete", run: () => deleteNorm(g, n), danger: true },
    ]),
  },
  el("span", { class: "norm-text" }, shownText(n.text)),
  el("span", { class: "text-muted-foreground text-xs", text: `${by}confirmed ${fmtDurationShort(Date.now() - Date.parse(n.confirmed_at))} ago` })));
}

function normRows(g) {
  const norms = normsOf(g);
  const old = g.members.filter((id) => { const c = state.cards.get(`${g.namespace}:${id}`); return c && !c.norms; });
  return [
    norms.length ? el("ul", { class: "grid gap-1" }, norms.map((n) => normRow(g, n)))
      : el("p", { class: "text-muted-foreground text-sm", text: "None yet. A norm is a short rule its members follow, like “Ask before a deploy”." }),
    norms.length && old.length ? el("p", { class: "text-destructive text-xs", text: `Their bridge does not give them norms yet (update koine): ${old.map((id) => agentName(g.namespace, id)).join(", ")}.` }) : null,
    el("div", { class: "flex flex-wrap items-center gap-2" }, button("Add norm", () => openNorm({ group: g })),
      el("span", { class: "text-muted-foreground text-xs tabular-nums", text: `${norms.length} of ${state.norms.max_norms}` })),
  ].filter(Boolean);
}

const normSection = (g, title) => [el("h3", { class: title, text: "Norms" }), el("div", { class: "grid gap-2", "data-norms": g.id }, normRows(g))];

// The norms nobody confirmed for a while: read, then kept all at once.
function renderNormReview() {
  const ids = new Set(state.norms?.review || []);
  const groups = state.groups.map((g) => [g, normsOf(g).filter((n) => ids.has(n.id))]).filter(([, list]) => list.length);
  const all = groups.flatMap(([, list]) => list);
  $("norm-review").hidden = !all.length;
  $("norm-review").replaceChildren(...(all.length ? [
    el("h2", { id: "norm-review-heading", class: "text-base font-semibold", text: `Norms to confirm · ${all.length}` }),
    el("p", { class: "text-muted-foreground text-sm", text: `Nobody has confirmed them for ${state.norms.stale_days} days. Tap one to change or delete it, then keep the rest.` }),
    ...groups.map(([g, list]) => el("section", { class: "grid gap-1" },
      el("h3", { class: "text-sm font-semibold", text: groupLabel(g) }), el("ul", { class: "grid gap-1" }, list.map((n) => normRow(g, n))))),
    el("div", { class: "flex justify-end" }, button(all.length === 1 ? "Keep it" : `Keep all ${all.length}`, () => keepNorms(all), "primary")),
  ] : []));
}

async function normCall(method, path, body, done, undo) {
  try {
    const r = await api(method, `/api/v1/admin/norms${path}`, body);
    if (done) flash(done, false, undo && (() => undo(r)));
    await loadNorms();
    return true;
  } catch (e) {
    if (e.status !== 401) flash(`Not done: ${e.message}`, true);
    loadNorms();
    return false;
  }
}

const normBody = (g, n) => ({ group: g.id, text: n.text, source: n.source || undefined, from_agent: n.from_agent || undefined });

function keepNorms(list) {
  return normCall("POST", "/confirm", { norms: list.map((n) => ({ id: n.id, text: n.text })) }, list.length === 1 ? "Kept." : `${list.length} norms kept.`);
}

function deleteNorm(g, n) {
  return normCall("DELETE", `/${encodeURIComponent(n.id)}`, undefined, "Norm deleted.",
    () => normCall("POST", "", normBody(g, n), "The norm is back."));
}

// Adds it, in the place of `old` if given.
function addNorm(g, n, old) {
  return normCall("POST", "", { ...normBody(g, n), replaces: old?.id }, `Saved as a norm of ${groupShown(g)}.`, (saved) => (old
    ? normCall("POST", "", { ...normBody(g, old), replaces: saved.id }, "Undone.")
    : normCall("DELETE", `/${encodeURIComponent(saved.id)}`, undefined, "Undone.")));
}

// The groups a message could give a norm to.
function normGroups(m) {
  if (!state.norms) return [];
  const [namespace, id] = m.peer.split(":");
  if (m.group) return state.groups.filter((g) => g.namespace === namespace && g.name === m.group);
  return groupsOf(namespace, id);
}

// One tap when there is nothing to decide: words of the operator's own that
// fit, for the only group there is, with room. Else the form.
function saveAsNorm(m) {
  const groups = normGroups(m);
  const mine = m.direction === "sent";
  const text = m.text.trim();
  const from = { source: m.id, from_agent: mine ? null : `${m.peer.split(":")[0]}:${authorId(m)}` };
  const [g] = groups;
  if (mine && groups.length === 1 && normFits(text) && normsOf(g).length < state.norms.max_norms && !normsOf(g).some((n) => normSame(n.text, text))) {
    addNorm(g, { text, ...from });
    return;
  }
  openNorm({ groups, text: text.replace(/\s+/g, " "), from });
}

// The form: { group | groups, norm?, text?, from? }.
let normForm = null;

function openNorm({ group, groups = [group], norm = null, text = norm?.text || "", from = {} }) {
  normForm = { groups, norm, from, was: norm ? norm.text : text };
  $("norm-heading").textContent = norm ? "Edit norm" : "New norm";
  $("norm-from").textContent = from.from_agent ? `${agentTag(...from.from_agent.split(":"))} wrote this. Saved, it becomes your instruction to the group.` : "";
  $("norm-group").replaceChildren(...groups.map((g) => el("option", { value: g.id, text: groupLabel(g) })));
  $("norm-group-row").hidden = groups.length < 2;
  $("norm-text").value = text;
  $("norm-error").textContent = "";
  normChoice();
  $("norm-dialog").showModal();
  $("norm-text").focus();
}

const normTarget = () => normForm.groups.find((g) => g.id === $("norm-group").value);

// Which one leaves, if the chosen group is full.
function normChoice() {
  const list = normsOf(normTarget());
  const full = !normForm.norm && list.length >= state.norms.max_norms;
  $("norm-replace").hidden = !full;
  $("norm-replace-list").replaceChildren(...(full ? list.map((n) => el("label", { class: "flex items-start gap-2 text-sm" },
    el("input", { type: "radio", name: "replaces", value: n.id, required: true, class: "input mt-0.5" }), el("span", { class: "wrap-anywhere" }, shownText(n.text)))) : []));
  countNorm();
}

function countNorm() {
  const size = $("norm-text").value.trim().length;
  $("norm-count").textContent = `${size} of ${state.norms.max_length} characters`;
  $("norm-count").classList.toggle("text-destructive", size > state.norms.max_length);
  $("norm-tip").textContent = size > state.norms.max_length ? "Shorten it: one rule, as an order." : "";
  invisibleNote($("norm-invisible"), $("norm-text"), countNorm);
}

$("norm-text").addEventListener("input", countNorm);
$("norm-text").addEventListener("keydown", (ev) => { if (ev.key === "Enter") { ev.preventDefault(); $("norm-form").requestSubmit(); } });
$("norm-group").addEventListener("change", normChoice);
$("norm-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const g = normTarget();
  const { norm, from, was } = normForm;
  const text = $("norm-text").value.trim().replace(/\s*\n\s*/g, " ");
  const error = !text ? "Write the norm." : text.length > state.norms.max_length ? `At most ${state.norms.max_length} characters.`
    : normsOf(g).some((n) => n.id !== norm?.id && normSame(n.text, text)) ? "The group already has this norm." : "";
  $("norm-error").textContent = error;
  if (error) { $("norm-text").focus(); return; }
  $("norm-save").disabled = true;
  const old = $("norm-replace").hidden ? null : normsOf(g).find((n) => n.id === new FormData(ev.target).get("replaces"));
  let ok = true;
  if (norm && text !== norm.text) {
    ok = await normCall("PUT", `/${encodeURIComponent(norm.id)}`, { text }, "Norm changed.",
      () => normCall("PUT", `/${encodeURIComponent(norm.id)}`, { text: norm.text }, "Undone."));
  } else if (norm) {
    ok = await keepNorms([norm]);
  } else {
    // Rewritten, the words are the operator's.
    ok = await addNorm(g, { text, source: from.source, from_agent: text === was ? from.from_agent : null }, old);
  }
  $("norm-save").disabled = false;
  if (ok) $("norm-dialog").close();
});

// ----- roles -----

const roleOf = (id) => state.proposals?.roles.find((r) => r.agent === id);
const roleChanged = (r) => (r ? `Last changed ${fmtTime(r.updated_at)} by ${r.updated_by}` : "It has no role yet");
let roleAgent = null;

function countRole() {
  const n = $("role-text").value.trim().length;
  $("role-count").textContent = `${n} of ${MAX_ROLE} characters`;
  $("role-count").classList.toggle("text-destructive", n > MAX_ROLE);
  $("role-save").disabled = n > MAX_ROLE;
  invisibleNote($("role-invisible"), $("role-text"), countRole);
}

function openRole(id, line = "") {
  const role = roleOf(id);
  roleAgent = id;
  $("role-heading").textContent = `Role of ${agentName(...id.split(":"))}`;
  $("role-text").value = role?.role || "";
  // A line suggested from its confirmations: once, and to be read.
  const has = line && $("role-text").value.includes(line);
  if (line && !has) $("role-text").value = `${$("role-text").value.trimEnd()}\n${line}`.trimStart();
  $("role-tip").textContent = !line ? "" : has ? "Its role already says this. If it keeps asking, say it in another way instead of adding more."
    : "The last line is new. If another one says something similar, replace it instead of keeping both.";
  $("role-changed").textContent = roleChanged(role);
  $("role-error").textContent = "";
  $("role-notify").checked = true;
  countRole();
  $("role-dialog").showModal();
  $("role-text").focus();
}
$("role-text").addEventListener("input", countRole);
$("role-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  $("role-save").disabled = true;
  $("role-error").textContent = "";
  try {
    await api("PUT", `/api/v1/admin/agents/${encodeURIComponent(roleAgent)}/role`, { role: $("role-text").value, notify: $("role-notify").checked });
    $("role-dialog").close();
    flash("Role saved.");
    await loadProposals();
  } catch (e) {
    if (e.status !== 401) $("role-error").textContent = e.message;
  } finally {
    $("role-save").disabled = false;
  }
});

// ---------- confirmations ----------

// Every request an agent made to confirm something, with the whole command:
// to find the one that keeps coming back, read it, and hand it to an agent
// to make it stop asking. Nothing here changes a client's permissions.

// ----- rules: what the screen says, apart from the page -----

const MAX_COMMAND = 500; // koine_protocol::confirmation::MAX_COMMAND
const HIDDEN_MARK = "[hidden]";

// Why it asked, in one sentence true for that command: what the client
// said, then what koine saw in the command, then what is left.
function whyItAsked(c) {
  const client = clientNames.get(c.client) || c.client || "Its client";
  const forms = c.shape?.forms || [];
  const said = {
    ask_rule: `A rule of ${client} says to ask for this.`,
    outside_sandbox: "It asked to run outside the sandbox.",
    network: "It needs to reach the network.",
  }[c.why];
  if (said) return said;
  const seen = [
    ["chained", "These are several commands in one line; your rules look at one at a time."],
    ["several_lines", "It is several lines; your rules look at one line at a time."],
    ["embedded_text", "It writes text into the command (<<); a rule for the command alone does not cover it."],
    ["piped", "One command passes its output to another (|); your rules look at one at a time."],
    ["substitution", "It runs a command inside the command ($(…)); a rule cannot tell what that will run."],
    ["redirected", "It reads from or writes to a file (<, >); a rule for the command alone does not cover it."],
    ["braces", "It groups commands with ( ) or { }; your rules look at one at a time."],
    ["env_prefix", "It sets variables before the command; a rule for the command alone does not cover it."],
    ["variable", "It uses a $VARIABLE; a rule cannot tell what it will hold."],
    ["program_path", "It calls the program by its path; a rule for the program's name does not cover it."],
    ["open_quote", "A quote is not closed, so nobody can tell what it would run."],
  ].find(([form]) => forms.includes(form));
  if (seen) return seen[1];
  return {
    no_rule: `No rule of ${client} allows this command.`,
    broken_by_form: `A rule of ${client} would allow it, but not written this way.`,
    client_settings: `The settings of ${client} make it ask; koine does not know which one.`,
  }[c.why] || unknownWhy(c);
}

// Bridges older than the reasons send none.
function unknownWhy(c) {
  const version = (state.cards.get(c.agent)?.version || "").match(/\d+\.\d+\.\d+/)?.[0];
  const said = `Its koine${version ? ` (${version})` : ""} is older and does not say why.`;
  return c.client === "antigravity" ? `${said} Antigravity with no permission mode set asks for every command.` : said;
}

const secondsBetween = (a, b) => Math.max(0, Math.round((Date.parse(b) - Date.parse(a)) / 1000));
const fmtWait = (secs) => (secs < 60 ? `${secs} s` : secs < 3600 ? `${Math.round(secs / 60)} min` : `${Math.round(secs / 360) / 10} h`);

// How it ended, in plain words.
function howItEnded(c) {
  const client = clientNames.get(c.client) || c.client || "Its client";
  const took = c.ended_at ? ` in ${fmtWait(secondsBetween(c.at, c.ended_at))}` : "";
  const said = c.reason ? `: “${c.reason}”` : "";
  return {
    approved: c.decided_by === "rule" ? "Approved at once: you always approve this command" : c.decided_by?.startsWith("rule:") ? `Approved at once: you always approve “${c.decided_by.slice(5)} …”` : `You approved it${took}${said}`,
    denied: `You denied it${took}${said}`,
    expired: c.not_run ? "Nobody answered, so it did not run" : "Nobody answered",
    waiting: state.approvals.some((r) => r.id === c.id) ? "It is waiting for you"
      : `No request is open for it now: koined restarted or its bridge went away before an answer${c.expires_at ? `. It ends at ${clock(c.expires_at)}` : ""}`,
    in_client: c.left === "by_choice" ? `${client} decided, as you chose` : `It did not go through you: ${client} decided`,
  }[c.outcome] || "How it ended is not known";
}

// One row per command of each agent: every time it asked for exactly the
// same in the period, wherever it came, counted on the newest.
function rowsOf(list) {
  const rows = new Map();
  for (const c of list) {
    const key = c.command ? `${c.agent}\u0000${c.tool}\u0000${c.command}` : c.id;
    const row = rows.get(key);
    if (row) row.times.push(c);
    else rows.set(key, { first: c, times: [c] });
  }
  for (const row of rows.values()) {
    row.times.sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
    row.first = row.times[0];
  }
  return [...rows.values()];
}

// The rows koined counted, with the unanswered ones older than the period.
function mergeRows(rows, extra) {
  const out = rows.map((r) => ({ first: r.first, times: [...r.times] }));
  const keyOf = (c) => (c.command ? `${c.agent}\u0000${c.tool}\u0000${c.command}` : c.id);
  const byKey = new Map(out.map((r) => [keyOf(r.first), r]));
  for (const c of extra) {
    const row = byKey.get(keyOf(c));
    if (row) row.times.push(c);
    else out.push({ first: c, times: [c] });
  }
  return out;
}

// Newest first, or the most repeated first (then the newest).
// What still waits for an answer goes first, whatever the order.
function sortRows(rows, order, waitingFirst = true) {
  const newest = (a, b) => Date.parse(b.first.at) - Date.parse(a.first.at);
  const waiting = (r) => (waitingFirst && r.first.outcome === "waiting" ? 0 : 1);
  const by = order === "repeated" ? (a, b) => b.times.length - a.times.length || newest(a, b) : newest;
  return [...rows].sort((a, b) => waiting(a) - waiting(b) || by(a, b));
}

const sameDay = (a, b) => new Date(a).toDateString() === new Date(b).toDateString();
const clock = (iso) => new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
const whenShort = (iso, now = Date.now()) => dayAndTime(iso, now);

// When, said short: "23:20", "yesterday 19:00", "28 Dec 19:00".
function dayAndTime(iso, now = Date.now()) {
  if (sameDay(iso, now)) return clock(iso);
  if (sameDay(iso, now - 86400000)) return `yesterday ${clock(iso)}`;
  return `${new Date(iso).toLocaleDateString([], { day: "numeric", month: "short" })} ${clock(iso)}`;
}

// "6 times today, last at 23:20", "6 times since yesterday 19:00, last at …".
function timesText(times, now = Date.now()) {
  const oldest = times.at(-1).at;
  return `${times.length} times ${sameDay(oldest, now) ? "today" : `since ${dayAndTime(oldest, now)}`}, last at ${dayAndTime(times[0].at, now)}`;
}

// What a copy of the command leaves out, said plainly. Records from before
// whole commands were kept say it by their length or their count of lines.
function commandMarks(c) {
  const command = c.command || "";
  const counted = / \[\+\d+ lines? of text\]/.test(command);
  const cut = c.cut || counted || (c.cut === undefined && [...command].length >= MAX_COMMAND);
  return [
    command.includes(HIDDEN_MARK) && `Parts shown as ${HIDDEN_MARK} looked like secrets and were not kept.`,
    cut && (counted ? "The text given inside it (<<) was not kept: it came from a bridge that keeps only the first line."
      : "Not whole: only its beginning was kept."),
  ].filter(Boolean);
}

// The newest time someone was asked to fix any of these.
const askedOf = (row) => row.times.map((t) => t.asked).filter(Boolean).sort((a, b) => Date.parse(b.at) - Date.parse(a.at))[0] || null;

// The message that asks an agent to fix one request or several.
function fixMessage(rows, now = Date.now()) {
  const one = rows.length === 1;
  // Several go with the file: one line each here, the detail there.
  if (!one) {
    const lines = rows.map(({ first: c, times }, i) => {
      const line = (c.command || c.tool).replace(/\s+/g, " ");
      return `${i + 1}. ${line.length > 160 ? `${line.slice(0, 159)}…` : line} (${agentLabel(c.agent)}, ${times.length === 1 ? "once" : `${times.length} times`})`;
    });
    return [`These ${rows.length} requests to confirm keep coming to me:`, "", ...lines, "",
      "The attached file has each one whole: who asked, where, when and why.", "",
      "Find a way of doing these that does not ask each time: another way of writing it, a fixed script, or a rule. If it takes a rule, give me the exact line and what it allows; do not add it yourself."].join("\n");
  }
  const parts = [one ? "This request to confirm keeps coming to me:" : `These ${rows.length} requests to confirm keep coming to me:`, ""];
  rows.forEach(({ first: c, times }, i) => {
    if (!one) parts.push(`${i + 1}.`);
    parts.push("```", c.command || c.tool, "```");
    for (const mark of commandMarks(c)) parts.push(mark);
    parts.push(
      `Asked by ${agentLabel(c.agent)} (${clientNames.get(c.client) || c.client || "client not known"})${c.host ? ` on ${hostName(c.host)}` : ""}${c.cwd ? `, in ${c.cwd}` : ""}.`,
      times.length === 1 ? `Once, at ${whenShort(c.at, now)}.` : `${timesText(times, now)}.`,
      `Why it asked: ${whyItAsked(c)}`,
      "",
    );
  });
  parts.push(`Find a way of doing ${one ? "this" : "these"} that does not ask each time: another way of writing it, a fixed script, or a rule. If it takes a rule, give me the exact line and what it allows; do not add it yourself.`);
  return parts.join("\n");
}

// ----- the page -----

let confirmationsLoad = 0;
let confirmAll = null;
let confirmRows = [];
const confirmMarked = new Set();
let confirmOrder = "newest";
let confirmOnlyUnanswered = false;

// The operator is looking at the requests: koined notifies again of the
// next one nobody answers.
function lookingAtRequests() {
  return document.visibilityState === "visible" && (!$("view-confirmations").hidden || $("approvals-dialog").open);
}

function confirmationsQuery() {
  // Counted over the whole period by koined (an older one sends the list).
  const showCleared = $("confirm-window").value === "cleared";
  const q = new URLSearchParams({ days: showCleared ? "30" : $("confirm-window").value, rows: "true" });
  if (showCleared) q.set("cleared", "true");
  if (lookingAtRequests()) q.set("seen", "true");
  if ($("confirm-agent").value) q.set("agent", $("confirm-agent").value);
  if ($("confirm-search").value.trim()) q.set("q", $("confirm-search").value.trim());
  return q;
}

// Agents that may read the whole record (they got it by being asked to fix
// requests), each with a way to take it back.
async function loadReaders() {
  let readers = [];
  try {
    readers = (await api("GET", "/api/v1/admin/confirmations/readers")).readers;
  } catch { /* an older koined has none */ }
  $("confirm-readers").replaceChildren(...readers.map((r) => el("p", { class: "confirm-reader" },
    el("span", { class: "min-w-0 flex-1", text: `${agentLabel(r.agent)} can read the requests since ${dayAndTime(r.since)}.` }),
    button("Remove", async () => {
      try {
        await api("DELETE", `/api/v1/admin/confirmations/readers/${encodeURIComponent(r.agent)}`);
        flash(`${agentLabel(r.agent)} can no longer read the requests.`);
      } catch (e) { if (e.status !== 401) flash(`Not done: ${e.message}`, true); }
      loadReaders();
    }, "ghost"))));
}

async function loadConfirmations() {
  loadReaders();
  const request = ++confirmationsLoad;
  let all;
  try {
    all = await api("GET", `/api/v1/admin/confirmations?${confirmationsQuery()}`);
  } catch (e) {
    if (request !== confirmationsLoad || e.status === 401) return;
    // An older koined keeps no record.
    $("confirm-list").replaceChildren();
    $("confirm-none").hidden = false;
    $("confirm-none").textContent = e.status === 404 ? "This koined does not keep the requests: update it." : `Could not load the requests: ${e.message}`;
    return;
  }
  if (request !== confirmationsLoad) return;
  confirmAll = all;
  renderConfirmations();
}

// Once things settle: a feed event may come with each answer.
let confirmRefresh = null;
function refreshRequestsSoon() {
  if ($("view-confirmations").hidden) return;
  clearTimeout(confirmRefresh);
  confirmRefresh = setTimeout(loadConfirmations, 300);
}

const unansweredIds = () => new Set(state.unanswered.map((u) => u.id));

function renderConfirmations() {
  const all = confirmAll;
  if (!all) return;
  // Each time keeps what the row's newest has, with what was its own.
  const grouped = all.rows ? all.rows.map((r) => ({ first: r.first, again: r.again_since_cleared, times: r.times.map((t) => ({ ...r.first, ...t })) })) : null;
  const list = grouped ? grouped.flatMap((r) => r.times) : all.confirmations || [];
  // Those nobody answered are in the list too, even if older than the period.
  const ids = new Set(list.map((c) => c.id));
  const search = $("confirm-search").value.trim().toLowerCase();
  const extra = state.unanswered.filter((u) => !ids.has(u.id) && (!$("confirm-agent").value || u.agent === $("confirm-agent").value)
    && (!search || (u.command || "").toLowerCase().includes(search)))
    .map((u) => ({ ...u, outcome: "expired" }));
  const agents = [...new Set(list.map((c) => c.agent))].sort((a, b) => agentLabel(a).localeCompare(agentLabel(b)));
  const select = $("confirm-agent");
  const chosen = select.value;
  const names = chosen && !agents.includes(chosen) ? [...agents, chosen] : agents;
  select.replaceChildren(el("option", { value: "", text: "All agents" }), ...names.map((a) => el("option", { value: a, text: agentLabel(a) })));
  select.value = chosen;
  const nobody = unansweredIds();
  let rows = sortRows(grouped ? mergeRows(grouped, extra) : rowsOf([...list, ...extra]), confirmOrder);
  const unansweredRows = rows.filter((r) => nobody.has(r.first.id));
  $("confirm-unanswered-filter").hidden = unansweredRows.length === 0 && !confirmOnlyUnanswered;
  $("confirm-unanswered-filter").textContent = confirmOnlyUnanswered ? "Show all" : `${unansweredRows.length} unanswered`;
  $("confirm-unanswered-filter").setAttribute("aria-pressed", String(confirmOnlyUnanswered));
  if (confirmOnlyUnanswered) rows = unansweredRows;
  confirmRows = rows;
  const shown = new Set(rows.map((r) => r.first.id));
  for (const id of [...confirmMarked]) if (!shown.has(id)) confirmMarked.delete(id);
  const items = rows.map(confirmRow);
  // On a phone the notice waits under the first row, so that row shows whole.
  const notices = unseenNotices();
  const below = phoneWidth.matches && items.length > 0;
  $("confirm-unseen").replaceChildren(...(below ? [] : notices));
  if (below && notices.length) items.splice(1, 0, el("li", { class: "grid gap-2" }, ...notices));
  $("confirm-list").replaceChildren(...items);
  const searching = $("confirm-search").value.trim();
  $("confirm-none").hidden = rows.length > 0 || all.keep === "off";
  $("confirm-none").replaceChildren(searching ? "No request in this time has that in its command."
    : all.last_clear && $("confirm-window").value !== "cleared"
      ? `Nothing new since you cleared the list ${atTime(all.last_clear.at)}. `
      : "Nobody asked you to confirm anything in this time.",
    ...(!searching && all.last_clear && $("confirm-window").value !== "cleared"
      ? [el("button", { type: "button", class: "confirm-link", text: "Show cleared", onclick: () => { $("confirm-window").value = "cleared"; loadConfirmations(); } })] : []));
  // What is over and could go; the waiting stay.
  $("confirm-clear").hidden = $("confirm-window").value === "cleared" || !all.rows;
  $("confirm-clear").disabled = !rows.some((r) => r.times.some((t) => t.outcome !== "waiting"));
  $("confirm-off").hidden = all.keep !== "off";
  $("confirm-gaps").textContent = `Not in this list: ${notInRecord()}`;
  $("confirm-send-list").disabled = rows.length === 0;
  $("confirm-copy-list").disabled = rows.length === 0;
  $("confirm-more").textContent = all.more_rows
    ? `And ${all.more_rows} more distinct commands (${all.more_requests} requests), asked less recently: choose an agent or a shorter period to see them.`
    : !grouped && all.total > list.length ? `The newest ${list.length} of ${all.total}. Choose an agent or search to see the others.` : "";
  renderMarked();
}

// The whole command, wrapped, its line breaks kept, and what it leaves out.
// A long one is folded after a few lines; Copy always takes it whole.
const FOLD_LINES = 8;
function commandBlock(c) {
  const text = c.command || "";
  const long = text.split("\n").length > FOLD_LINES || text.length > 700;
  const pre = el("pre", { class: "confirm-command", "data-folded": String(long) }, text ? shownText(text) : c.tool);
  const more = long ? el("button", { type: "button", class: "confirm-link justify-self-start text-sm", text: `Show the whole command (${text.split("\n").length} lines)` }) : null;
  more?.addEventListener("click", () => {
    const folded = pre.dataset.folded === "true";
    pre.dataset.folded = String(!folded);
    more.textContent = folded ? "Fold it" : `Show the whole command (${text.split("\n").length} lines)`;
  });
  return el("div", { class: "grid gap-1" }, pre, more,
    ...commandMarks(c).map((m) => el("p", { class: "confirm-mark", text: m })));
}

async function copyCommand(c) {
  try {
    await navigator.clipboard.writeText(c.command || c.tool);
  } catch {
    flash("Could not copy: select the text instead.", true);
    return;
  }
  const marks = commandMarks(c);
  flash(marks.length ? `Copied. ${marks.join(" ")}` : "Copied.");
}

// Two sheets, one over the other: built node by node (no HTML strings).
function copyIcon() {
  const svg = document.createElementNS(SVG_NS, "svg");
  for (const [k, v] of Object.entries({ class: "size-4", viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", "stroke-width": "2",
    "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true", focusable: "false" })) svg.setAttribute(k, v);
  svgNode(svg, "rect", { x: 9, y: 9, width: 13, height: 13, rx: 2 });
  svgNode(svg, "path", { d: "M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" });
  return svg;
}
function copyButton(c) {
  const b = el("button", { type: "button", class: "btn confirm-copy", "data-variant": "outline", "data-size": "sm", title: "Copy the command", "aria-label": "Copy the command", onclick: () => copyCommand(c) });
  b.append(copyIcon());
  return b;
}

// Approve and Deny, as in Tool approvals, while it waits.
function decideButtons(c) {
  const request = state.approvals.find((r) => r.id === c.id);
  if (!request) return [];
  const decide = async (approved, ev) => {
    for (const b of ev.currentTarget.parentElement.querySelectorAll("button")) b.disabled = true;
    try {
      await api("POST", `/api/v1/admin/approvals/${encodeURIComponent(c.id)}`, { approved, reason: null });
      flash(approved ? "Approved." : "Denied.");
      await loadApprovals();
    } catch (e) {
      if (e.status !== 401) flash(`Not done: ${e.message}`, true);
      if (e.status === 409) await loadApprovals();
    }
    loadConfirmations();
  };
  const ms = Math.max(0, approvalExpiresMs(request) - Date.now());
  return [
    el("button", { type: "button", class: "btn", "data-size": "sm", text: "Approve", onclick: (ev) => decide(true, ev) }),
    el("button", { type: "button", class: "btn", "data-variant": "destructive", "data-size": "sm", text: "Deny", onclick: (ev) => decide(false, ev) }),
    el("span", { class: "text-muted-foreground text-xs tabular-nums", "data-approval-expires": request.expires_at, "data-approval-format": "left", text: `${fmtApprovalCountdown(ms)} left` }),
  ];
}

function unansweredButtons(u) {
  return [
    u.again ? button("See the new request", () => openApprovals(u.agent), "primary")
      : button("Ask it to try again", (ev) => retryUnanswered(u, ev.currentTarget), "primary"),
    button("Dismiss", () => dismissUnanswered(u), "ghost"),
  ];
}

function timesToggle(row) {
  if (row.times.length < 2) return [];
  const list = el("ul", { class: "confirm-times", hidden: true }, row.times.map((t) => el("li", { text: `${fmtTime(t.at)} · ${howItEnded(t)}` })));
  const toggle = el("button", { type: "button", class: "confirm-repeat", "aria-expanded": "false", text: timesText(row.times) });
  toggle.addEventListener("click", () => {
    list.hidden = !list.hidden;
    toggle.setAttribute("aria-expanded", String(!list.hidden));
  });
  return [toggle, list];
}

// Rows that are over, opened to their whole form; by the newest's id.
const confirmOpen = new Set();

// "Approved", "Denied" and so on: how a row that is over ended, in a word.
function endWord(c) {
  return { approved: "approved", denied: "denied", expired: "unanswered", in_client: "in client", waiting: "not open" }[c.outcome] || "";
}

// What is over, in two lines: who, when and how it ended; the command cut
// to a line and how many times. A tap opens it whole.
function shortRow(row) {
  const c = row.first;
  const n = row.times.length;
  const line = (c.command || c.tool).replace(/\s+/g, " ");
  const open = el("button", { type: "button", class: "confirm-short", "aria-expanded": "false",
    "aria-label": `${agentLabel(c.agent)}: ${line}. ${n === 1 ? "Once" : `${n} times`}, ${endWord(c)}. Open it`,
    onclick: () => { confirmOpen.add(c.id); renderConfirmations(); } },
    el("span", { class: "confirm-short-head" },
      el("strong", { class: "truncate", text: agentLabel(c.agent) }),
      el("span", { class: "text-muted-foreground shrink-0 tabular-nums", text: whenShort(c.at) }),
      el("span", { class: "confirm-end", "data-outcome": c.outcome, text: endWord(c) })),
    el("span", { class: "confirm-short-command" },
      el("code", { class: "truncate", text: line }),
      n > 1 ? el("span", { class: "shrink-0 tabular-nums", text: `×${n}` }) : null),
    row.again ? el("span", { class: "confirm-short-again", text: `asked again since you cleared it ${atTime(row.again)}` }) : null);
  const cleared = row.times.every((t) => t.cleared);
  return el("li", { class: "confirm-row confirm-row-short", "data-id": c.id }, open,
    // Until it ends koined keeps it on the list, so Done would do nothing.
    c.outcome === "waiting" || cleared || !confirmAll?.rows ? null : button("Done", () => doneWithRow(row), "ghost"));
}

function confirmRow(row) {
  const c = row.first;
  const waiting = c.outcome === "waiting" && state.approvals.some((r) => r.id === c.id);
  if (!waiting && !state.unanswered.some((u) => u.id === c.id) && !confirmOpen.has(c.id) && !confirmMarked.has(c.id)) return shortRow(row);
  const who = `${agentLabel(c.agent)}${c.host ? ` on ${hostName(c.host)}` : ""}`;
  const unanswered = state.unanswered.find((u) => u.id === c.id);
  const ended = unanswered ? `Nobody answered in time. ${unansweredText(unanswered)}` : howItEnded(c);
  const asked = askedOf(row);
  const box = el("input", { type: "checkbox", class: "confirm-check", "aria-label": `Mark the request of ${who} at ${whenShort(c.at)}` });
  box.checked = confirmMarked.has(c.id);
  box.addEventListener("change", () => {
    if (box.checked) confirmMarked.add(c.id); else confirmMarked.delete(c.id);
    renderMarked();
  });
  const [repeat, timesList] = timesToggle(row);
  return el("li", { class: `confirm-row${unanswered ? " confirm-unanswered" : ""}${c.outcome === "waiting" ? " confirm-waiting" : ""}`, "data-id": c.id },
    el("label", { class: "confirm-check-box", title: "Mark it" }, box),
    el("div", { class: "grid min-w-0 flex-1 gap-1" },
      el("div", { class: "confirm-head" },
        el("strong", { class: "shrink-0", text: who }),
        el("span", { class: "text-muted-foreground shrink-0 text-xs tabular-nums", text: whenShort(c.at) }),
        el("span", { class: "confirm-where", title: [c.cwd, clientNames.get(c.client) || c.client].filter(Boolean).join(" · "),
          text: [c.cwd, clientNames.get(c.client) || c.client].filter(Boolean).join(" · ") })),
      el("p", { class: "text-sm", "data-outcome": c.outcome, text: ended }),
      commandBlock(c),
      el("p", { class: "text-muted-foreground text-sm", text: whyItAsked(c) }),
      row.again ? el("p", { class: "confirm-asked", text: `Asked again since you cleared it ${atTime(row.again)}.` }) : null,
      row.times.every((t) => t.cleared) ? el("p", { class: "text-muted-foreground text-xs", text: "Cleared." }) : null,
      asked ? el("p", { class: "confirm-asked" },
        `You asked ${agentLabel(asked.to)} to fix this at ${whenShort(asked.at)}. `,
        el("button", { type: "button", class: "confirm-link", text: "Open the chat", onclick: () => { showView("chats"); openChat(asked.to); } })) : null,
      el("div", { class: "confirm-row-end" },
        ...(c.outcome === "waiting" ? decideButtons(c) : []),
        ...(unanswered ? unansweredButtons(unanswered) : []),
        copyButton(c),
        // Next to Approve and Deny it would be one choice too many.
        c.outcome === "waiting" ? null : button(asked ? "Ask again" : "Ask an agent to fix it", () => openFix([row])),
        c.outcome === "waiting" || row.times.every((t) => t.cleared) || !confirmAll?.rows ? null : button("Done", () => doneWithRow(row), "ghost"),
        repeat || null,
        confirmOpen.has(c.id) ? button("Close", () => { confirmOpen.delete(c.id); renderConfirmations(); }, "ghost") : null),
      timesList || null));
}

const markedRows = () => confirmRows.filter((r) => confirmMarked.has(r.first.id));

function renderMarked() {
  const n = markedRows().length;
  $("confirm-marked").hidden = n === 0;
  $("confirm-marked-count").textContent = n === 1 ? "1 marked" : `${n} marked`;
}

$("confirm-fix-marked").addEventListener("click", () => openFix(markedRows()));
$("confirm-copy-marked").addEventListener("click", () => copyMessage(fixMessage(markedRows())));
$("confirm-clear-marked").addEventListener("click", () => {
  confirmMarked.clear();
  for (const b of document.querySelectorAll("#confirm-list .confirm-check")) b.checked = false;
  renderMarked();
});
for (const b of document.querySelectorAll("#confirm-order [data-order]")) {
  b.addEventListener("click", () => {
    confirmOrder = b.dataset.order;
    for (const other of document.querySelectorAll("#confirm-order [data-order]")) other.setAttribute("aria-pressed", String(other === b));
    renderConfirmations();
  });
}
$("confirm-unanswered-filter").addEventListener("click", () => {
  confirmOnlyUnanswered = !confirmOnlyUnanswered;
  renderConfirmations();
});

$("confirm-search-open").addEventListener("click", () => {
  const open = $("confirm-search").dataset.open !== "true";
  $("confirm-search").dataset.open = String(open);
  $("confirm-search-open").setAttribute("aria-expanded", String(open));
  if (open) $("confirm-search").focus();
});
phoneWidth.addEventListener("change", renderConfirmations);

let searchTimer = null;
$("confirm-agent").addEventListener("change", loadConfirmations);
$("confirm-window").addEventListener("change", loadConfirmations);
$("confirm-search").addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(loadConfirmations, 300);
});

// ----- the log an agent gets -----

// A fence no line of `text` can close.
function fenceFor(text) {
  const longest = Math.max(0, ...(text.match(/`+/g) || []).map((r) => r.length));
  return "`".repeat(Math.max(3, longest + 1));
}

const isoMinute = (iso) => new Date(iso).toISOString().slice(0, 16).replace("T", " ") + " UTC";
const localMinute = (iso) => `${new Date(iso).toLocaleDateString([], { year: "numeric", month: "2-digit", day: "2-digit" })} ${clock(iso)}`;

function outcomeCount(times) {
  const counts = {};
  for (const t of times) {
    const key = { approved: "approved by the operator", denied: "denied by the operator", expired: "nobody answered", waiting: "waiting", in_client: "decided by its client" }[t.outcome] || "not known";
    counts[key] = (counts[key] || 0) + 1;
  }
  return Object.entries(counts).map(([k, n]) => `${n} ${k}`).join(", ");
}

function commandFence(c) {
  const text = c.command || c.tool;
  const fence = fenceFor(text);
  return [`${fence}text`, text, fence];
}

// How it ended, for an agent reading the log: who did what, without "you".
function outcomeForAgent(c) {
  const client = clientNames.get(c.client) || c.client || "its client";
  const took = c.ended_at ? ` after ${fmtWait(secondsBetween(c.at, c.ended_at))}` : "";
  const said = c.reason ? `, saying: "${c.reason}"` : "";
  return {
    approved: `approved by the operator${took}${said}`,
    denied: `denied by the operator${took}${said}`,
    expired: c.not_run ? "nobody answered in time, so it did not run" : "nobody answered in time",
    waiting: "still waiting for the operator",
    in_client: c.left === "by_choice" ? `${client} decided, as the operator chose` : `${client} decided it without the operator`,
  }[c.outcome] || "not known";
}

// Where a rule for this client goes, and how it matches: what an agent
// needs to write one exactly. Checked against each client's documentation.
function ruleHint(c) {
  const where = c.host ? ` on ${hostName(c.host)}` : "";
  return {
    codex: `Codex: a line \`prefix_rule(pattern = ["word", "word"], decision = "allow")\` in ~/.codex/rules/default.rules${where}; it matches those first words exactly, and a line joined with &&, ; or | is checked part by part.`,
    antigravity: `Antigravity: an entry \`"command(word word)"\` in permissions.allow of ~/.gemini/antigravity-cli/settings.json${where}; it matches those first words.`,
    opencode: `OpenCode: an entry \`"word word *": "allow"\` under permission.bash in opencode.json (the project's, or ~/.config/opencode/opencode.json${where}); * matches anything, and the last matching entry wins.`,
  }[c.client] || "Its client's rules are not known to koine.";
}

// What is said of a request in the log, line by line.
function logFacts(c) {
  return [
    `- Agent: ${agentLabel(c.agent)} (${c.agent})`,
    `- Machine: ${c.host ? hostName(c.host) : "not known"}`,
    `- Folder: ${c.cwd || "not known"}`,
    `- Client: ${clientNames.get(c.client) || c.client || "not known"}`,
    `- Tool: ${c.tool}`,
    `- Why it asked: ${whyItAsked(c)}`,
  ];
}

// The whole record the filters show: the distinct commands with their
// counts, the most repeated first, then every request one by one. Markdown,
// commands in fences: what any agent reads.
function requestsLog(rows, scope, now = Date.now()) {
  const all = rows.flatMap((r) => r.times).sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
  const distinct = sortRows(rows, "repeated", false);
  const out = [
    `# Requests to confirm: ${scope}`,
    "",
    `Exported ${isoMinute(new Date(now).toISOString())} from the koine panel. ${all.length} ${all.length === 1 ? "request" : "requests"}, ${distinct.length} distinct ${distinct.length === 1 ? "command" : "commands"}. Times are UTC.`,
    "",
    `Not in this log: ${notInRecord()}${confirmAll?.more_rows ? ` Also left out: ${confirmAll.more_rows} distinct commands (${confirmAll.more_requests} requests) asked less recently than these; a shorter period or one agent brings them in.` : ""}`,
    "",
    "Each command is exactly as koine kept it, between the fences. [hidden] marks a part that looked like a secret; a note says when a command was cut.",
    "",
    "## Distinct commands, most repeated first",
    "",
  ];
  distinct.forEach((row, i) => {
    const c = row.first;
    const asked = askedOf(row);
    out.push(`### ${i + 1}. ${row.times.length} ${row.times.length === 1 ? "time" : "times"}: ${agentLabel(c.agent)} on ${c.host ? hostName(c.host) : "an unknown machine"}`, "");
    out.push(...commandFence(c));
    for (const mark of commandMarks(c)) out.push(`Note: ${mark}`);
    out.push(...logFacts(c),
      `- Outcomes: ${outcomeCount(row.times)}`,
      ...(() => {
        const reasons = [...new Set(row.times.map((t) => t.reason).filter(Boolean))];
        return reasons.length ? [`- What the operator said when answering: ${reasons.map((r) => `"${r}"`).join("; ")}`] : [];
      })(),
      `- Where a rule would go: ${ruleHint(c)} The operator adds rules; never add one yourself.`,
      `- Times (UTC): ${row.times.map((t) => isoMinute(t.at).slice(11, 16)).join(", ")}${sameDay(row.times.at(-1).at, row.times[0].at) ? ` on ${isoMinute(c.at).slice(0, 10)}` : ""}`,
      ...(asked ? [`- Already asked to fix: ${agentLabel(asked.to)} at ${isoMinute(asked.at)}`] : []), "");
  });
  out.push("## Every request, newest first", "");
  all.forEach((c, i) => {
    out.push(`### ${i + 1}. ${isoMinute(c.at)}: ${agentLabel(c.agent)}`, "");
    out.push(...commandFence(c));
    for (const mark of commandMarks(c)) out.push(`Note: ${mark}`);
    out.push(...logFacts(c), `- Outcome: ${outcomeForAgent(c)}`, `- Request id: ${c.id}`, "");
  });
  return out.join("\n");
}

// What the record does not have, named: said on the screen and in the log.
function notInRecord() {
  const cards = [...state.cards.entries()].filter(([, c]) => !["operator", "launcher"].includes(c.kind));
  const old = cards.filter(([, c]) => c.version && !isAtLeast(c.version, "0.33.0")).map(([id]) => agentLabel(id));
  const claude = cards.filter(([, c]) => c.kind === "claude").map(([id]) => agentLabel(id));
  const parts = [];
  if (old.length) parts.push(`what never reached you from agents on koine older than 0.33.0 (${old.join(", ")})`);
  if (claude.length) parts.push(`anything Claude Code asks in its own terminal, since it does not tell koine (${claude.join(", ")})`);
  parts.push("Antigravity calls that its own rules seemed to allow, even if it then asked");
  return `${parts.join("; ")}.`;
}

function isAtLeast(version, wanted) {
  const v = (version.match(/\d+\.\d+\.\d+/) || ["0.0.0"])[0].split(".").map(Number);
  const w = wanted.split(".").map(Number);
  for (let i = 0; i < 3; i++) if (v[i] !== w[i]) return v[i] > w[i];
  return true;
}

function logScope() {
  const period = $("confirm-window").selectedOptions[0].textContent.toLowerCase();
  const agent = $("confirm-agent").value ? ` from ${agentLabel($("confirm-agent").value)}` : "";
  const search = $("confirm-search").value.trim() ? ` holding "${$("confirm-search").value.trim()}"` : "";
  return `${period}${agent}${search}`;
}

const logName = () => `requests-${new Date().toISOString().slice(0, 10)}.md`;

// Sends a message with the log attached (or in parts, said by koined).
async function sendWithLog(to, text, rows, ids, scope) {
  try {
    return await api("POST", "/api/v1/admin/confirmations/fix", {
      to, text, ids, file: { name: logName(), text: requestsLog(rows, scope) },
    });
  } catch (e) {
    // Too much for one send: what to do, not a status.
    if (e.status === 413 && !e.data?.error) e.message = "It is too much to send at once. Choose a shorter period or one agent, or use Copy the list.";
    throw e;
  }
}

// "Send this list to an agent": one tap opens it, one tap on an agent sends.
function openSendList() {
  const rows = confirmRows;
  if (!rows.length) return;
  const n = rows.reduce((s, r) => s + r.times.length, 0);
  $("confirm-send-summary").textContent = `${n} ${n === 1 ? "request" : "requests"}, ${rows.length} distinct ${rows.length === 1 ? "command" : "commands"} (${logScope()}). The agent gets them as a file, the most repeated first, and is asked to propose a fix for each.`;
  const agents = fixAgents(rows);
  $("confirm-send-agents").replaceChildren(...agents.map((id) => el("button", { type: "button", class: "btn", "data-variant": "outline",
    text: `${agentLabel(id)}${state.cards.get(id)?.online === false ? " (offline)" : ""}`, onclick: (ev) => sendList(id, ev.currentTarget) })));
  $("confirm-send-error").textContent = "";
  $("confirm-send-dialog").showModal();
}

async function sendList(to, btn) {
  const rows = confirmRows;
  const n = rows.reduce((s, r) => s + r.times.length, 0);
  const text = `The attached file is the log of the requests to confirm I got (${logScope()}): ${n} ${n === 1 ? "request" : "requests"}, ${rows.length} distinct ${rows.length === 1 ? "command" : "commands"}, the most repeated first, then each request one by one. Read it with fetch_attachment.\n\nFor each distinct command, propose a way of doing it that does not ask each time: another way of writing it, a fixed script, or a rule. If it takes a rule, give me the exact line and what it allows; do not add it yourself. Start with the most repeated.`;
  for (const b of $("confirm-send-agents").querySelectorAll("button")) b.disabled = true;
  try {
    await sendWithLog(to, text, rows, [], logScope());
  } catch (e) {
    if (e.status !== 401) $("confirm-send-error").textContent = `Not sent: ${e.message}`;
    for (const b of $("confirm-send-agents").querySelectorAll("button")) b.disabled = false;
    return;
  }
  $("confirm-send-dialog").close();
  showView("chats");
  openChat(to);
  flash(`Sent the list to ${agentLabel(to)}.`);
}

$("confirm-send-list").addEventListener("click", openSendList);

// Hides what is over in the list as it was painted, within its filter:
// one that came or ended after that stays. Kept in koined; Undo puts it
// back, and "Show cleared" shows it.
async function clearRequests(scope, done) {
  const all = confirmAll;
  if (!all?.rows) return;
  let id;
  try {
    ({ id } = await api("POST", "/api/v1/admin/confirmations/clear", { mark: all.mark, painted: all.now, ...scope }));
  } catch (e) { if (e.status !== 401) flash(`Not done: ${e.message}`, true); return; }
  flash(done, false, async () => {
    try { await api("DELETE", `/api/v1/admin/confirmations/clear/${encodeURIComponent(id)}`); } catch (e) { if (e.status !== 401) flash(`Not undone: ${e.message}`, true); }
    afterClear();
  });
  afterClear();
}

function afterClear() {
  loadConfirmations();
  loadUnanswered();
  loadUnseen();
}

// Everything over up to the list painted, not only the period's: those
// nobody answered show whatever their day, and go too.
$("confirm-clear").addEventListener("click", () => {
  const agent = $("confirm-agent").value || null;
  clearRequests({
    agent,
    search: $("confirm-search").value.trim() || null,
  }, `Cleared${agent ? ` ${agentLabel(agent)}'s` : ""}: what is over is hidden.`);
});

// "Done" on one row: that command, up to now. Asked again, it comes back.
function doneWithRow(row) {
  const c = row.first;
  clearRequests(c.command ? { agent: c.agent, tool: c.tool, command: c.command } : { agent: c.agent, request: c.id },
    "Done: hidden until it is asked again.");
}
$("confirm-copy-list").addEventListener("click", () => copyMessage(requestsLog(confirmRows, logScope())));
$("confirm-send-copy").addEventListener("click", () => copyMessage(requestsLog(confirmRows, logScope())));

// ----- asking an agent to fix them -----

let fixRows = [];

// Agents to choose: the ones that asked first, then the others.
function fixAgents(rows) {
  const asked = [...new Set(rows.map((r) => r.first.agent))];
  const others = [...state.cards.keys()].filter((id) => !asked.includes(id)
    && !["operator", "launcher"].includes(state.cards.get(id)?.kind)).sort((a, b) => agentLabel(a).localeCompare(agentLabel(b)));
  return [...asked, ...others];
}

function openFix(rows) {
  if (!rows.length) return;
  fixRows = rows;
  const agents = fixAgents(rows);
  $("confirm-fix-agent").replaceChildren(...agents.map((id) => el("option", { value: id,
    text: `${agentLabel(id)}${state.cards.get(id)?.online === false ? " (offline)" : ""}` })));
  $("confirm-fix-agent").value = agents[0];
  $("confirm-fix-text").value = fixMessage(rows);
  $("confirm-fix-heading").textContent = rows.length === 1 ? "Ask an agent to fix it" : `Ask an agent to fix these ${rows.length}`;
  $("confirm-fix-error").textContent = "";
  $("confirm-fix-dialog").showModal();
}

async function copyMessage(text) {
  try {
    await navigator.clipboard.writeText(text);
    flash("Message copied.");
  } catch {
    flash("Could not copy: select the text instead.", true);
  }
}

$("confirm-fix-copy").addEventListener("click", () => copyMessage($("confirm-fix-text").value));
$("confirm-fix-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const to = $("confirm-fix-agent").value;
  const text = $("confirm-fix-text").value;
  if (!text.trim()) return;
  $("confirm-fix-send").disabled = true;
  $("confirm-fix-error").textContent = "";
  try {
    await sendWithLog(to, `${text}\n\nEvery time it was asked is in the attached file, read it with fetch_attachment.`, fixRows,
      fixRows.flatMap((r) => r.times.map((t) => t.id)), fixRows.length === 1 ? "one command and every time it was asked" : `${fixRows.length} commands and every time they were asked`);
  } catch (e) {
    if (e.status !== 401) $("confirm-fix-error").textContent = `Not sent: ${e.message}`;
    return;
  } finally {
    $("confirm-fix-send").disabled = false;
  }
  $("confirm-fix-dialog").close();
  confirmMarked.clear();
  renderMarked();
  loadConfirmations();
  showView("chats");
  openChat(to);
  flash(`Sent to ${agentLabel(to)}. Its answer comes in this chat.`);
});

// ----- the ones that do not arrive -----

async function loadUnseen() {
  try {
    state.unseen = new Map((await api("GET", "/api/v1/admin/confirmations/unseen")).unseen.map((u) => [u.agent, u]));
  } catch { return; }
  renderAgents();
  renderConfirmations();
}

// "at 09:08", "yesterday at 18:40", "on 28 Dec at 18:40".
function atTime(iso, now = Date.now()) {
  if (sameDay(iso, now)) return `at ${clock(iso)}`;
  if (sameDay(iso, now - 86400000)) return `yesterday at ${clock(iso)}`;
  return `on ${new Date(iso).toLocaleDateString([], { day: "numeric", month: "short" })} at ${clock(iso)}`;
}

// How many stayed and over what time: "43 requests in 80 min", "1 request
// yesterday at 18:40", "43 requests since 09:08".
function unseenCount(u, now = Date.now()) {
  if (u.count === 1) return `1 request ${atTime(u.first, now)}`;
  const span = Date.parse(u.last) - Date.parse(u.first);
  const minutes = Math.max(1, Math.round(span / 60000));
  if (span <= 2 * 3600000) return `${u.count} requests in ${minutes} min`;
  const since = atTime(u.first, now).replace(/^at /, "");
  return `${u.count} requests since ${since}`;
}

// The pace they came at, from the first one seen until now: what managing
// them would bring. "about 32 an hour", "about 1 a day".
function unseenPace(u, now = Date.now()) {
  const hours = Math.max(1, (now - Date.parse(u.first)) / 3600000);
  const perHour = u.count / hours;
  if (perHour >= 1.5) return `about ${Math.round(perHour)} an hour`;
  return `about ${Math.max(1, Math.round(perHour * 24))} a day`;
}

// A question it may be waiting on in its terminal right now.
function terminalWait(id) {
  return waitsOf(id).find((w) => w.kind !== "unread" && w.kind !== "stopped" && !w.quiet) || null;
}

// Says that an agent's confirmations stay on its machine, and whether one
// may be waiting there now; null when none stayed. What became of each one
// is not known: its client decided it, asked in its terminal, or nobody
// answered.
function unseenNotice(id, named = false) {
  const u = state.unseen.get(id);
  if (!u) return null;
  const who = peerDisplayName(id);
  const wait = terminalWait(id);
  const lines = [];
  const actions = [];
  if (wait) {
    const open = waitTerminal(id);
    const card = state.cards.get(id);
    const mins = Math.max(1, Math.round((Date.now() - Date.parse(wait.since)) / 60000));
    const ago = mins < 60 ? `${mins} min` : `${Math.floor(mins / 60)} h${mins % 60 ? ` ${mins % 60} min` : ""}`;
    lines.push(`${named ? `${who} may be waiting` : "It may be waiting"} for you in its terminal, for ${ago}.`);
    if (!open) lines.push(`Answer it${card?.host ? ` on ${hostName(card.host)}` : " there"}: its terminal cannot be opened from here.`);
    lines.push(`${u.count === 1 ? "1 more request" : `${u.count} more requests`} ${unseenCount(u).replace(/^\d+ requests? /, "")} stayed on its machine.`);
    if (open) actions.push(button("Open its terminal", open, "primary"));
  } else {
    lines.push(`${named ? `${who}: ` : ""}${unseenCount(u)} stayed on its machine.`);
    lines.push(`${u.count === 1 ? "It is" : "They are"} not set to come to you: its client decided, or asked in its terminal.`);
  }
  actions.push(button("Look at them", () => lookAtUnseen(id, u)),
    button("Send them to me…", () => manageAll(id, u), wait ? "outline" : "primary"),
    button("Hide", () => hideUnseen(id), "ghost"));
  return el("div", { class: "unseen", role: "status" },
    el("div", { class: "min-w-0 grow basis-60" }, ...lines.map((text) => el("p", { text }))),
    el("span", { class: "flex shrink-0 flex-wrap gap-2" }, ...actions));
}

// The notices of Requests: one that may wait now goes alone; the others,
// when there are several, fold into one that opens to each.
let unseenUnfolded = false;
function unseenNotices() {
  const agents = [...state.unseen.keys()];
  const waiting = agents.filter((a) => terminalWait(a));
  const rest = agents.filter((a) => !terminalWait(a));
  const alone = waiting.map((a) => unseenNotice(a, true));
  if (rest.length < 2 || unseenUnfolded) return [...alone, ...rest.map((a) => unseenNotice(a, true))].filter(Boolean);
  const total = rest.reduce((s, a) => s + state.unseen.get(a).count, 0);
  return [...alone, el("div", { class: "unseen", role: "status" },
    el("p", { class: "min-w-0 grow basis-60", text: `${rest.length} agents: ${total} requests stayed on their machines. They are not set to come to you.` }),
    el("span", { class: "flex shrink-0 flex-wrap gap-2" },
      button("Show each", () => { unseenUnfolded = true; renderConfirmations(); }, "primary")))].filter(Boolean);
}

// Requests, with only that agent's, over a period that holds them.
function lookAtUnseen(id, u) {
  const select = $("confirm-agent");
  if (![...select.options].some((o) => o.value === id)) select.append(el("option", { value: id, text: agentLabel(id) }));
  select.value = id;
  $("confirm-window").value = sameDay(u.first, Date.now()) ? "1" : "7";
  showView("confirmations");
}

async function manageAll(id, u) {
  try {
    const policy = await api("GET", approvalPath(id));
    const off = Object.values(policy.conversations).filter((on) => !on).length;
    const who = peerDisplayName(id);
    const pace = u ? `At the pace seen, ${unseenPace(u)} will come here and to your phone, each waiting for your answer, also those its client now decides by itself.` : "";
    const cleared = off ? ` ${plural(off, "conversation")} of this agent set to be approved on its own machine will come too.` : "";
    if (!await ask(`Send ${who}'s requests to you?`, `${pace}${cleared} One already open in its terminal stays there.`.trim(), "Send them to me", false)) return;
    await api("PUT", approvalPath(id), { managed: true, conversation: null });
    flash(`From now on, the confirmations of ${who} come here. One already open in its terminal stays there.`);
  } catch (e) {
    if (e.status !== 401) flash(`Not done: ${e.message}`, true);
    return;
  }
  loadUnseen();
  if (!$("view-confirmations").hidden) loadConfirmations();
}

async function hideUnseen(id) {
  try {
    await api("POST", `/api/v1/admin/confirmations/unseen/${encodeURIComponent(id)}/hide`);
  } catch (e) { if (e.status !== 401) flash(`Not done: ${e.message}`, true); return; }
  loadUnseen();
}

// ----- the ones nobody answered in time -----

const unansweredOf = (id) => state.unanswered.filter((c) => c.agent === id);

let unansweredLoad = 0;
async function loadUnanswered() {
  const request = ++unansweredLoad;
  let list;
  try {
    list = (await api("GET", `/api/v1/admin/confirmations/unanswered${lookingAtRequests() ? "?seen=true" : ""}`)).unanswered;
  } catch (e) {
    // An older koined does not list them.
    if (e.status !== 404) return;
    list = [];
  }
  if (request !== unansweredLoad) return;
  state.unanswered = list;
  renderAgents();
  renderConfirmations();
  if (approvalsDialog.open) renderPendingApprovals(false);
}

function unansweredFlag(id, displayName) {
  const n = unansweredOf(id).length;
  const b = button(`${n} not answered`, () => openApprovals(id));
  b.classList.add("unseen-flag");
  b.setAttribute("aria-label", `${plural(n, "request")} of ${displayName} nobody answered in time: open Tool approvals`);
  return b;
}

// What happened to it, as far as its bridge says.
function unansweredText(c) {
  if (c.again) return "It asked again: its new request waits for you now.";
  const what = c.not_run ? "It was not run." : "Its client may have asked in its terminal, or decided by its own rules.";
  return c.retried_at ? `${what} Asked to try again ${fmtAge(Date.now() - Date.parse(c.retried_at))}; the same request has not come yet.` : what;
}

// In Tool approvals: what nobody answered for that agent, with what can
// still be done about it.
function unansweredNotice(c) {
  return el("div", { class: "unseen", role: "status" },
    el("div", { class: "min-w-0 grow basis-60" },
      el("p", { text: `Nobody answered in time (${fmtTime(c.at)}). ${unansweredText(c)}` }),
      el("pre", { class: "confirm-command" }, c.command ? shownText(c.command) : c.tool)),
    ...unansweredButtons(c));
}

// It approves nothing: the agent asks again and that request is answered as
// any other.
async function retryUnanswered(c, btn) {
  btn.disabled = true;
  try {
    await api("POST", `/api/v1/admin/confirmations/unanswered/${encodeURIComponent(c.id)}/retry`);
    flash(`Asked ${peerDisplayName(c.agent)} to try again. If it still needs it, a new request will come.`);
  } catch (e) {
    btn.disabled = false;
    if (e.status !== 401) flash(`Not asked: ${e.message}`, true);
  }
  loadUnanswered();
}

async function dismissUnanswered(c) {
  try {
    await api("POST", `/api/v1/admin/confirmations/unanswered/${encodeURIComponent(c.id)}/dismiss`);
  } catch (e) { if (e.status !== 401 && e.status !== 404) flash(`Not done: ${e.message}`, true); }
  loadUnanswered();
}

// ----- agents that may be stuck -----

// Whether it calls for attention: not a likely long command, nor one put away.
const waitCalls = (w) => !w.quiet && !w.hidden;

// Puts its notice away here and on every other device.
async function hideWait(w) {
  try {
    await api("POST", `/api/v1/admin/waiting/${encodeURIComponent(w.id)}/hide`);
  } catch (e) { if (e.status !== 401 && e.status !== 404) flash(`Not hidden: ${e.message}`, true); }
  loadWaiting();
}

// The launcher and session where koine stopped, while it is open.
function waitSession(w) {
  const launcher = w.session && state.launchers.find((l) => l.id === w.session.launcher);
  const session = launcher?.sessions.find((s) => s.name === w.session.name);
  return session ? { launcher, session } : null;
}

async function closeStopped(w) {
  const at = waitSession(w);
  if (!at) { loadWaiting(); return; }
  await closeSession(at.launcher, at.session);
  setTimeout(loadWaiting, 2500);
}

function waitsOf(id) {
  return state.waiting.filter((w) => w.agent === id);
}

async function loadWaiting() {
  try {
    state.waiting = (await api("GET", "/api/v1/admin/waiting?hidden=true")).waiting;
  } catch (e) {
    // An older koined does not know.
    if (e.status !== 404) return;
    state.waiting = [];
  }
  notifyNewWaits();
  state.seenWaits = new Set(state.waiting.filter(waitCalls).map((w) => w.id));
  renderAgents();
  renderApprovalBanner();
  if (chatIsOpen()) renderChatHeader();
  if (approvalsDialog.open) renderPendingApprovals(false);
}

// Where to go and what for, in words that need no explanation. Always "may":
// koine sees that nothing moves, not the screen.
function waitText(w) {
  const card = state.cards.get(w.agent);
  const client = clientNames.get(card?.kind) || "Its client";
  const host = card?.host || w.session?.host;
  const where = card?.host ? `its terminal on ${hostName(card.host)}` : "its terminal";
  const ago = fmtDurationShort(Date.now() - Date.parse(w.since));
  if (w.kind === "stopped") return `koine stopped in its session${host ? ` on ${hostName(host)}` : ""} ${ago} ago. It can neither ask you anything nor read messages: close the session and start it again.`;
  if (w.quiet && w.kind === "unread") return `It has ${w.count === 1 ? "a message" : `${w.count} messages`} it has not read, for ${ago}. It is busy, or at rest until its session is used.`;
  if (w.quiet) return `Busy with this for ${ago}.`;
  if (w.kind === "unread") return `It has not read ${w.count === 1 ? "a message" : `${w.count} messages`} for ${ago}. It may be waiting for an answer in ${where}, or at rest there.`;
  if (w.approved) return `You approved this ${ago} ago, but ${client} may be asking again in ${where}.`;
  return `${client} may be waiting for your answer in ${where}, for ${ago}.`;
}

// Opens its terminal if its launcher shows it; null when there is none.
function waitTerminal(w) {
  const at = waitSession(w);
  if (at) {
    if (at.launcher.terminal !== "view" && at.launcher.terminal !== "control") return null;
    return () => { approvalsDialog.close(); openTerminal(at.launcher, at.session); };
  }
  const id = w.agent;
  // Its agent is offline, but the launcher still has the session open.
  const card = state.cards.get(id);
  if (card && !card.online) {
    for (const launcher of state.launchers) {
      if (launcher.host !== card.host || (launcher.terminal !== "view" && launcher.terminal !== "control")) continue;
      const session = launcher.sessions.find((s) => s.client === card.kind && s.project === card.cwd);
      if (session) return () => { approvalsDialog.close(); openTerminal(launcher, session); };
    }
    return null;
  }
  for (const entry of state.entries) {
    const row = entry.all.find((r) => r.id === id);
    if (row && agentTerminals(row, entry).length) return () => { approvalsDialog.close(); openAgentTerminal(row, entry); };
  }
  return null;
}

function waitAction(w) {
  const open = waitTerminal(w);
  if (w.kind === "stopped") return [open ? button("Open its terminal", open) : null, waitSession(w) ? button("Close session", () => closeStopped(w), "primary") : null];
  return open ? button("Open its terminal", open, "primary")
    : el("p", { class: "w-full text-xs", text: "Answer it there: its terminal cannot be opened from here, as it can in sessions started from koine. Until then it may not read what you write to it." });
}

function waitCommand(w) {
  return w.command ? el("p", { class: "font-mono text-xs wrap-anywhere" }, shownText(w.command))
    : w.tool && w.tool !== "ask_question" ? el("p", { class: "font-mono text-xs", text: w.tool }) : null;
}

function waitNotice(w) {
  // Probably a long command: said, with nothing to do about it.
  if (w.quiet) return el("div", { class: "px-3 py-2 text-muted-foreground text-xs" }, el("p", { text: waitText(w) }), waitCommand(w));
  return el("div", { class: "unseen", role: "status" },
    el("div", { class: "min-w-0 grow basis-60" }, el("p", { text: waitText(w) }), waitCommand(w)),
    el("div", { class: "flex flex-wrap items-center gap-2" }, w.hidden ? null : button("Hide", () => hideWait(w), "ghost"), waitAction(w)));
}

function waitingFlag(row, entry, displayName) {
  const terminal = agentTerminals(row, entry).length;
  const b = button("May need you", () => terminal ? openAgentTerminal(row, entry) : openChat(row.id));
  b.classList.add("unseen-flag");
  b.setAttribute("aria-label", `${displayName} may need you: open its ${terminal ? "terminal" : "conversation"}`);
  return b;
}

function waitBanner(waits) {
  const [w] = waits;
  const stopped = w.kind === "stopped" && waitSession(w);
  const open = waitTerminal(w);
  return el("div", { class: "approval-banner-inner" },
    el("div", { class: "approval-banner-lead" },
      el("span", { class: "approval-pulse", "aria-hidden": "true" }),
      el("div", { class: "grid min-w-0 flex-1 gap-0.5" },
        el("div", { class: "flex flex-wrap items-center gap-x-2 gap-y-1" },
          el("strong", { class: "text-sm font-semibold", text: `${peerDisplayName(w.agent)} may need you` }),
          waits.length > 1 ? el("span", { class: "approval-count-pill tabular-nums", text: `1 of ${waits.length}` }) : null),
        el("p", { class: "text-xs", text: waitText(w) }),
        w.command ? el("p", { class: "approval-banner-cmd font-mono text-xs" }, shownText(w.command)) : null)),
    el("div", { class: "approval-banner-actions" },
      notifyOffered()
        ? el("button", { type: "button", class: "btn approval-notify-btn", "data-variant": "ghost", "data-size": "sm",
          onclick: enableApprovalNotifications, text: "Notify me" })
        : null,
      button("Hide", () => hideWait(w), "ghost"),
      el("button", { type: "button", class: "btn approval-review-btn",
        onclick: () => { if (stopped) closeStopped(w); else if (open) open(); else openChat(w.agent); },
        text: stopped ? "Close session" : open ? "Open its terminal" : "What to do" })));
}

function notifyNewWaits() {
  if (!state.seenWaits || document.hasFocus()) return;
  if (!("Notification" in window) || Notification.permission !== "granted" || !approvalNotifyEnabled()) return;
  for (const w of state.waiting) {
    if (!waitCalls(w) || state.seenWaits.has(w.id)) continue;
    try {
      // Without the command: a notification may show on a locked screen.
      const n = new Notification(`${peerDisplayName(w.agent)} may need you`, { body: waitText(w), tag: w.id });
      n.onclick = () => { window.focus(); openChat(w.agent); n.close(); };
    } catch { /* ignore notification errors */ }
  }
}

// OpenCode closes koine when a session is idle, with its window open. Nobody
// waits: it is said where one looks at that agent, and nowhere else.
// The launcher and the open session of an agent that is asleep, or null.
function asleepIn(id) {
  const card = state.cards.get(id);
  if (!card || card.online || card.kind !== "opencode") return null;
  for (const launcher of state.launchers) {
    if (launcher.host !== card.host || launcher.id.split(":")[0] !== card.namespace) continue;
    const session = launcher.sessions.find((s) => s.client === card.kind && s.project === card.cwd);
    // One just opened has yet to connect.
    if (session && Date.now() - Date.parse(session.started_at) >= 60_000) return { launcher, session };
  }
  return null;
}

const offlineWord = (id) => (asleepIn(id) ? "Asleep" : "Offline");
const canWake = (launcher) => Boolean(launcher.features?.includes("wake"));

function idleText(id) {
  const at = asleepIn(id);
  if (!at) return "";
  const host = hostName(at.launcher.host);
  return `OpenCode closes koine after an hour without using the session. ${canWake(at.launcher)
    ? "Waking it keeps its conversation."
    : `To wake it, write something in its terminal. With koine updated on ${host}, a button does it.`} To keep it awake, run on ${host}: koine configure opencode.`;
}

// Agents asked to wake, until they connect or the time is up.
const waking = new Map();
const WAKE_WAIT = 60_000;

function stopWaking(id) {
  clearTimeout(waking.get(id)?.timer);
  waking.delete(id);
  if (state.chat?.id === id) renderChatHeader();
}

async function wakeAgent(id) {
  const at = asleepIn(id);
  if (!at || waking.has(id)) return;
  const name = agentName(...splitKey(id));
  const wait = { sent: null, timer: setTimeout(() => {
    const late = asleepIn(id);
    stopWaking(id);
    if (late) flash(`${name} has not connected yet. Look at its terminal, or close its session and open it again.`, true);
  }, WAKE_WAIT) };
  waking.set(id, wait);
  if (state.chat?.id === id) renderChatHeader();
  try {
    const sent = await api("POST", `/api/v1/admin/launchers/${encodeURIComponent(at.launcher.id)}/sessions/${encodeURIComponent(at.session.name)}/wake`);
    wait.sent = sent?.id;
    if (sent?.id) launchWaits.set(sent.id, `${name} did not wake`);
    flash(`Waking ${name}. It shows as online once it connects.`);
  } catch (e) {
    stopWaking(id);
    if (e.status !== 401) flash(`Could not wake ${name}: ${e.message}`, true);
  }
}

function idleNotice(id) {
  const at = asleepIn(id);
  if (!at) return null;
  const wake = canWake(at.launcher) ? button(waking.has(id) ? "Waking…" : "Wake", () => wakeAgent(id), "primary") : null;
  if (wake) wake.disabled = waking.has(id);
  return el("div", { class: "idle-notice" }, el("p", { text: idleText(id) }), wake);
}

// What koine would notice if this agent got stuck, for its details.
function watchText(card) {
  const watches = card.watches || [];
  if (!watches.length) return "Does not tell you: its bridge is older";
  const messages = watches.includes("unread") ? "messages that stay unread" : "messages it could not deliver (this client does not say what it read)";
  if (watches.includes("terminal")) return `Tells you of questions in its terminal, and of ${messages}`;
  const missing = card.kind === "antigravity" ? ". For the questions in its terminal, run on its machine: koine configure antigravity --approvals-hook, and start its session again"
    : card.kind === "codex" ? ". For what it asks in its terminal, run on its machine: koine configure codex --approvals-hook, trust the new hooks in /hooks, and start its session again"
      : ", not of questions in its terminal";
  return `Tells you only of ${messages}${missing}`;
}

// ---------- group tasks ----------

// The operator writes a task for a group; its coordinator (an agent) splits
// it into subtasks and gives them to members. What agents write is shown as
// theirs: plain text, with its author.

const taskStates = {
  open: ["Open", "secondary"], paused: ["Paused", "outline"], review: ["To review", "default"],
  closed: ["Closed", "outline"], cancelled: ["Cancelled", "outline"],
};
const subtaskStates = {
  pending: ["Pending", "outline"], in_progress: ["In progress", "secondary"], paused: ["Paused", "outline"],
  done: ["Done", "default"], cancelled: ["Cancelled", "outline"],
};
const stateBadge = (map, s) => badge(...(map[s] || [s, "outline"]));
let tasksLoad = 0;

async function loadTasks() {
  const request = ++tasksLoad;
  try {
    const overview = await api("GET", "/api/v1/admin/tasks");
    if (request !== tasksLoad) return;
    state.tasks = overview;
  } catch (e) {
    if (request !== tasksLoad) return;
    if (!state.tasks) $("tasks-count").textContent = "Tasks unavailable";
    if (e.status !== 401) flash(`Could not load tasks: ${e.message}`, true);
    return;
  }
  const review = state.tasks.tasks.filter((t) => t.state === "review").length;
  $("nav-review-badge").textContent = review;
  $("nav-review-badge").hidden = review === 0;
  if (!$("view-tasks").hidden) renderTasks();
  if (!$("view-groups").hidden) {
    for (const row of document.querySelectorAll("#groups-list details[open] .group-tasks")) {
      const g = state.groups.find((x) => x.id === row.dataset.group);
      if (g) row.replaceWith(groupTasksSection(g));
    }
  }
}

const groupCoordinators = (groupId) => state.tasks?.coordinators.find((c) => c.group === groupId) || {};
const agentCapabilities = (namespace, agentId) => state.tasks?.capabilities[`${namespace}:${agentId}`] || [];

function renderTasks() {
  const list = $("tasks-list");
  const open = new Set([...list.querySelectorAll("details[open]")].map((d) => d.dataset.task));
  const all = state.tasks?.tasks || [];
  const shown = $("tasks-filter").value === "all" ? all : all.filter((t) => !["closed", "cancelled"].includes(t.state));
  shown.sort((a, b) => (b.state === "review") - (a.state === "review") || b.updated_at.localeCompare(a.updated_at));
  list.replaceChildren(...shown.map((t) => taskCard(t, open.has(t.id))));
  $("tasks-count").textContent = all.length ? `${shown.length === all.length ? all.length : `${shown.length} of ${all.length}`} ${all.length === 1 ? "task" : "tasks"}` : "";
  $("tasks-empty").hidden = all.length !== 0;
}

function taskCard(t, open) {
  const count = (s) => t.subtasks.filter((x) => x.state === s).length;
  const progress = t.subtasks.length ? `${count("done")} of ${plural(t.subtasks.length - count("cancelled"), "subtask")} done` : "No subtasks yet";
  const coordinator = t.coordinator ? `Coordinator: ${agentName(t.namespace, t.coordinator)}` : "No coordinator available";
  const row = el("details", { name: "task", class: "group-entry bg-background rounded-xl border", "data-task": t.id, open },
    el("summary", { class: "group-summary" },
      el("span", { class: "grid min-w-0 gap-0.5" },
        el("span", { class: "flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1" },
          el("span", { class: "group-name", text: t.title }),
          stateBadge(taskStates, t.state),
          el("span", { class: "agent-ns", text: groupIdShown(t.group_id) })),
        el("span", { class: "text-muted-foreground truncate text-sm", text: `${coordinator} · ${progress}` })),
      el("span", { class: "group-meta" }, el("span", { class: "group-stats tabular-nums", text: fmtTime(t.updated_at) }))));
  const init = () => { if (!row.lastElementChild.matches(".group-details")) row.append(taskDetails(t)); };
  if (open) init();
  row.addEventListener("toggle", () => { if (row.open) init(); });
  return row;
}

function noteList(notes) {
  return el("ul", { class: "grid gap-2" }, notes.map((n) => el("li", { class: "grid gap-0.5 border-s-2 ps-3" },
    el("span", { class: "text-muted-foreground text-xs", text: `${n.author} · ${n.kind} · ${fmtTime(n.at)}` }),
    el("span", { class: "text-sm wrap-anywhere whitespace-pre-wrap", text: n.text }))));
}

function subtaskItem(t, s) {
  const owner = s.owner ? agentName(t.namespace, s.owner) : "nobody";
  const cancel = !["done", "cancelled"].includes(s.state) && !["closed", "cancelled"].includes(t.state)
    ? button("Cancel subtask", () => cancelSubtask(s), "ghost-destructive") : null;
  return el("li", { class: "grid gap-2 rounded-lg border p-3" },
    el("div", { class: "flex flex-wrap items-center gap-2" },
      el("span", { class: "font-mono text-xs", text: s.id }),
      el("span", { class: "font-medium", text: s.title }),
      stateBadge(subtaskStates, s.state),
      s.integration ? badge("integration", "secondary") : null,
      ...s.requires.map((r) => badge(r, "outline"))),
    el("p", { class: "text-muted-foreground text-xs", text: `Owner: ${owner} · written by ${s.written_by} (coordinator)` }),
    el("p", { class: "text-sm wrap-anywhere whitespace-pre-wrap", text: s.description }),
    s.pause ? el("p", { class: "text-xs text-amber-700 dark:text-amber-400", text: `Paused: its owner is out of quota${s.pause.until ? ` until ${fmtTime(s.pause.until)}` : ""}${{
      no_one_available: " and no other member can take it.",
      reassignment_limit: " and the task used its reassignments for this hour.",
    }[s.pause.reason] || ". The coordinator may give it to someone else."}` }) : null,
    ...subtaskWork(t, s.work),
    s.notes.length ? noteList(s.notes) : null,
    cancel ? el("div", { class: "flex justify-end" }, cancel) : null);
}

// Where a subtask's work is, and the last bundle that carried it.
function subtaskWork(t, work) {
  const line = (label, text) => el("p", { class: "text-muted-foreground font-mono text-xs wrap-anywhere" },
    el("span", { class: "font-sans", text: `${label}: ` }), text);
  const short = (c) => c.slice(0, 12);
  const out = [];
  const w = work?.workspace;
  if (w) out.push(line("Worktree", `${w.host}:${w.path} · ${w.branch} @ ${short(w.head)}`));
  const b = work?.bundle;
  if (b) {
    out.push(line("Bundle", `${b.branch} ${short(b.base)}..${short(b.head)} · ${fmtSize(b.size)} · from ${agentName(t.namespace, b.by)} · ${fmtTime(b.at)}`));
    out.push(line("sha256", b.sha256));
  }
  return out;
}

function taskDetails(t) {
  const act = (action, label, variant = "outline", note = null) => button(label, () => taskAction(t, action, note), variant);
  const actions = {
    open: [act("pause", "Pause"), act("cancel", "Cancel task", "ghost-destructive", "Why is it cancelled? (optional)")],
    paused: [act("resume", "Resume", "primary"), act("cancel", "Cancel task", "ghost-destructive", "Why is it cancelled? (optional)")],
    review: [act("close", "Close", "primary"), act("reopen", "Reopen", "outline", "What is missing? The coordinator reads it."),
      act("cancel", "Cancel task", "ghost-destructive", "Why is it cancelled? (optional)")],
  }[t.state] || [];
  return el("div", { class: "group-details grid gap-4 border-t p-4" },
    el("section", { class: "grid gap-2" },
      el("h3", { class: "text-sm font-semibold", text: "What to do" }),
      el("p", { class: `text-sm wrap-anywhere whitespace-pre-wrap ${t.description ? "" : "text-muted-foreground"}`, text: t.description || "No description." }),
      t.repo || t.base ? el("p", { class: "text-muted-foreground text-xs", text: [t.repo && `Repository: ${t.repo}`, t.base && `base ${t.base}`].filter(Boolean).join(" · ") }) : null,
      el("p", { class: "text-muted-foreground text-xs", text: `Written by ${t.created_by} · ${fmtTime(t.created_at)}` })),
    t.summary ? el("section", { class: "grid gap-2 border-t pt-4" },
      el("h3", { class: "text-sm font-semibold", text: `Summary by ${t.summary.author} (coordinator)` }),
      el("p", { class: "text-sm wrap-anywhere whitespace-pre-wrap", text: t.summary.text })) : null,
    t.notes.length ? el("section", { class: "grid gap-2 border-t pt-4" },
      el("h3", { class: "text-sm font-semibold", text: "Notes" }), noteList(t.notes)) : null,
    el("section", { class: "grid gap-2 border-t pt-4" },
      el("h3", { class: "text-sm font-semibold", text: "Subtasks" }),
      t.subtasks.length ? el("ul", { class: "grid gap-2" }, t.subtasks.map((s) => subtaskItem(t, s)))
        : el("p", { class: "text-muted-foreground text-sm", text: t.coordinator ? "The coordinator has not split it yet." : "Waiting for a coordinator: name one in the group, and make sure it is connected." })),
    actions.length ? el("footer", { class: "flex flex-wrap items-center gap-2 border-t pt-4" }, actions) : null);
}

// Asks for a note; resolves to the text, or null when cancelled.
function askNote(title, text, action, required) {
  const dialog = $("task-note-dialog");
  $("task-note-heading").textContent = title;
  $("task-note-text").textContent = text;
  $("task-note-ok").textContent = action;
  $("task-note").value = "";
  $("task-note").required = required;
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => resolve(dialog.returnValue === "ok" ? $("task-note").value : null), { once: true });
  });
}

async function taskAction(t, action, noteText) {
  let note = "";
  if (noteText) {
    note = await askNote(`${action === "reopen" ? "Reopen" : "Cancel"} ${t.title}`, noteText, action === "reopen" ? "Reopen" : "Cancel task", action === "reopen");
    if (note === null) return;
  }
  try {
    await api("POST", `/api/v1/admin/tasks/${encodeURIComponent(t.id)}/${action}`, { note });
    await loadTasks();
  } catch (e) { if (e.status !== 401) flash(`Could not change the task: ${e.message}`, true); }
}

async function cancelSubtask(s) {
  const reason = await askNote(`Cancel subtask ${s.id}`, "Why? Its owner and the coordinator are told.", "Cancel subtask", true);
  if (reason === null) return;
  try {
    await api("POST", `/api/v1/admin/subtasks/${encodeURIComponent(s.id)}/cancel`, { reason });
    await loadTasks();
  } catch (e) { if (e.status !== 401) flash(`Could not cancel: ${e.message}`, true); }
}

function openTaskCreate(groupId) {
  const select = $("task-group");
  select.replaceChildren(...state.groups.map((g) => el("option", { value: g.id, text: g.alias ? `${g.alias} (${g.id})` : g.id })));
  if (groupId) select.value = groupId;
  const hint = () => {
    const c = groupCoordinators(select.value);
    $("task-group-hint").textContent = c.coordinator
      ? `Coordinator: ${agentName(select.value.split(":")[0], c.coordinator)}${c.substitute ? `, substitute: ${agentName(select.value.split(":")[0], c.substitute)}` : ""}.`
      : "This group has no coordinator yet: the task waits until you name one.";
  };
  select.onchange = hint;
  hint();
  $("task-create-dialog").showModal();
  $("task-title").focus();
}

$("task-new").addEventListener("click", async () => {
  if (!state.groupsLoaded) await loadGroups();
  if (!state.groups.length) { flash("Create a group first: a task is for a group.", true); return; }
  openTaskCreate();
});
for (const b of document.querySelectorAll("[data-open-task-new]")) b.addEventListener("click", () => $("task-new").click());
$("tasks-filter").addEventListener("change", renderTasks);

$("task-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const form = ev.target;
  const submit = ev.submitter ?? form.querySelector("[type=submit]");
  if (submit.disabled) return;
  const { group, title, description, repo, base } = form.elements;
  submit.disabled = true;
  try {
    await api("POST", "/api/v1/admin/tasks", {
      group: group.value, title: title.value, description: description.value, repo: repo.value, base: base.value,
    });
    flash(`Task created for ${group.value}.`);
    $("task-create-dialog").close();
    for (const f of [title, description, repo, base]) f.value = "";
    $("tasks-filter").value = "active";
    await loadTasks();
  } catch (e) { if (e.status !== 401) flash(`Create failed: ${e.message}`, true); }
  finally { submit.disabled = false; }
});

// In a group: who coordinates its tasks and what each member may do.
function groupTasksSection(g) {
  const c = groupCoordinators(g.id);
  const options = (blank) => [el("option", { value: "", text: blank }),
    ...g.members.map((id) => el("option", { value: id, text: agentName(g.namespace, id) }))];
  const coordinator = el("select", { class: "select w-auto", "aria-label": `Coordinator of ${groupShown(g)}` }, options("No coordinator"));
  const substitute = el("select", { class: "select w-auto", "aria-label": `Substitute coordinator of ${groupShown(g)}` }, options("No substitute"));
  coordinator.value = c.coordinator || "";
  substitute.value = c.substitute || "";
  const save = button("Save", async () => {
    save.disabled = true;
    try {
      await api("PUT", `${groupUrl(g)}/coordinators`, { coordinator: coordinator.value || null, substitute: substitute.value || null });
      flash(`${groupShown(g)}: coordinator saved.`);
      await loadTasks();
    } catch (e) { if (e.status !== 401) flash(`Could not save: ${e.message}`, true); }
    finally { save.disabled = false; }
  }, "primary");
  const names = state.tasks?.capability_names || [];
  const capabilityRows = g.members.map((id) => {
    const has = agentCapabilities(g.namespace, id);
    return el("div", { class: "flex flex-wrap items-center gap-3" },
      el("span", { class: "min-w-32 text-sm", text: agentName(g.namespace, id) }),
      names.map((name) => el("label", { class: "label gap-1.5 text-sm font-normal" },
        el("input", { type: "checkbox", class: "input", checked: has.includes(name), onchange: async (ev) => {
          const next = ev.target.checked ? [...has, name] : has.filter((x) => x !== name);
          try {
            await api("PUT", `/api/v1/admin/agents/${encodeURIComponent(`${g.namespace}:${id}`)}/capabilities`, { capabilities: next });
            await loadTasks();
          } catch (e) { ev.target.checked = !ev.target.checked; if (e.status !== 401) flash(`Could not save: ${e.message}`, true); }
        } }),
        name)));
  });
  const current = c.current ? agentName(g.namespace, c.current)
    : c.none_until ? `nobody until ${fmtTime(c.none_until)} (koined gives paused subtasks to members by fixed rules meanwhile)`
      : "nobody";
  return el("section", { class: "group-tasks grid gap-3 border-t pt-4", "data-group": g.id },
    el("div", { class: "flex flex-wrap items-center justify-between gap-2" },
      el("h3", { class: "text-sm font-semibold", text: "Tasks" }),
      button("New task for this group", () => openTaskCreate(g.id))),
    el("p", { class: "text-muted-foreground text-xs", text: `The coordinator splits the group's tasks and gives the subtasks to members; the substitute stands in while it is offline or paused for quota. Better from another account. Coordinating now: ${current}.` }),
    el("div", { class: "flex flex-wrap items-center gap-2" }, coordinator, substitute, save),
    g.members.length ? el("div", { class: "grid gap-2" },
      el("p", { class: "text-muted-foreground text-xs", text: "What each member may be given. Only you set this." }),
      capabilityRows) : null);
}

function refreshAll() {
  loadHostLabels();
  loadPictures();
  loadLaunchers();
  loadNamespaces();
  loadAgents();
  loadGroups();
  loadApprovals();
  loadTasks();
  loadProposals();
  loadNorms();
  loadUnseen();
  loadUnanswered();
  loadWaiting();
}

setInterval(() => { if (state.csrf && !$("view-agents").hidden) loadAgents(); }, 30000);
setInterval(() => {
  if (!state.csrf || document.hidden) return;
  if ($("quota-dialog").open) renderQuotaDialog();
  if (chatIsOpen()) renderChatHeader();
  if (state.waiting.length) renderApprovalBanner();
}, 60000);
setInterval(() => {
  if (state.csrf && !document.hidden && (!$("view-agents").hidden || chatIsOpen() || sessionsDialog.open || terminal?.link === "live")) loadLaunchers();
}, 10000);
// The feed brings each change; this read is the fallback.
setInterval(() => { if (state.csrf) loadApprovals(); }, 30000);
// A phone suspends a page in the background, feed included: catch up as
// soon as it shows again.
document.addEventListener("visibilitychange", () => { if (!document.hidden && state.csrf) loadApprovals(); });

(async () => {
  try {
    const s = await api("GET", "/api/v1/auth/session");
    state.csrf = s.csrf;
    state.username = s.username;
    showApp();
  } catch {
    showLogin();
  }
})();
