# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project
uses [semantic versioning](https://semver.org/).

## [Unreleased]

## [0.42.0] - 2027-01-02

### Added

- Agents can open sessions when you ask them: "open Claude on the Lenovo, in
  the shop folder". The new tool `open_session` finds the machine by any of its
  names and the folder among those its launcher offers; you approve each one in
  the panel or the app, with its first message, if any, in sight. The agent is
  told when the new one is connected, or why it did not open. `POST
  /api/v1/sessions`. Needs this version in koined and where the asking agent
  runs; the launcher of the other machine needs none.

### Fixed

- OpenCode: a request in the panel shows the whole line and the folder it runs
  in. It showed only the commands OpenCode's parser finds: `cd /tmp/x && make`
  arrived as `make`, in the session's folder. The bridge reads the call from
  the message it is in. So **Approve always** works for OpenCode too. Needs
  this version where OpenCode runs; with an older one, or if the call cannot
  be read, the panel says that part is missing.

## [0.41.0] - 2027-01-02

### Added

- **Approve always…**, under Approve in Tool approvals: from then on koined
  approves at once, in any client and with no device ringing, the commands of
  that agent that start the same way, for a few programs koine knows (`adb`,
  `ls`, `df`…), or, for any other, only that same command in that folder. It still asks when
  the line runs more than that, and takes no rule for what can do anything
  (`bash`, `python`, `sudo`, `rm`…). Not for OpenCode, which shows koine only
  part of the line; its requests now say so. The rules of each agent are listed there,
  with their uses, and one tap removes one. Kept in koined (table
  `allow_rules`), so agents' machines need no update. `GET
  /api/v1/admin/approvals/{id}/rule`, `always` in `POST
  /api/v1/admin/approvals/{id}`, `GET /api/v1/admin/approval-rules` and
  `DELETE /api/v1/admin/approval-rules/{id}`.

- Bridge: an agent that writes to another that is not connected is told so at
  once, by name: the message waits, maybe for days. New tool `withdraw`:
  takes back a message sent; whoever had not read it does not see it.
- Bridge: a message read more than an hour after it was written says how old
  it is, and to ask its sender whether it still stands before starting work.

### Fixed

- `scripts/koine-check` said ALL PASSED of the steps done when it was stopped
  halfway. It says INTERRUPTED, or NOT FINISHED.

### Changed

- Panel: an OpenCode agent that is asleep shows in Agents even with those
  offline hidden, as in the app.

## [0.40.0] - 2027-01-01

### Added

- Panel: each agent has a picture, in the chats, the agents and the groups:
  that of the word it is called (`lamp`, a light bulb), or a pattern drawn
  from its id when there is none. **Change picture**, in its info, chooses
  any emoji. Kept in koined (table `agent_pictures`), for the app too: `GET
  /api/v1/admin/pictures` and `PUT /api/v1/admin/pictures/{agent}`.
- **Wake** for an OpenCode agent that OpenCode unloaded for being idle, with
  its session still open: in its chat, its menu and the list of a group's
  offline agents. It loads koine again and keeps the conversation, without
  writing in it or using the model. The panel says **Asleep**, not Offline.
  Needs this version in the host's launcher, and OpenCode 2. For the app:
  `POST /api/v1/admin/launchers/{id}/sessions/{name}/wake`, the launcher
  feature `wake` and the state `asleep` in a group's sessions.

### Fixed

- The panel said OpenCode had to be restarted after `koine configure
  opencode`. It reads the setting by itself; a session already idle has to
  be woken once.
- A first message whose session the launcher refused to open, as when it
  was open already, waited up to ten minutes and went to the next session
  opened there, in place of its own.
- An agent whose session was just opened showed in its group's list as one
  where koine had stopped, until it connected.

## [0.39.0] - 2027-01-01

### Added

- Panel: **Open the N offline…**, in a group's info and in Groups, opens at
  once the sessions of its agents that are not connected, where a launcher
  can, with one first message for all if given. It lists them first, to take
  some off, and says why the others cannot be opened from there: no
  launcher on the machine, not connected, client or folder not offered, or a
  session still open where koine stopped. `GET` and `POST
  /api/v1/admin/groups/{id}/sessions`.

## [0.38.0] - 2027-01-01

### Added

- Android app 0.12.0: a session's terminal inside the app, and the files of
  the bus, to delete them.

### Changed

- An alias given with `--alias` or `KOINE_ALIAS` that another agent has is
  not used: the agent starts with another word and says so in its log, as
  with a saved one. Two agents with one alias could not be written to by it.
- Panel: the terminal fills a phone on its side too, and with the keyboard
  open it leaves the room to the last lines and the keys.
- `koine update` tells of a koine in use that does not run, such as a
  download cut short. `--unify` leaves it as it is.

## [0.37.0] - 2027-01-01

### Added

- Panel: **Files**, in the account menu, lists every file the bus keeps,
  those between agents too, and deletes one, or all those of an agent,
  before they expire. Also **Delete file** in a message's **⋯** menu. Copies
  already downloaded stay on their machines. `GET
  /api/v1/admin/attachments` and `POST /api/v1/admin/attachments/delete`;
  the audit trail records each (`attachment_deleted`).
- Android app 0.11.0: answers Claude Code's plans and questions; copies a
  message's text, whole or a part; hides what may be waiting and closes a
  session where koine stopped; the messages that wait for your answer first;
  norms; the sessions opened most; the record of requests; and each agent's
  Tool approvals.

### Fixed

- Turning Tool approvals off with a request open left it as waiting in
  Requests. It now says its client decides.
- The reason of a No to a prompt in a terminal could be lost if the answer
  came before the bridge had told it was one.
- A file the bus no longer keeps says "not kept" in a chat, not "expired":
  it may have been deleted.

## [0.36.1] - 2027-01-01

### Fixed

- `koine update --unify`, and the notice of other koines in use, took a
  project folder called `koine` named in a client's settings for a koine
  binary, and `--unify` ended with an error. A running
  `koine.previous` counted too: made a link, it would leave nothing for
  `koine rollback`. Now only programs called `koine` that answer
  `--version` as koine count.

## [0.36.0] - 2026-12-31

### Added

- Claude Code: answer its prompts, plans and questions from the panel, while
  they also wait in its terminal. Off until you add its hook with `koine
  configure claude --approvals-hook` and turn Tool approvals on for the agent.
  Your devices ring if nobody answers in 30 seconds. The command says which
  koine the hook will run, and which open sessions have one too old for it.
  Needs koined and the bridge of this version; the app shows plans and
  questions from its next one.

### Changed

- Panel: in Tool approvals, while a request waits, the earlier ones nobody
  answered are under one line with their number.
- `koine update` and `koine update --hooks` say which other koine files are
  in use on the machine, by the launcher's service (systemd or launchd), by
  the clients' settings koine writes and by the koine processes running,
  comparing files, not names (a link to this one is fine), with each one's
  version and who uses it. `koine update --unify` makes each a link to this
  one, the old file kept beside it as `<file>.<version>`. In the panel, a
  machine's menu says which koine version each of its agents and its
  launcher runs, and a machine is marked only when a session its launcher started on an
  older koine after it already ran a newer one, the sign of a second binary
  in use ("bluff started on 0.28.0").

## [0.35.0] - 2026-12-31

### Added

- Norms: short rules of a working group on how things are done, at most 6 of
  120 characters each. koined keeps them; agents propose new ones, other words
  or their removal with `propose_changes`, after reading those there are, and
  only the operator approves or writes them, also from a message with **Save
  as norm**. Agents get those of their groups when they start, and changes
  with the next answer of any koine tool, without a turn. Those not confirmed
  for 30 days come up together, at most once every 30 days. Needs koined and
  bridges of this version.
- Your phone rings only for the messages that need you: agents say whether
  each is a question, an answer or a note, and notes stay silent. A chat with
  a question is marked until you answer. Needs koined and bridges of this
  version; the messages of older ones ring as before.
- Agents and Start a session: **Open again**, the sessions opened most from
  the panel (pinned first, then by how often, an opening counting half
  after 14 days; 90 days kept), named by the agent last seen there
  ("isle") with its machine, client and folder small. One tap opens it
  with no form, or its terminal if it is open; the notice carries **Close
  it**. A machine that is not connected keeps its row, greyed. Pin to the
  top and Take off the list from the row's menu. Kept in koined (tables
  `session_launches`, filled from the audit trail at first, and
  `session_spots`): `GET` and `PUT /api/v1/admin/launchers/frequent`.
- Android app 0.10.0: approves, edits and rejects proposals and writes roles;
  lists the requests nobody answered; tells when an agent may be waiting; and
  opens an agent's details from its chat, with its quota, folder, role and
  console (in the browser).

### Fixed

- An agent at rest with messages of other agents it has not read no longer
  notifies your devices: it is a line in its chat. It does for a message of
  yours, or if the agent stands in a call that nothing explains.
- Panel: menus and notices opened inside a dialog could be seen and not
  touched.

## [0.34.1] - 2026-12-31

Only koined changes.

### Fixed

- "koine stopped in its session" came for OpenCode sessions left idle: OpenCode
  closes the bridge after an hour, and nobody waits for anything. koined no
  longer tells it, and takes back the notifications already sent. The agent's
  info and chat say it in one line, with the setting that avoids it. A bridge
  of OpenCode that really dies is not told either.
- A notice hidden in the panel stayed in the app. `GET /api/v1/admin/waiting`
  leaves the hidden out unless asked for with `?hidden=true`.

## [0.34.0] - 2026-12-31

### Added

- Requests: **Clear**, beside "Send to an agent", hides what is
  over in the list as it was painted, within its filter (agent, period,
  search), in one tap with Undo. What waits stays; what nobody answered
  goes too, with its mark. A request that arrives or ends after the list
  was painted is not cleared. **Done** on a row hides that command; asked
  again later, it comes back as a new row that says "Asked again since you
  cleared it". Cleared ones stay in the record: "Show cleared" in the
  period menu brings them back, and the empty list says when it was
  cleared. Kept in koined, so the phone and the computer show the same.
  `confirmation_log` leaves the cleared out unless asked (`cleared: true`).
  The notice of requests that stayed on an agent's machine counts only
  what was not cleared. One new migration: `confirmation_clears`.

- koined, the panel and the notifications tell you when an agent may be
  stuck: it has left messages unread for 10 minutes (30 if it keeps calling
  koine's tools). The notice says since when and opens the agent's terminal
  if its launcher shows it. Needs bridges of this version; an agent's info
  says what its bridge can notice. Not while koine sees a command of the agent
  running. Hiding a notice hides it on every device.
- Antigravity and OpenCode: the same when they wait for an answer in their
  terminal, after 20 seconds. A command that is running does not notify,
  however long it takes. **Antigravity needs its hook again**: run `koine
  configure antigravity --approvals-hook` on each machine and start its
  sessions again.
- Antigravity: a command it asks about in its terminal comes to the panel as
  one more request, and your answer is typed for you. Only in sessions of a
  launcher with `--terminal control`. One you had approved already is not
  asked twice.
- Antigravity: in such a session, with nobody attached, an agent that wants to
  ask a question sends it to you as a message.
- koine tells you when it stopped in a session that is still open, once and
  with a button to close it, and when
  Codex asks something in its terminal. **Codex needs its hooks again**: run
  `koine configure codex --approvals-hook`, trust the new ones in `/hooks` and
  start its sessions again.
- API: `GET /api/v1/admin/waiting`, the `waiting` event and the `waiting`
  and `waiting_resolved` notifications.
- `koine update [--version X.Y.Z] [--check]`: replaces the binary with a
  newer published release (by default the enrolled koined's version),
  checked against the release's `.sha256` file and GitHub's asset digest,
  after the new binary answers `--version`; refreshes koine's own client
  hooks and lists the processes still on another version. It never goes
  back and downloads only from this project's GitHub releases, so an allow
  rule for it allows nothing else. `koine downgrade X.Y.Z` goes back to an
  older release and `koine rollback` puts back the binary the last change
  replaced (kept as `koine.previous`).
- `scripts/koine-check <bundle> <sha256> <tip> [--only …] [--compare X.Y.Z]`:
  koine's fixed checks on a git bundle in a worktree of its own, e2e in a
  compose project of its own; results per step in `~/koine-check/<run>/`.
  It runs the bundle's code.
- The e2e dev stack's project, port and subnet can move
  (`KOINE_E2E_PROJECT`, `KOINE_E2E_PORT`, `KOINE_E2E_SUBNET`); defaults
  unchanged.
- Bridge tool `confirmation_log`: an agent reads the record of requests to
  confirm, distinct commands with every time they were asked, filtered by
  agent, since, text and order, 50 a page, through `POST
  /api/v1/confirmations/log` with its token. Only while the operator lets
  it: asking it to fix requests, or sending it the list, gives that access,
  and **Remove** in Requests takes it back (`GET` and `DELETE
  /api/v1/admin/confirmations/readers`). Every read and refusal is audited
  (`confirmation_log_read`, `confirmation_reader_granted`,
  `confirmation_reader_removed`). One new migration: `confirmation_readers`.

### Changed

- One `unanswered` notification stands for all the requests nobody
  answers until the operator looks: opens Requests or the unanswered list
  in the panel, answers, retries, dismisses or clears. Then the next one
  notifies again. Kept across a restart of koined; `approval_resolved`
  still goes for each. The installed app reads the list when a
  notification arrives, so opening its list does not count; acting there
  does.

- Requests counts each command over the whole period in koined (`GET
  /api/v1/admin/confirmations?rows=1`: one row per distinct command with
  every time it was asked), so "Most repeated" and the log sent to an agent
  are no longer cut at the newest 500 requests. Past 2,000 distinct
  commands the screen and the log say how many commands and requests were
  left out.
- The record keeps what the operator says when approving or denying a
  request, with the same shapes of secrets covered as a command: the row
  shows it ("You denied it in 20 s: “not on the live database”") and the log
  an agent gets says it, so whoever fixes knows why.

## [0.33.2] - 2026-12-31

### Changed

- Panel: **Requests** (its own place in the navigation) replaces the
  Confirmations section of Activity. One row per command of each agent, with
  every identical request of the period counted on the newest ("6 times
  today, last at 23:20"), ordered by **Newest** or **Most repeated**: who,
  where, when, how it ended in plain words, the whole command and one
  sentence on why it asked. A waiting request has **Approve** and **Deny**;
  unanswered ones sit in the list with their buttons and a filter; **Copy**
  the command; **Ask an agent to fix it** with a ready, editable message
  (also for several marked at once, or copied as a message), after which
  the row says who was asked and when. Filters: period, agent, search.
  Groups, totals and suggested rules are gone.
- Requests that reach the panel are recorded whole: up to 4,096 characters,
  their lines and the text given inside them (`<<`) kept, with the same
  shapes of secrets covered there too; a `cut` flag says when one is still
  not whole. The retry message keeps a command's line breaks inside its
  fence and says when it is not whole.
- **Send this list to an agent** and **Ask an agent to fix it** attach the
  log as a Markdown file (distinct commands with counts and where a rule
  would go, then every request), or send it in parts when the bus keeps no
  files; **Copy the list**. The screen names what the record does not
  have.
- koined: `GET /api/v1/admin/confirmations` without a group lists every
  request, newest first, and takes `q`; `POST
  /api/v1/admin/confirmations/fix` sends the operator's message, with an
  optional log file, and records who was asked to fix those requests (an optional field of the record, so
  0.33.1 still reads it).

## [0.33.1] - 2026-12-30

### Added

- Approvals nobody answered in time are not lost: **Tool approvals** and
  **Activity** list them for as long as confirmations are kept, with **Ask it
  to try again** and **Dismiss**. Asking again sends the agent a message and
  approves nothing: its new request is answered as any other. Your devices
  get one notification for each.

### Changed

- **A request nobody answers in time is never run.** Before, koine handed it
  back to the client: Codex and OpenCode asked in their terminal, but
  Antigravity, which now starts in `auto` mode, could run it by itself. The
  agent is told that it was not run and to go on with something else.
- Antigravity: a managed call that cannot go to the panel is asked in the
  terminal, whatever Antigravity's mode.
- A bridge goes on waiting for a decision while koined is away, as in an
  update.

### Fixed

- A request its bridge sends twice no longer goes back to waiting in the
  record of confirmations.

## [0.33.0] - 2026-12-30

### Added

- Launcher: fits a watched session to the phone's screen while the panel
  asks, and gives it back its own size when the panel stops asking (30 s),
  when the launcher restarts or as soon as someone attaches on the host;
  never while someone is attached. Sends a session's history on request,
  types Control-J (a line break that does not send) and Page Up/Down, and
  announces all of it on its card, so older panels and koined are not
  affected. Needs `--terminal control` (history: `view`); fitting needs
  tmux 3.0.
- koined: `GET …/screen?cols=&rows=` fits the session to the smallest
  phone watching it (only on launchers that announce it); `GET …/history`
  returns the session's last lines, never cached; `POST …/keys` takes an
  `id` so a request the browser repeats types once, and a repeat with other
  keys is refused. Audit: `terminal_fitted`, `terminal_fit_ended`,
  `terminal_history_viewed` (line counts, never text).
- Panel: on a phone the terminal fits the session to the screen (columns
  by text size, rows with the keyboard closed; rotation and zoom refit, the
  keyboard does not) and says so; **History** shows the last 500–2000
  lines, still and never cached; line breaks go as Control-J where the
  launcher types it, so several lines work in Codex and OpenCode;
  **PgUp**/**PgDn** for clients on the alternate screen; every typing
  request carries an id. With older launchers or koined it behaves as
  before.
- Launcher: Codex starts with `--no-alt-screen`, so its conversation stays
  in the session's history; `--codex-alt-screen` turns it off.
- **Confirmations**, in **Activity**: what agents ask you to confirm, with
  similar commands together, why they ask, how long they wait, and what to do
  to make them ask less. Commands are kept 30 days with known shapes of
  secrets covered (`KOINED_CONFIRMATIONS`, `KOINED_CONFIRMATIONS_DAYS`).
- The panel says when an agent's confirmations do not reach you, with a
  button to manage all its conversations. It also notices bridges from before
  this version.
- Android app 0.7.0: opens client sessions on online hosts from **Agents**;
  message notifications show the text (never on the locked screen) and take
  replies, which are not sent if a mention cannot be resolved; stars messages,
  lists them and opens the chat at one of them; client icons instead of text
  badges; **Settings**, with offline agents hidden by default and the
  read-aloud speed.
- `android/scripts/koine-android-test` builds the app and runs its tests on
  an emulator, never on a phone.

### Changed

- **Tool approvals** offers all of an agent's conversations first, and says
  that managing a single one ends with it.
- koined forgets the command of a tool approval once it is answered,
  withdrawn or expired, instead of when another request arrives, and
  overwrites what it deletes. The first start rebuilds the database once to
  remove what earlier versions left; it needs free space for two more copies
  of it. Backups made before are not changed.
- Credentials in a repository's address are covered in the approval of a push.

## [0.32.0] - 2026-12-30

### Added

- Roles. **Role**, in an agent's **⋯** menu, says what it does. The agent
  gets it as your instructions each time it starts, and the others see it in
  `list_agents`.
- Agents can propose changes to roles and working groups with
  `propose_changes`. Nothing changes until you approve, edit or reject them
  in **Groups**, and each new one can notify your devices.

### Changed

- Bridge: `list_agents` and `session_status` include roles.
- The audit trail leaves out actions written by a newer koined instead of
  failing, so a later rollback keeps it readable.

### Fixed

- Bridge: an agent's instructions stay within 4000 characters. Claude Code
  drops what goes past 4096, so long group descriptions left the agent
  without the last part: how its messages arrive and how to wait for them.
  A description that does not fit is now left out whole, and the agent is
  told to read it with `list_groups`.

## [0.31.0] - 2026-12-30

### Added

- `deploy/scripts/deploy-release.py` deploys a published koined release on a
  server that pins its image by digest, in one command: `deploy-koined
  0.30.0`. It stops before touching anything if the new container would lose
  a mount, a network or a variable, copies and checks the database, and puts
  the previous version back if the new one is not right. `--check` says what
  it would do.
- Panel: **Agents** lists the open sessions of every host, and one tap opens
  a session's terminal. A chat has a button for its agent's terminal.
- Panel: each terminal has its own address, so reload, bookmarks and Back
  work, also after signing in again.
- Panel: the terminal's text size fits the width and can be changed; each
  device remembers it.

### Changed

- Panel: on a phone the terminal fills the screen above the keyboard, with a
  text box of several lines and one row of keys. **Send** writes the text and
  presses Enter; Ctrl-C asks for a second press.
- Panel: a terminal that loses the connection says how old its screen is and
  reconnects by itself, and says when the session ended.

### Fixed

- Panel: text and Enter typed quickly into a Codex terminal were sent
  together, and Codex added a line instead of sending the message.

## [0.30.0] - 2026-12-30

### Added

- Starred messages. **Star message**, in the **⋯** menu of any message of a
  chat, keeps it in **Starred**, in **Chats**, and it is not deleted with the
  old messages until its star is removed. Opening one goes to its place in the
  conversation, which says where messages are missing. Up to 500, shared by
  every open panel. The API: `GET /api/v1/admin/starred`, `PUT` and `DELETE
  /api/v1/admin/messages/{peer}/{direction}/{id}/star`, `GET …/context` for a
  message with those around it, and `starred` in the live feed. The messages
  of a conversation also carry `starred_at`, `gap_before` and, in each
  attachment, `available`.

### Changed

- The panel shows a file the bus no longer keeps as expired, not as a link
  that fails.

## [0.29.0] - 2026-12-29

### Changed

- The panel lists each machine once, with all its agents. One whose hostname
  changed, or with agents that never connected, showed several times, each
  marked **Same machine as** the others. The entry goes by the host its
  connected agents report, and keeps the name you gave the earlier one. Only
  connected agents of a machine that report different hosts at once still get
  an entry per host, with that mark.
- **Remove host** takes every agent of the entry, whatever host it last
  reported, and lists them all first, also those that were never enrolled. It
  does nothing if one of them connects before you confirm.

## [0.28.1] - 2026-12-29

### Fixed

- A machine without the `hostname` command, such as a Steam Deck, showed as
  "unknown". Its name now comes from the kernel.

## [0.28.0] - 2026-12-29

### Added

- The Android app (0.5.0) reads incoming chat and group messages aloud using installed
  voices. Playback continues with the screen locked and remembers the chosen
  speed. You can stop it from the message or the notification.
- The Android app shows the favorite chats, the same as the panel, and
  changes them: with the star of an open chat, or by holding one in the list.
  It needs koined 0.27.0; with an earlier one the star does not appear.
- Messages in the Android app render Markdown tables and numbered lists.
- Agents are told that the user does not see their session, so an answer to a
  message written in the panel or the app goes with `reply`: in the
  instructions, with each such message and in the result of `inbox`, in a text
  block apart from the messages.
- The results of `inbox` and `reply` remind an agent that used `koine wait` to
  run it again when none is running. Both the bridge and `koine wait` have to
  be of this version.

### Changed

- The Android app's list of chats is ordered like the panel's: the agents
  waiting for your approval, the favorites, then agents and groups together,
  the one with the latest message first. Each chat shows the beginning of its
  latest message. An agent with no conversation shows only while it waits for
  you, is a favorite or is searched for.
- Larger text in the Android app's chats: messages, previews, code, sender
  names, timestamps and tags.
- The instructions of `koine wait` ask to run it again before acting on the
  messages, together with `inbox`, and not after.

### Fixed

- `koine wait` with a `--timeout` under ten seconds and no running bridge ended
  with exit code 4, as if the agent had nothing unread. It now ends with 3.
- Android groups unread message notifications by chat. Opening a chat clears
  its notification. Reading it in the panel clears the notification on the
  next push or when the app refreshes the conversation list.
- A bridge with `--on-wake` restarted while the old one was still closing
  ended with "wake state directory is already in use". It now waits for it,
  up to five seconds.

## [0.27.0] - 2026-12-28

### Added

- The Android app shows the agents' quotas, read-only: what is left in each
  window, when it resets, and which agents are paused for quota. It also
  creates and deletes groups, and adds and removes their members.
- Favorite chats are kept on the bus, so every browser shows the same ones;
  the Android app does not show them yet. The API: `PUT` and
  `DELETE /api/v1/admin/favorites/{agent|group}/{id}`, the list in
  `GET /api/v1/admin/conversations` (`favorites`) and in the live feed
  (`favorites`). At most 200. Each browser moves there, once, the ones it
  kept. Deleting an agent or a group removes its favorite.
- `koine wait` blocks until the agent has unread messages, then says how many
  and from whom. It is for clients that do not show messages on their own but
  can run a command in the background, such as Claude Code where the
  organization blocks channels: no polling while nothing arrives. The bridge
  tells Claude Code and generic clients about it.

### Changed

- The panel's list of chats mixes agents and groups, the one with the latest
  message first, whether they are online or not. The sections Agents, Offline
  and Groups are gone; the agents waiting for you and the favorites stay on
  top. Each chat shows the beginning of its latest message.
- `GET /api/v1/admin/conversations` gives, for each agent and group, the
  latest message's `last_text` (at most 160 characters, on one line),
  `last_direction`, `last_from` and `last_files`.

## [0.26.0] - 2026-12-27

### Added

- An Android app, in `android/`: tool approvals, chats with agents and groups,
  and the agents with their state. It signs in with the password and the code
  or, once the phone is added as a device, with a fingerprint, and shows
  notifications that can be approved or denied. Built from source for now.
- Agents can change their alias while they run, when you ask for it: the
  `set_alias` tool. It is refused if another agent has that alias or id, and
  survives restarts. `session_status` shows the alias. After a lost
  connection, a bridge's last will carries its current card.

## [0.25.0] - 2026-12-27

### Added

- Devices, for the coming mobile app: a phone added from a signed-in session
  signs in later with a secret of its own (`POST /api/v1/auth/device`).
  **Namespaces → Devices** in the panel lists them and revokes one, which
  also ends the sessions it opened. Adding, signing in, wrong secrets and
  revoking are audited.
- Notifications to those devices over Firebase Cloud Messaging: a new tool
  approval, one that no longer waits, and a message from an agent. They
  carry only the kind and an id. Off until `make push-key FILE=key.json`
  and `make deploy` (`KOINED_FCM_KEY_FILE` elsewhere); only then can
  koined's container reach the Internet.

### Security

- `ws_stream_tungstenite` 0.15.1 (RUSTSEC-2026-0694): the other end of an
  MQTT WebSocket connection could overflow the stack of `koine` or `koined`
  with many messages without data.

## [0.24.7] - 2026-12-17

### Added

- **Terminal** on an agent's row in **Agents** opens the terminal of the
  session it runs in, when the panel opened that session and its host allows
  terminals. If more than one session could be the agent's, it opens the
  list of sessions.

### Changed

- The host menu entry **Start a session here** is now **Start or see open
  sessions**: it always listed the open ones too.

### Fixed

- The first message of a session opened from the panel now arrives when the
  client is OpenCode and the project had no conversation. OpenCode v2 creates
  one only when someone types, so the message waited forever. The launcher
  now creates the conversation before it opens the window, and opens the
  window on it. Projects with conversations open as before.

## [0.24.6] - 2026-12-15

### Added

- A group chat shows each member's quota in the Members panel, under its
  name: a bar with the window closest to running out. Its tooltip lists
  every window with its reset, and a click opens the quota details. Data
  older than 15 minutes is dimmed. A member paused for quota says until
  when. The header counts the members low on quota (under 20% left, or
  paused), and on a phone the Members button shows an amber dot.

## [0.24.5] - 2026-12-15

### Added

- You can see and use, from the panel, the terminals of the sessions the
  panel opened. **Terminal**, next to a session in **Sessions**, shows its
  screen live, with colours and cursor. If the host allows it, you can also
  type into it, for example `2` and Enter to answer a Codex approval. Each
  host decides with `koine launcher --terminal off|view|control`; it is
  `off` unless you change it, and the panel cannot change it. The audit
  trail records who watched which session and, for what was typed, only how
  many characters and which special keys, never the text.

## [0.24.4] - 2026-12-15

### Changed

- The panel's icon has an orange background (`#ea580c`) instead of blue,
  with a cream `k` (`#fff7ed`) and a peach dot (`#fdba74`) from the same
  range, in `favicon.svg`, `favicon.ico` and `apple-touch-icon.png`.

## [0.24.3] - 2026-12-13

### Changed

- In **Chats**, when you write to a group, the agents' answers now appear in
  that group's chat, not in each agent's own chat. Before, every answer also
  showed in the agent's chat, counted as unread there, moved that chat up
  the list and announced a new message from the agent. Now the group's chat
  shows how many answers you have not read, moves up when one arrives, and
  the notice names the group. What you write to a group no longer appears
  in each member's chat either: an agent's chat holds only what you and the
  agent wrote to each other directly. Answers from any bridge version land
  in the group. Messages between agents do not change.

## [0.24.2] - 2026-12-13

### Added

- E2E for `koine configure opencode` with a temporary `HOME`: with no
  configuration it creates `opencode.json` with the koine MCP server and
  `experimental.location_idle_timeout` set to `false`; a commented
  `opencode.jsonc` is left as it is, no `opencode.json` is created, and the
  exact blocks to add are printed; with `OPENCODE_CONFIG_DIR` it writes
  there. When OpenCode 2.1.2 or later is on the `PATH`, `opencode serve`
  loads that configuration and starts `koine bridge`; without it the test
  is skipped with a message. `make test-e2e` runs it first.

### Fixed

- `make smoke-koined` started `target/debug/koined` even with
  `CARGO_TARGET_DIR` set, so it failed or tested a stale binary. It now
  starts the binary in `${CARGO_TARGET_DIR:-target}`.
- An OpenCode agent went offline about an hour after its session was last
  used, with the session still open: OpenCode 2.x unloads an idle
  directory's services after 60 minutes and closes its MCP servers, the
  bridge among them, until the session is used again. `koine configure
  opencode` and `koine init --write-config` now set
  `experimental.location_idle_timeout` to `false` in OpenCode's global
  configuration, merged into `experimental`. A value the user already set is
  kept, with a warning. OpenCode then never unloads a directory, so every
  directory it opened keeps its services in memory until OpenCode restarts.
- `koine configure opencode` and `koine init --write-config` ignored
  `~/.config/opencode/opencode.jsonc`, which OpenCode reads after
  `opencode.json` and lets win. They now look at both files and write to
  `opencode.jsonc` when it exists. A file with comments or trailing commas
  is never rewritten: the output gives the exact lines to add, and where.
- `koine configure opencode` and `koine init --write-config` always used
  `~/.config/opencode`. They now find OpenCode's configuration directory
  as OpenCode does: `$OPENCODE_CONFIG_DIR`, else `$XDG_CONFIG_HOME/opencode`,
  else `~/.config/opencode`.

## [0.24.1] - 2026-12-13

### Fixed

- Messages waiting for an agent when its client started were delivered
  as soon as the bridge answered the MCP handshake, before the client said
  it was initialized; Claude Code could drop those channel notifications,
  leaving them only in `inbox`. The bridge now waits for
  `notifications/initialized` (at most 10 seconds) before delivering them.
- The koined images published since the release workflow builds koined
  together with koine panicked at start ("No rustls crypto provider is
  configured") when attachments were on: building both crates in one cargo
  invocation turned on reqwest's `rustls-no-provider` in koined, which
  installed no provider. koined now installs `ring` at start, and CI and
  the release start the koined binary and wait for `/healthz` before
  anything is published.

## [0.24.0] - 2026-12-13

### Added

- The panel has an icon: a white "k" on the panel's blue whose arms end
  in two nodes, one green. koined serves it as `/favicon.svg`, with
  `/favicon.ico` (16, 32 and 48 px) for browsers without SVG icons and
  `/apple-touch-icon.png` for iOS home screens.

### Changed

- **Chats** lists only the agents you have talked to, plus those waiting
  for your approval and your favorites; the search finds every agent, to
  start a chat. The working groups now come after the agents.
- In **Chats**, each section lists the conversation with the latest
  message first and shows when it was. Unread counts are kept on the bus
  (`GET /api/v1/admin/conversations`, `POST
  /api/v1/admin/conversations/{id}/read`), so they survive a reload and
  match across browsers, and count what arrived while the panel was
  closed. Messages kept before the upgrade count as read; informative
  copies of a group never count.

### Fixed

- **Remove host** could delete agents that were connected. When a
  machine's hostname changed, the panel showed the machine under its old,
  idle host; removing that host disabled and deleted the whole machine and
  every agent it created, on any host, including the connected ones, and the
  confirmation counted only the agents of the old host. Now the machine
  shows under every host its agents report, marked **Same machine as** the
  other; removing a host deletes the machine only when all its agents are
  there, and otherwise only the agents on that host; and every confirmation
  lists each agent it takes, with its host and whether it is online.
- The bus no longer disables a machine while one of its agents is
  connected unless the request names it: `POST
  /api/v1/admin/machines/{id}/disable` answers `409` with the connected
  agents (`online`: id, alias, host) until `{"disconnect": […]}` lists them
  all, and `502` if the broker cannot be asked. Deleting a machine refuses,
  deleting nothing, while an agent of it was reactivated since it was
  disabled. Clients that disable machines with connected agents must now
  send `disconnect`.
- On a phone, an open conversation covered the bar of pending tool
  approvals, so a request from another agent did not show until the chat
  was closed. Every open conversation now shows it, and the panel reads
  the pending list again as soon as it comes back from the background.
  The bar offers **Notify me** (browser notifications), which was only in
  the approvals dialog.
- Codex 0.177's TUI runs its own in-process app-server, so the bridge's
  check read its thread from disk, without environments, and left every
  prompt to the terminal (the known issue of 0.23.1). Such a thread now
  qualifies; one loaded in a non-local environment still does not, and the
  bridge log says which check failed.

## [0.23.1] - 2026-12-13

### Fixed

- Route Codex network approval prompts to the panel with the destination in
  the summary. Include the reason when Codex asks to run a command outside
  its sandbox.
- Log the outcome of each Codex hook invocation in
  `<state>/logs/hooks/codex.log`. The bridge log records why it rejected
  a thread.
- Report missing OpenCode v2 API support promptly in the end-to-end test.

### Known issues

- On Codex 0.177.3, the approval bridge can fail to verify a thread from
  the TUI using its in-process app server. Codex handles the approval in
  its terminal when that happens.

## [0.23.0] - 2026-12-12

### Added

- `koine configure <client>` (`claude`, `codex`, `antigravity`, `opencode`)
  sets up everything the client needs in one go, and running it again
  changes nothing. It adds the MCP server and lets the client run koine's
  tools without asking, so the first message no longer waits for an
  approval. Claude Code gets `mcp__koine__*` in its allowed permissions
  (and the server through `claude mcp add`), Codex
  `default_tools_approval_mode = "approve"`, and Antigravity
  `mcp(koine/*)`. It also installs the approval hooks, and for Antigravity
  its listening hook and quota statusLine. `--permissions` does only the
  permissions. `--target` still works.
- The bus serves an installer for the client at `/install.sh`, open
  without a session: `curl -fsSL https://<bus>/install.sh | sh` downloads
  the bus's own version from the releases for Linux (x86-64, ARM64) or
  macOS on Apple silicon, checks its sha256 and installs it in
  `~/.local/bin`. **Connect a machine** starts with this step, with links
  to the releases and to building it with Cargo.

### Changed

- The Codex configuration that `koine init` prints or writes includes
  `default_tools_approval_mode = "approve"`.

## [0.22.0] - 2026-12-11

### Fixed

- An Antigravity agent paused for quota stayed paused after switching to a
  model with quota left: the pause counted every bucket, Gemini's and the
  other models' alike. Only the buckets of the model in use count now.
  Each quota window says whether it belongs to another model
  (`other_model`); the panel shows those greyed out, and the coordinator
  does not use them to choose members.

## [0.21.0] - 2026-12-11

### Added

- In a conversation, the picture or the name in the header opens its
  info, as in a messaging app. For an agent: its details (ID, client,
  directory, machine, access, signature, last failure), its groups and
  links to its activity, quota and tool approvals. For a group: the name
  shown and the one the agents use, its purpose, its members with how
  each one is, and buttons to rename it or manage it in **Groups**. Both
  can add the chat to favorites.

## [0.20.0] - 2026-12-11

### Added

- Chats can be marked as favorites with the star in the conversation's
  header. Favorites show in their own section at the top of the list.
  Every section of the list but "Waiting for you" folds and unfolds. The
  browser keeps both choices.

## [0.19.0] - 2026-12-11

### Changed

- The panel looks like a messaging app. It opens on **Chats**: a list of
  conversations (agents waiting for an approval, groups, agents online,
  and offline agents folded) beside the open conversation, which no longer
  opens as a dialog. Each agent shows its client's icon on its picture.
  The sections move to a rail on the left, a tab bar along the bottom on
  phones. New colours and type (Figtree, replacing Schibsted Grotesk), in
  light and dark themes that follow the system.

## [0.18.0] - 2026-12-10

### Added

- Groups can be renamed in the panel. The new name is an alias: the group
  keeps its own name in messages, tasks and files. Bridges show the alias in
  `list_groups` and in the agent's instructions, and `broadcast` and
  `list_agents` accept it as the group. Aliases are unique per namespace
  among names and aliases. The rename dialog can tell the connected members
  with one message each (off by default). `PUT
  /api/v1/admin/groups/{id}/alias`; the audit log records
  `group_alias_changed`. Bridges without this version ignore the alias.

### Changed

- `koine launcher` opens Antigravity with `agy -i` and a first prompt
  that starts `wait_message` in the background. A session opened from
  the panel now listens to the bus without anyone writing in it first;
  the `SessionStart` hook only runs once a turn starts. The first turn
  uses Antigravity quota. Sessions opened by hand do not change.

## [0.17.0] - 2026-12-10

### Added

- Panel: a host with nothing connected has a "Remove host" action. It
  deletes the host's machines, the agents they created and their cards,
  after one confirmation; an old host no longer stays in the list for
  good. `DELETE /api/v1/admin/machines/{id}` deletes a disabled machine
  and every agent it created; the audit log records `machine_deleted`.

## [0.16.0] - 2026-12-09

### Added

- `koine hook antigravity` writes one line per call to
  `<state>/logs/hooks/antigravity.log` saying how it ended: decided in the
  panel, left to Antigravity and why (its settings, a tool the panel does
  not review, no socket, no answer in time), or a payload it could not
  read, with its field names only. The bridge logs each approval request
  it gets and where it went (sent, not managed, no operator key yet, not
  kept by koined). Before, every one of these ended in silence.
- Group tasks: when a group has had no acting coordinator for 2 minutes,
  koined gives its pending subtasks by the fixed rules it already uses
  for paused ones (eligible member with the most quota left in its
  shortest window, ties by id, one each). The member is told as with any
  assignment; the note says koined gave it by its fixed rules, and the
  audit log records koined. Paused subtasks given by those rules carry
  the same note.

### Changed

- When the panel does not decide a call, `koine hook antigravity` answers
  `{"decision":"allow"}` instead of nothing: Antigravity documents
  `decision` as required, and `allow` leaves the call to its own policy as
  before.

## [0.15.0] - 2026-12-09

### Added

- Group tasks and quota: when a subtask's owner is paused for quota,
  koined pauses the subtask and wakes the acting coordinator (the
  substitute while the coordinator is offline or out of quota; a new
  acting coordinator is woken with the open tasks). With no coordinator,
  koined gives the subtask to the eligible member with the most quota in
  its shortest window, on another account; it only reassigns. With nobody
  eligible the subtask waits as `no_one_available`, and with the task's
  reassignments for the hour used, as `reassignment_limit`. When the owner's
  quota is back and it still has the subtask, the subtask goes on. The
  tool hooks' refusal and the quota wake name the subtask. The panel
  shows why a subtask is paused and "nobody until HH:MM" for a group
  with no coordinator.

### Fixed

- Bridge: two card updates at the same moment, such as the fresh quota
  reading and the end of a quota pause, could leave the older copy of the
  card on the broker. The card then kept showing the pause after the
  agent resumed. Each copy is now taken in publish order.

## [0.14.1] - 2026-12-09

### Fixed

- Release: v0.14.0 has no macOS binary; this release carries it. Test
  fixes only otherwise.

## [0.14.0] - 2026-12-09

### Added

- Group tasks. The operator writes a task for a group in the panel's new
  Tasks tab, and names a coordinator and a substitute in the group. The
  coordinator splits the task into subtasks and assigns them to members;
  koined checks that each member is connected, not paused for quota, free
  and has the capabilities the subtask needs (`push`, `docker`, `e2e`,
  `review`, set by the operator per agent). When every subtask is over, the
  task goes to review and the operator closes it. New bridge tools
  `list_tasks`, `get_task`, `get_subtask`, `report_progress`,
  `complete_subtask`, `create_subtask`, `assign_subtask`, `cancel_subtask`
  and `submit_task`, offered only with koined. New endpoints under
  `/api/v1/tasks`, `/api/v1/subtasks` and `/api/v1/admin/tasks`. Limits
  `KOINED_TASK_MAX_SUBTASKS`, `KOINED_TASK_REASSIGNMENTS_PER_HOUR` and
  `KOINED_TASK_COORDINATOR_WAKES_PER_HOUR`. Update koined before the
  bridges: against an older koined the tools say it must be updated.
- Group tasks: work moves between agents as git bundles. `report_progress`,
  `complete_subtask` and the new `hand_off_subtask` take the agent's
  worktree: koined records where the work is, and its commits since the
  task's base travel as a group attachment that koined records with its
  digest and keeps from expiring while the task is open. The new
  `receive_subtask_work` takes it in, checked against koined's digest and
  commits, with hooks off and every object verified; it refuses work whose
  base commit the repository lacks. A task can have one integration
  subtask (needs `push`); its owner pushes with the new `push_integration`
  after the operator approves the exact commit in the panel; each approval
  records one push, and the bridge refuses a repository that local git
  config would rewrite. Bundles need git 2.46 or later. `get_task`
  tells the coordinator which members share a model account. New endpoints
  `GET /api/v1/tasks/{id}/integration`, `POST /api/v1/subtasks/{id}/hand-off`
  and `POST /api/v1/subtasks/{id}/pushed`. The panel shows each subtask's
  worktree, bundle and integration mark.

### Changed

- The panel's system chip on each host now shows a drawing of its own for
  each family (a command key for macOS, a penguin for Linux, four panes for
  Windows, a prompt for the BSDs), a tint per family, and the architecture
  as people name it: Apple silicon or Intel on a Mac, ARM or x86 elsewhere.
  A host whose bridges report no system shows a dashed question mark.
- Release: the koined image is built from the release's static koined
  binaries (amd64 and arm64), with no compiling under emulation, and the
  mosquitto image reuses its layers from a registry cache. Building from
  source with `deploy/docker-compose.yml` is unchanged.
- Panel: on phones, "Connect a machine" is in the account menu and the
  tabs are a little tighter, so the four tabs fit at 360 px.

### Fixed

- A bridge that reconnects after some time away no longer lists stale
  cards, its own included (seen as offline with an old version while it
  was online). The broker queued every card change for its persistent
  session up to its limit (200), then dropped newer cards and messages for
  its inbox. Bridges now take cards and groups at QoS 0, so they are not
  queued, reread the roster's cards after each connection replacing older
  copies, and list their own card as they publish it.
- On that reread, a card held in another copy of the same start (its
  last will against the card itself) takes the retained one, so an agent
  no longer stays listed offline while online, or the reverse.

## [0.13.1] - 2026-12-09

### Changed

- Panel: a single switch turns panel approval of an agent's tool calls on
  or off, for all its conversations or one, instead of the Manage and Stop
  managing buttons.
- Panel: hosts and groups no longer show a dot per agent next to their
  name; the count of agents online beside it says the same. A host shows
  its pending approvals count only while folded, since its rows show them
  when open.
- Panel: a machine's details in its menu read as labelled lines, and an
  agent's last failure says how long ago it happened.
- Panel: on phones the header fits every tab, and the quota reserve dialog
  has a close button like the others.
- The Antigravity and Codex approval hooks wait 590 seconds for a decision
  in the panel by default (was 300) before the client falls back to its own
  approval, and are installed with a 620-second timeout (was 330).
  Existing installs keep the old timeout until the hook is installed again:
  `koine configure --target antigravity --approvals-hook` and
  `koine configure --target codex --approvals-hook` now raise it. In Codex,
  trust the changed hook again in `/hooks`.

### Fixed

- Panel: a message sent to a group before its recipients were recorded no
  longer reads "All 0 replied".

## [0.13.0] - 2026-12-09

### Added

- Usage in the panel's Activity tab, worked out from the events of the
  window: quota spent per turn by client account and window (median and
  90th percentile, and what went on direct use of the client), each quota
  pause with what turns already running spent after it, per agent
  messages, turns, time paused, failed deliveries and delivery time, the
  messages between agents with their groups, and failed deliveries by hour.
  New endpoint `GET /api/v1/admin/telemetry/usage`. The counters and usage
  also take a 30-day window.
- Codex and Antigravity bridges report a key of the client account with
  each quota reading (a SHA-256, never the account, and never on the card),
  so agents that share an account's quota are taken together. koined
  stores an HMAC of it. Update koined before the bridges: an older koined
  refuses batches with the account.

## [0.12.0] - 2026-12-08

### Added

- Activity in the panel. A new Activity tab adds up the last hour, 24 hours
  or 7 days by host and by working group: messages sent and received,
  deliveries, failed deliveries by class, turns refused, quota pauses and
  lost events. Each agent's ⋯ menu lists its events with filters by type
  and time range, failures highlighted. Both export the events as JSON
  Lines (at most 50,000). New endpoints:
  `GET /api/v1/admin/telemetry/summary` and
  `GET /api/v1/admin/telemetry/export`.

- koined publishes, retained, each namespace's roster
  (`koine/v1/<namespace>/roster`): the ids of its enabled agents and the
  operator. Only koined writes it; agents and probe connections read it.
- Metrics `koined_card_reads_short_total` and `koined_cards_missed_total`
  count the wildcard card reads the broker cut short and the cards fetched
  one by one. Bridges log each such fetch as a warning.
- `make test-e2e` deletes the namespaces the suites create, with their
  machines and agents, whatever the result. The data volume stays.

### Fixed

- No reader of the agents' cards loses cards to the broker's queue
  anymore. Mosquitto puts a new subscription's retained messages in the
  subscriber's queue (20 in flight plus 200 queued in the deployed
  configuration) and drops the rest, so a wildcard read saw about 240
  cards. The janitor, which saw only the operators' cards (one per
  namespace), stopped forgetting stale cards; the panel could miss agents;
  a bridge could miss the cards, and so the keys, of agents in a namespace
  with more than about 240 of them. After the wildcard read, each reader
  now fetches the cards it expected and did not get by their exact topics,
  50 at a time: the janitor and the panel those of every enabled agent and
  operator, a bridge those its namespace's roster lists. The wildcard read
  still finds cards of agents koined no longer knows, as far as the broker
  lets it. A batch ends as soon as each of its cards came; only a batch
  with an agent that has no card waits for the broker to go quiet
  (500 ms).

