// koine admin panel. No dependencies; every value from the server is
// rendered with textContent, never as HTML.
"use strict";

const state = {
  csrf: null,
  username: null,
  agents: [],          // enrolled agents (koined database)
  agentsLoaded: false,
  machines: [],        // enrolled machines
  cards: new Map(),    // "<ns>:<id>" -> live card
  feed: null,
  namespaces: [],
};

const $ = (id) => document.getElementById(id);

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

function fmtTime(iso) {
  if (!iso) return "—";
  const d = new Date(iso);
  return isNaN(d) ? iso : d.toLocaleString();
}

function flash(message, isError) {
  const f = $("flash");
  f.textContent = message;
  f.classList.toggle("error-flash", !!isError);
  f.hidden = false;
  clearTimeout(flash.timer);
  flash.timer = setTimeout(() => { f.hidden = true; }, 6000);
}

class ApiError extends Error {
  constructor(status, message) { super(message); this.status = status; }
}

async function api(method, path, body) {
  const headers = {};
  if (body !== undefined) headers["content-type"] = "application/json";
  if (method !== "GET" && state.csrf) headers["x-koine-csrf"] = state.csrf;
  const resp = await fetch(path, {
    method,
    headers,
    credentials: "same-origin",
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (resp.status === 401 && path !== "/api/v1/auth/login") {
    showLogin();
    throw new ApiError(401, "session expired");
  }
  let data = null;
  const text = await resp.text();
  if (text) { try { data = JSON.parse(text); } catch { data = null; } }
  if (!resp.ok) {
    const msg = (data && data.error) || `${resp.status} ${resp.statusText}`;
    throw new ApiError(resp.status, msg);
  }
  return data;
}

// ---------- session ----------

function showLogin() {
  stopFeed();
  state.csrf = null;
  $("app-view").hidden = true;
  $("login-view").hidden = false;
}

function showApp() {
  $("login-view").hidden = true;
  $("app-view").hidden = false;
  $("who").textContent = state.username;
  startFeed();
  refreshAll();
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
    state.csrf = s.csrf;
    state.username = form.username.value;
    form.password.value = "";
    showApp();
  } catch (e) {
    $("login-error").textContent = e.status === 401 ? "Wrong username or password." : e.message;
  }
});

$("logout").addEventListener("click", async () => {
  try { await api("POST", "/api/v1/auth/logout"); } catch { /* already gone */ }
  showLogin();
});

// ---------- navigation ----------