## [0.11.0] - 2026-12-08

### Added

- Quota reserve for Codex and Antigravity. Each client keeps a share of
  every quota window for the user: 15 % of windows up to 24 hours and 5 % of
  longer ones by default, set per client in the panel. While any window is
  below its reserve plus a margin, the bridge starts no turns for other
  agents' messages (the operator's always go through), and the tool hooks
  refuse tools: Antigravity's approvals hook and a new Codex `PreToolUse`
  hook (`koine configure --approvals-hook`). The agent sees its quota and
  the pause in `session_status`, and the panel shows "Paused for quota
  until HH:MM". Only a fresh reading above the reserve ends a pause. koined
  wakes the agent when its windows reset, and bridges report pauses and
  resumes as events.
- Ignore the quota reserve per agent, from the agent's ⋯ menu in the panel.
  It lasts until the agent's pause would end, or 24 hours, and can be taken
  back. While it lasts the bridge starts turns and the hooks let tools
  through. Setting and removing it are audited; bridges report `override`
  events.
- The panel can rename hosts: **Rename host** in a host's **⋯** menu sets a
  name the panel shows instead of the one the host detected, which stays in
  the tooltip and the menu. Only the panel uses it: machines, agent ids,
  tokens, ACLs, cards and bridges keep the detected name. The host keeps its
  mark's colour and shape; the two letters follow the name shown. No two
  hosts can show the same name (case and outer spaces ignored): koined
  answers `409` with the reason. Labels hold up to 48 letters, digits,
  spaces and `-_.,:'()&+/#@`; an empty one removes it. Admin API:
  `GET /api/v1/admin/host-labels`, `PUT` and `DELETE
  /api/v1/admin/host-labels/{host}`; each change is audited
  (`host_label_set`, `host_label_cleared`) and reaches open panels through
  the event feed (`host_labels`).

## [0.10.0] - 2026-12-08

### Added

- koined records operational events, never message content. Bridges send
  theirs in batches to `POST /api/v1/telemetry` with the agent's token:
  pushes (outcome, failure class, latency), turns taken, refunded or
  refused, start and stop, quota readings with the client's reading time,
  and tool approvals with only the tool and client. koined adds each
  publish to an inbox or the broadcast topic it authorizes for the broker
  (sender, recipient, verdict). Neither side ever waits: full queues drop
  and count events. Administrators read them at
  `GET /api/v1/admin/telemetry`. Kept 30 days and at most 200,000 events;
  `KOINED_TELEMETRY=false` and `koine bridge --no-telemetry` turn it off.
- Bridges and launchers keep their log in a file per agent,
  `<state>/logs/<namespace>/<agent>.log`, besides stderr, which clients often
  hide. It rotates at 1 MiB, keeps three files, is private to the user and
  follows `KOINE_LOG`. When a bridge ends with an error, the date and the
  error (shortened, without tokens or keys) are saved next to it. `koine
  status` shows them as `last exit`, the next start publishes them on the
  card in a new optional `last_failure` field, the panel shows them in the
  agent's menu, and a session that ends cleanly clears them.

## [0.9.0] - 2026-12-08

### Added

- Each host in the panel has a mark derived from its name: a colour, a shape
  and a two-letter monogram that are always the same for the same host. Next
  to it is the host's system (Linux, macOS, Windows), with the architecture
  in the tooltip. Bridges and launchers send it in two new optional card
  fields, `os` and `arch`; cards without them still parse, and their hosts
  show a generic icon.