function showView(name) {
  for (const tab of document.querySelectorAll(".tab")) {
    if (tab.dataset.view === name) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  for (const v of ["agents", "connect", "namespaces"]) $(`view-${v}`).hidden = v !== name;
  if (name === "connect") loadInvites();
  if (name === "namespaces") { loadNamespaces(); loadAudit(); }
}

for (const tab of document.querySelectorAll(".tab")) {
  tab.addEventListener("click", () => showView(tab.dataset.view));
}

document.addEventListener("click", async (ev) => {
  const id = ev.target.dataset && ev.target.dataset.copy;
  if (!id) return;
  try {
    await navigator.clipboard.writeText($(id).textContent);
    ev.target.textContent = "Copied";
    setTimeout(() => { ev.target.textContent = "Copy"; }, 1500);
  } catch {
    flash("Could not copy: select the text and copy it by hand.", true);
  }
});

// ---------- live feed ----------

function setFeedState(text, live) {
  const p = $("feed-state");
  p.textContent = text;
  p.classList.toggle("ok", !!live);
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
  });
  feed.addEventListener("card", (ev) => {
    const card = JSON.parse(ev.data);
    const key = `${card.namespace}:${card.id}`;
    const known = state.agents.some((a) => a.id === key);
    state.cards.set(key, card);
    // A card from an agent enrolled after the last listing.
    if (!known) loadAgents(); else renderAgents();
  });
  feed.addEventListener("removed", (ev) => {
    state.cards.delete(JSON.parse(ev.data).id);
    renderAgents();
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

const agentFilterIds = ["agents-ns", "agents-status", "agents-client", "agents-host", "agents-access"];
const clientNames = new Map(Object.entries({
  antigravity: "Antigravity", claude: "Claude Code", codex: "Codex",
  generic: "Generic MCP", opencode: "OpenCode", zeroclaw: "ZeroClaw",
}));

async function loadAgents() {
  try {
    [state.agents, state.machines] = await Promise.all([
      api("GET", "/api/v1/admin/agents"),
      api("GET", "/api/v1/admin/machines"),
    ]);
    state.agentsLoaded = true;
    renderAgents();
    renderMachines();
  } catch (e) {
    if (e.status !== 401) flash(`Could not load agents: ${e.message}`, true);
  }
}

function renderMachines() {
  const filter = $("agents-ns").value;
  const shown = state.machines.filter((m) => !filter || m.namespace === filter);
  $("machines-body").replaceChildren(...shown.map((m) => {
    const created = state.agents.filter((a) => a.namespace === m.namespace && a.machine === m.name);
    const enabled = created.filter((a) => a.enabled).length;
    return el("tr", {},
      el("td", { text: m.name }),
      el("td", { text: m.namespace }),
      el("td", { text: `${enabled} enabled of ${created.length}` }),
      el("td", { class: m.enabled ? "" : "bad", text: m.enabled ? "enabled" : "disabled" }),
      el("td", { text: fmtTime(m.created_at) }),
      el("td", { class: "actions" }, m.enabled
        ? el("button", { class: "danger", onclick: () => disableMachine(m.id), text: "Disable" })
        : null),
    );
  }));
  const empty = $("machines-empty");
  empty.textContent = filter ? "No machines in this namespace." : "No machines yet.";
  empty.hidden = shown.length > 0;
}

async function disableMachine(id) {
  if (!confirm(`Disable machine ${id}? Every agent it created is disconnected at once and cannot reconnect.`)) return;
  try {
    await api("POST", `/api/v1/admin/machines/${encodeURIComponent(id)}/disable`);
    flash(`Machine ${id} disabled.`);
    loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Disable failed: ${e.message}`, true); }
}

function signatureCell(agent, card) {
  if (!card || !card.public_key) return el("td", { class: "muted", text: "none" });
  if (!agent || !agent.public_key) return el("td", { text: "unregistered key", class: "muted" });
  return card.public_key === agent.public_key
    ? el("td", { class: "ok", text: "✓ enrolled key" })
    : el("td", { class: "bad", text: "✗ key differs" });
}

function agentRows() {
  const rows = new Map();
  for (const a of state.agents) rows.set(a.id, { id: a.id, agent: a, card: state.cards.get(a.id) });
  for (const [id, card] of state.cards) if (!rows.has(id)) rows.set(id, { id, agent: null, card });
  return [...rows.values()].map(({ id, agent, card }) => {
    const [namespace, agentId] = id.split(":");
    const kind = card?.kind || "";
    const client = clientNames.get(kind) || kind;
    const host = card?.host || "";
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

function renderAgents() {
  const rows = agentRows();
  updateAgentOptions("agents-client", new Map(rows.filter((r) => r.kind).map((r) => [r.kind, r.client])));
  updateAgentOptions("agents-host", new Map(rows.filter((r) => r.host).map((r) => [r.host, r.host])));
  const [namespace, presence, kind, host, accessFilter] = agentFilterIds.map((id) => $(id).value);
  const query = $("agents-search").value.trim().toLowerCase();
  const terms = query ? query.split(/\s+/) : [];
  const filtered = Boolean(namespace || presence || kind || host || accessFilter || query);
  const shown = rows.filter((r) => {
    if (namespace && r.namespace !== namespace) return false;
    if (presence && r.status !== presence) return false;
    if (kind && r.kind !== kind) return false;
    if (host && r.host !== host) return false;
    if (accessFilter && r.access !== accessFilter) return false;
    if (!terms.length) return true;
    const text = [r.id, r.card?.alias, r.client, r.host, r.card?.cwd, r.agent?.machine].join(" ").toLowerCase();
    return terms.every((term) => text.includes(term));
  }).sort((x, y) => x.id.localeCompare(y.id));

  const body = $("agents-body");
  body.replaceChildren();
  for (const { id, namespace, agentId, agent, card, client, host, status: presence } of shown) {
    const online = presence === "online";
    const status = card
      ? el("td", {}, el("span", { class: `dot${online ? " on" : ""}` }), online ? "online" : "offline")
      : el("td", { class: "muted", text: "no card" });
    const via = agent && agent.machine ? ` · machine ${agent.machine}` : "";
    const access = agent
      ? el("td", { class: agent.enabled ? "" : "bad", text: (agent.enabled ? `enabled (gen ${agent.generation})` : "disabled") + via })
      : el("td", { class: "muted", text: "not enrolled" });
    const actions = el("td", { class: "actions" });
    if (agent && agent.enabled) {
      actions.append(
        el("button", { class: "secondary", onclick: () => rotate(id), text: "Rotate token" }),
        el("button", { class: "danger", onclick: () => disable(id), text: "Disable" }),
      );
    } else if (agent) {
      actions.append(
        el("button", { class: "secondary", onclick: () => rotate(id, true), text: "Reactivate" }),
      );
    }
    if (card && !online) {
      actions.append(el("button", { class: "secondary", onclick: () => forget(id), text: "Forget card" }));
    }
    body.append(el("tr", {},
      el("td", {}, el("span", { class: "alias", text: (card && card.alias) || agentId }),
        el("span", { class: "sub", text: agentId })),
      el("td", { text: namespace }),
      el("td", { text: client || "—" }),
      status,
      el("td", { text: host || "—" }),
      el("td", { class: "path", text: card ? card.cwd : "—" }),
      el("td", { text: card ? card.version : "—" }),
      signatureCell(agent, card),
      access,
      actions,
    ));
  }
  const hasRows = rows.length > 0;
  const ready = state.agentsLoaded || hasRows;
  const total = `${rows.length} ${rows.length === 1 ? "agent" : "agents"}`;
  const count = !ready ? "" : filtered && hasRows ? `${shown.length} of ${total}` : total;
  if ($("agents-count").textContent !== count) $("agents-count").textContent = count;
  $("agents-table").hidden = ready && shown.length === 0;
  $("agents-empty").hidden = !ready || hasRows;
  $("agents-no-matches").hidden = !hasRows || shown.length > 0;
  $("agents-clear").disabled = !filtered && !$("agents-search").value;
}

for (const id of agentFilterIds) {
  $(id).addEventListener("change", () => {
    renderAgents();
    if (id === "agents-ns") renderMachines();
  });
}
$("agents-search").addEventListener("input", renderAgents);
$("agents-clear").addEventListener("click", () => {
  for (const id of agentFilterIds) $(id).value = "";
  $("agents-search").value = "";
  renderAgents();
  renderMachines();
  $("agents-search").focus();
});

async function rotate(id, reactivate = false) {
  const question = reactivate
    ? `Reactivate ${id} with a new token and its current signing key?`
    : `Issue a new token for ${id}? Its current sessions are closed at once.`;
  if (!confirm(question)) return;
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
  if (!confirm(`Disable ${id}? It is disconnected at once and cannot reconnect.`)) return;
  try {
    await api("POST", `/api/v1/admin/agents/${encodeURIComponent(id)}/disable`);
    flash(`${id} disabled.`);
    loadAgents();
  } catch (e) { if (e.status !== 401) flash(`Disable failed: ${e.message}`, true); }
}

async function forget(id) {
  if (!confirm(`Remove the card of ${id} from the bus?`)) return;
  try {
    await api("POST", `/api/v1/admin/agents/${encodeURIComponent(id)}/forget-card`);
    flash(`Card of ${id} removed.`);
  } catch (e) { if (e.status !== 401) flash(`Forget failed: ${e.message}`, true); }
}

// ---------- namespaces ----------

async function loadNamespaces() {
  try {
    state.namespaces = await api("GET", "/api/v1/admin/namespaces");
  } catch (e) {
    if (e.status !== 401) flash(`Could not load namespaces: ${e.message}`, true);
    return;
  }
  for (const [selectId, withAll] of [["agents-ns", true], ["invite-ns", false]]) {
    const select = $(selectId);
    const keep = select.value;
    select.replaceChildren(...(withAll ? [el("option", { value: "", text: "All namespaces" })] : []),
      ...state.namespaces.map((n) => el("option", { value: n.name, text: n.name })));
    if ([...select.options].some((o) => o.value === keep)) select.value = keep;
    if (withAll && select.value !== keep) { renderAgents(); renderMachines(); }
  }
  const body = $("ns-body");
  body.replaceChildren(...state.namespaces.map((n) => el("tr", {},
    el("td", { text: n.name }),
    el("td", { text: n.description }),
    el("td", { text: n.enabled_agents }),
    el("td", { text: fmtTime(n.created_at) }),
    el("td", { class: "actions" }, el("button", {
      class: "danger",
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
  if (!confirm(`Delete namespace ${name} with its disabled agents and invitations?`)) return;
  try {
    await api("DELETE", `/api/v1/admin/namespaces/${encodeURIComponent(name)}`);
    flash(`Namespace ${name} deleted.`);
    loadNamespaces();
    loadAudit();
  } catch (e) { if (e.status !== 401) flash(`Delete failed: ${e.message}`, true); }
}

async function loadAudit() {
  try {
    const events = await api("GET", "/api/v1/admin/audit?limit=200");
    $("audit-body").replaceChildren(...events.map((e) => el("tr", {},
      el("td", { text: fmtTime(e.at) }),
      el("td", { text: e.action.replaceAll("_", " ") }),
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
    $("invites-body").replaceChildren(...invites.map((i) => {
      const expired = new Date(i.expires_at).getTime() <= now;
      const label = i.used_at ? `used ${fmtTime(i.used_at)}` : expired ? "expired" : "pending";
      return el("tr", {},
        el("td", {}, el("code", { text: i.id })),
        el("td", { text: i.namespace }),
        el("td", { text: i.name || "(its hostname)" }),
        el("td", { text: fmtTime(i.expires_at) }),
        el("td", { text: label }),
        el("td", { class: "actions" }, i.used_at ? null : el("button", {
          class: "danger", onclick: () => revokeInvite(i.id), text: expired ? "Delete" : "Revoke",
        })),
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
      return `# ~/.codex/config.toml\n[mcp_servers.koine]\ncommand = "koine"\nargs = [${quoted}]`;
    case "opencode":
      return "// opencode.json\n" + JSON.stringify({
        mcp: { servers: { koine: {
          type: "local",
          command: ["koine", ...bridge],
          codemode: false,
          environment: { KOINE_OPENCODE_SERVICE_FILE: "{env:HOME}/.local/state/opencode/service.json" },
        } } },
      }, null, 2);
    case "antigravity": {
      const tools = {};
      for (const t of ["list_agents", "send", "reply", "broadcast", "inbox", "wait_reply", "fetch_attachment", "session_status"]) {
        tools[t] = { eager: true };
      }
      tools.wait_message = { eager: true, background: "always" };
      return "// ~/.gemini/config/mcp_config.json\n" + JSON.stringify({
        mcpServers: { koine: { command: "koine", args: bridge, timeoutSeconds: -1, tools } },
      }, null, 2);
    }
    case "zeroclaw":
      return `# Run the bridge as a service (one per host):\nkoine ${bridge.join(" ")} --http-listen 127.0.0.1:18765 \\\n` +
        "  --zeroclaw-config-dir ~/.zeroclaw --zeroclaw-recipient-file <private file> --zeroclaw-state-dir <private dir>\n\n" +
        "# ~/.zeroclaw/config.toml\n[[mcp.servers]]\nname = \"koine\"\ntransport = \"http\"\n" +
        "url = \"http://127.0.0.1:18765/\"\ntool_timeout_secs = 170\n\n[mcp_bundles.koine]\nservers = [\"koine\"]";
    default:
      return `# MCP server command (stdio):\nkoine ${bridge.join(" ")}`;
  }
}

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
    $("invite-result").hidden = false;
    loadInvites();
  } catch (e) { if (e.status !== 401) flash(`Invitation failed: ${e.message}`, true); }
});

// ---------- start ----------

function refreshAll() {
  loadNamespaces();
  loadAgents();
}

setInterval(() => { if (state.csrf && !$("view-agents").hidden) loadAgents(); }, 30000);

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