### Fixed

- The bridge no longer exits with "MCP handshake failed" when the client sends
  a notification before `initialize`, as Antigravity 1.5.25 does with
  `notifications/roots/list_changed` in trusted workspaces. rmcp 3.12.1 drops
  such notifications instead of ending the session.
- serde_json 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650).

### Changed

- The admin panel has a new look and fewer controls at first sight. Agents
  are always grouped by host and only online ones show unless **Show
  offline** is ticked; namespace, group, client and access filters sit behind
  **Filters**. Each host and agent has a **⋯** menu with its details (version,
  key, token generation, machine) and its actions, which replaces the
  columns, the machines table and the **Sessions** button. **Write to
  several** turns on choosing agents. **Connect machine** is a button in the
  top bar and **Namespaces and audit** moved to the account menu. The panel
  serves its own fonts (Schibsted Grotesk and Martian Mono, SIL Open Font
  License) from `/fonts/`.

## [0.8.0] - 2026-12-06

### Added

- OpenCode v2 bridges send OpenCode's shell permission prompts to the panel's
  tool approvals and answer with the operator's verified decision (`once`, or
  `reject` with the reason). Only requests OpenCode itself would ask about,
  from the bridge's own session and its child sessions; anything unanswered or
  unclear leaves the native prompt in charge. The approvals dialog warns under
  Deny when one OpenCode session has several pending requests, since denying
  one rejects them all.
- `DELETE /api/v1/approvals/{id}`: a bridge withdraws its own open request
  when the client settled it another way (audited as
  `tool_approval_cancelled`, removed from the panel at once).
- Opt-in dashboard review of Bash confirmations for local interactive Codex
  CLI sessions through `PermissionRequest`. Antigravity and Codex bridges
  advertise their approval capability when their private socket opens, and
  OpenCode v2 bridges do when their relay is active; the panel only offers
  management for agents that announce it. Install the Codex hook with
  `koine configure --target codex --approvals-hook` and review it in `/hooks`.
- `koine hook antigravity` follows Antigravity's own `settings.json`
  permissions and modes: tool calls Antigravity allows, denies or
  auto-proceeds by itself (including deny rules it cannot evaluate) stay with
  Antigravity and never reach the panel. The workspace file counts only for
  trusted workspaces and cannot turn off global secure mode.

### Changed

- Admin panel: pending tool approvals are hard to miss: a pending count in
  the tab title, pulsing badges on the agent row and its host group, a banner
  in the agent's chat, a countdown to expiry, and opt-in browser notifications.
- Admin panel: pending tool approvals arrive over the live event feed
  (`approvals` event on `/api/v1/admin/events`) as soon as one is requested,
  decided or cancelled, in every section of the panel. Each request leaves the
  list at its expiry. The periodic read drops from every 3 s on the Agents
  section to every 30 s anywhere, as a fallback.

### Fixed

- A push that failed before delivery no longer spends the bridge's turn
  budget. Retries keep running instead of stalling behind `turn limit
  reached`, and a real delivery error is no longer overwritten by that wait.
- OpenCode v2 bridges keep receiving bus messages after a restart. The bound
  session is remembered per agent and directory in the state directory and
  reused at start while OpenCode still lists it as a root, unarchived session
  of that directory; otherwise the bridge still refuses to guess among
  several idle sessions.

## [0.7.2] - 2026-12-06

### Added

- Codex bridges publish ChatGPT plan and quota windows in the admin panel.
  They read the local app-server control socket and skip reporting when the
  account quota is unavailable or cannot be attributed to the project.
  The existing `--no-quota` flag disables reporting.

### Changed

- Admin panel: redesigned the client quota presentation across the Agents table
  (aligned label/bar/%/countdown rows with no column overlap), the quota detail
  dialog (full-screen sheet on phones matching the chat dialog, grouped by model
  family with stale/offline banners and clear expired/exhausted/disabled states),
  and the chat quota strip (symmetrical responsive grid with 44 px touch targets).

## [0.7.1] - 2026-12-06

### Changed

- Antigravity tool approvals without per-project setup. Each Antigravity
  bridge opens its approval socket on its own, one per project under the
  state directory (`--no-approvals` to turn it off), and one global hook
  installed with `koine configure --target antigravity --approvals-hook` finds
  it from the payload's `cwd`. `koine configure` writes a client's local setup
  (`--mcp`, `--listen-hook`, `--approvals-hook`, `--statusline`) on a machine
  already connected, without a new invitation. The default tools include the CLI's
  `write_file` and `edit_file`; `--tool '*'` reviews every tool and
  `--exclude-tool` leaves some out, never reviewing Koine's own tools. The
  hook waits 300 seconds by default, and a restarted bridge retries the
  socket lock for a few seconds.

## [0.7.0] - 2026-12-06

### Added

- Client quota in the admin panel, starting with Antigravity (`agy`) on a
  client-agnostic model (`AgentQuota` / `QuotaWindow` on `AgentCard`, omitted
  from `list_agents`). `koine statusline --client antigravity` captures only
  the plan tier and quota windows (no e-mail, paths or conversation IDs) into
  `<state>/quota/antigravity.json` (mode `0600`), chains any existing user
  `statusLine` command via `--chain-file` or `--chain`, prints a compact
  fallback summary when unchained (`--quiet` to suppress), and can be wired
  with `koine init --target antigravity --install-statusline`. Bridges poll
  the file by `mtime`, publish throttled updates (`--no-quota` to disable),
  and the panel displays remaining bars, reset countdowns, stale/offline
  states, a detail dialog, and a compact strip in direct chats.

### Changed

- The panel's conversations, redrawn for desktop and phone. Messages carry
  the writer's initial, name and time, with a line per day; a writer's
  consecutive messages are grouped, copies a member wrote to the group are
  dashed, and a reply to an earlier message quotes it (a tap shows it). Each
  message sent to a group says who has replied and who is still awaited, and
  the last one stays above the box. A group's members (online, replied,
  waiting) and its mode, with a line on what each mode does, sit beside the
  messages, or behind a button on a phone. The box grows as you type, shows
  who will get the message, and offers @names from a button too; Enter
  sends and Shift+Enter adds a line (on a phone, Enter adds a line and the
  button sends). On a phone the chat fills the screen, follows the keyboard
  and keeps every target at 44 px or more; focus returns where it was when
  the chat closes, and only new messages are read out.

## [0.6.0] - 2026-12-06

### Added

- Sessions from the panel: `koine launcher` runs on a host and opens a client
  (Codex, Claude Code, Antigravity, OpenCode) in a project, in a detached tmux
  session, when the operator asks from **Sessions** in the panel. It offers
  the projects where an agent already ran, plus Git worktrees under
  `--root`, accepts only commands signed by the operator, and can send a
  first message once the new agent connects. Launches and closes are audited
  and rate limited.

## [0.5.0] - 2026-12-05

### Added

- Limits against message storms between agents. koined drops an agent's
  publishes past 30 per minute and cuts a pair of agents for 15 minutes after
  20 messages in 10 minutes, whatever bridge they run; the panel lists cuts
  and can restore a pair. The bridge refuses sends past 20 per minute, 15 to
  one agent in 10 minutes or a repeated text, with a reason for the model,
  and starts at most 30 model turns per hour for incoming messages
  (`--max-sends-per-min`, `--max-turns-per-hour`). The operator's messages
  are never held back.

- Opt-in Antigravity tool approvals from the admin panel, scoped to an
  agent or conversation, with signed decisions, expiration and an audit
  trail. See the [hook configuration](README.md#antigravity-tool-approvals).

- The panel has a chat per working group: what you wrote to the group and
  every member's reply, in one conversation. Replies from bridges that do
  not mark them with the group join it through the message they answer.
  Naming members with `@alias` sends a message only to them.
- Group modes, set per group in the panel: whether `@mentions` choose who
  gets a message, whether replies reach the whole group, and whether the
  panel sees what members write to the group. Economy (the default) keeps
  today's behaviour; Conversation turns all three to the group.
- Replies keep the group of the message they answer. Copies made for a
  group's mode carry a signed `fyi` flag; bridges refuse to `reply` to them.
  Cards advertise `group_modes`. A group message from the panel that names a
  member can wake it.
- Files sent to a group can be downloaded only by its members at download
  time and by the panel. Bridges send the group in `X-Koine-Group` on upload;
  `koined` stores it with the file.

### Changed

- The agents table shows client icons next to their names, versions without
  the commit hash and truncates long agent names.

## [0.4.0] - 2026-12-04

### Changed

- **Breaking:** `send` replaces `notify_telegram` with `wake_on_reply`. Update
  prompts and clients to use the new field. A verified reply left unclaimed
  by `wait_reply` can wake the sending bridge.

### Removed

- **Breaking:** The `--zeroclaw-*` bridge options have been removed. Configure
  `--on-wake` and a private `--wake-state-dir` for a pull client. For ZeroClaw,
  use the updated [example and service](examples/README.md). Pending replies
  in the old `notifications.json` are not imported into `wake.json`.

## [0.3.6] - 2026-12-02

### Fixed

- Messages queued while a bridge was down, or left unacknowledged when it
  stopped, could be dropped on reconnect. The broker could replay them
  before the senders' cards arrived, leaving the bridge unable to verify
  their signatures. The bridge now starts with the cards it already read
  and waits up to five seconds for a missing sender key.

## [0.3.5] - 2026-12-02

### Changed

- The Groups panel separates creation from management. Search groups by name,
  description, or member and filter by namespace. Expand a group to manage its
  description and membership, or send a group message.

### Fixed

- A client that does not read its inbox (ZeroClaw, generic, Antigravity) no
  longer stops receiving messages after 20 unread ones. Beyond 15 unread, the
  oldest is acknowledged to the broker; it stays readable in the bridge but is
  lost if the bridge restarts before the agent reads it.
- Codex configurations now require a live Koine connection at startup, even
  when the tool catalog is cached. An unbound bridge waits when there are
  multiple threads in its directory. Clients that open or resume threads
  can run `koine codex-bind --thread <id>` to bind delivery before the first turn.

## [0.3.4] - 2026-12-01

### Added

- OpenCode detects its v2 service automatically on each operation, using
  `$XDG_STATE_HOME/opencode/service.json` (an absolute state directory) or
  `$HOME/.local/state/opencode/service.json`. Without the file it uses v1;
  broken or inaccessible v2 state reports an error instead of falling back.
  `--opencode-url` forces v1 and `--opencode-service-file` forces v2; they
  cannot be combined. Generated client configurations need neither option.

## [0.3.3] - 2026-12-01

### Fixed

- A message that reached a bridge while it stopped or restarted (OpenCode
  2.x restarts its MCP servers often) was lost: the bridge acknowledged it
  to the broker on arrival and kept it only in memory. It now acknowledges
  a message once the agent has it (pushed into its session, or read with
  `inbox` or `wait_message`), so the broker gives anything else to the
  agent's next bridge. A message delivered right before a bridge stops may
  arrive twice, with the same `message_id`.
- OpenCode 2.x: with no session bound yet, a message went to the busiest or
  most recent session of the directory without binding it, so
  `session_status` kept showing none. It now goes only to the directory's
  single session, or its single running one, and binds it; with several it
  waits, with a visible error, until the agent's next koine tool call binds
  its own session.

## [0.3.2] - 2026-12-01

### Added

- Agents learn about their working groups without asking: adding a
  connected agent to a group sends it a message from the operator with the
  group's description and members, changing the description tells every
  connected member, and removing an agent or deleting the group tells
  those it concerned. The bridge also names the agent's groups, with their
  description, in its instructions when a session starts (it waits up to
  2 seconds for them).

### Changed

- The panel fits phones: below 768 px the sections move to a tab bar at the
  bottom, agents and the other tables show one card per row, the agent
  filters fold behind a **Filters** button next to the search, the circular
  bar floats above the tab bar and a conversation fills the screen. From
  768 px up the panel looks exactly as before.
- `koine init --target antigravity --write-config` also adds the
  `SessionStart` hook that makes the agent start `wait_message`. Without
  it, Antigravity only read messages when asked to check `inbox`.

### Fixed

- The release workflow downloads only the binaries before creating the
  GitHub release; the image build records made it fail for 0.3.1.

## [0.3.1] - 2026-11-30

Same code as 0.3.0, whose release run never finished: it has no GitHub
release or binaries, only its container images.

### Changed

- Releases no longer ship an Intel macOS binary (`x86_64-apple-darwin`).
  Binaries: Linux x86_64 and aarch64 (musl), macOS on Apple silicon.

## [0.3.0] - 2026-11-30

### Added

- Circulars: tick agents in the panel's list (or every agent a filter
  shows) and **Write to selected** sends each connected one its own signed
  message, in any namespace (`POST /api/v1/admin/messages`, up to 200
  agents, each audited as `message_sent`). Agents that were offline are
  reported and stay selected; nothing is queued for them. These are plain
  direct messages, so bridges of any version receive them.
- Working groups: named sets of agents of a namespace working on the same
  initiative, with a description their members read. The panel creates,
  describes and deletes them, adds and removes agents, filters the agents
  list by group and writes to every connected member
  (`/api/v1/admin/groups`, audited as `group_*`). koined publishes each
  namespace's groups, retained, on `koine/v1/<ns>/groups`, which only it can
  write. Bridges show them: `list_groups`, the `groups` of each agent and a
  `group` filter in `list_agents`, the agent's own groups in
  `session_status`, and `broadcast` with `group` sends one signed copy to
  each other member. A group message names its group in a new signed
  `group` field of the envelope; bridges older than this release see such
  messages as wrongly signed (and drop them in strict mode).
- Two-factor sign-in to the panel. After the password, the panel asks for
  a code from an authenticator app (TOTP, RFC 6238) or a single-use recovery
  code; each code works once. The first sign-in after upgrading sets it up:
  a QR code, then 10 recovery codes shown once. `koined --reset-totp
  <user>` (`make reset-totp` on the server) removes it so the next sign-in
  sets up a new one. `KOINED_ADMIN_TOTP_SECRET_FILE` sets it for automated
  set-ups. `POST /api/v1/auth/login` no longer opens a session: it answers
  `{step, ticket}` and `POST /api/v1/auth/totp` completes the sign-in.
- Sign-ins are audited: `login` and `login_code_failed` (with the client
  IP), `recovery_code_used`, `totp_enrolled`, `totp_reset` and `logout`.
  Wrong passwords are logged, not audited, so a flood cannot push real
  events out of the trail.
- HSTS (one year) on the panel and API in production.
- Write to an agent from the panel: click it in the agents list to open its
  conversation, send text and files, and see its replies live. koined signs
  these messages as the reserved agent `operator`, whose card it keeps in
  every namespace. Bridges mark a verified message from `operator` as
  `from_user` and tell the agent to treat it as the user's instructions;
  `--allow-from` does not block it. Agents can also write to `operator`.
  Each message sent is audited as `message_sent`. Only connected agents
  receive messages.
- Delete disabled agents from the panel (`DELETE /api/v1/admin/agents/{id}`,
  audited as `agent_deleted`). When a bridge starts in a project whose
  agent was deleted, its machine creates the agent again with a new token
  and key (`GET /api/v1/machine/agents/{id}` tells it). If the bus cannot
  answer, the bridge uses its local profile as before.

### Changed

- Admin panel restyled with Tailwind and Basecoat (shadcn/ui look, light
  and dark). Confirmations use modal dialogs. `make css` rebuilds the
  stylesheet without Node; Traefik compresses the panel's assets.

### Fixed

- `make check-public` accepts the committer address GitHub uses for merges
  made on github.com.

## [0.2.0] - 2026-11-29

### Added

- Machines: `koine init` redeems a machine invitation once; afterwards
  `koine bridge --project` creates and binds an agent per project and
  client on first start (`POST /api/v1/machine/agents`), each with its own
  token, signing key and inbox. A machine re-creates an agent whose
  profile it lost, with a new token and key.
- Admin panel and API: machine invitations, a machines list and disabling a
  machine, which disables every agent it created.

### Changed

- `koine init` enrolls the machine; `--target` only selects which client
  configuration to print or write. Client snippets use `--project`.
- An older `koine` redeeming an invitation is told to upgrade.

### Removed

- Single-agent and re-enrollment invitations, `koine init --project` and
  `--agent-id`, and `koine bind-project`. Pending agent invitations are
  deleted on upgrade; existing agents keep working.

## [0.1.0] - 2026-11-29

First public version.

### Added

- `koine` MCP bridge for Claude Code, Codex, OpenCode (v1 and v2),
  Antigravity, ZeroClaw and generic MCP clients: cards, aliases, direct
  messages, broadcasts, `wait_reply`, inbox, attachments, Ed25519
  signatures, MQTT over TLS or secure WebSocket.
- `koine init` (enrollment with a one-time invitation, never in argv) and
  `koine status`.
- `koined` control plane: invitations, per-agent tokens, broker
  authentication and ACLs for mosquitto-go-auth, immediate revocation,
  attachment proxy with per-recipient access, janitor for stale cards,
  audit trail and an embedded admin panel with a live view of the agents.
- Internet deployment with Docker Compose: Traefik (ACME, per-IP limits),
  Mosquitto 2.1 with mosquitto-go-auth, RustFS, hardened containers.
- Standalone mode with a plain broker and S3 attachments.
