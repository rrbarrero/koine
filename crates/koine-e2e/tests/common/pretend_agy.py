"""A pretend Antigravity for prompts.rs: it starts koine's bridge as its MCP
server, runs the hooks of ~/.gemini/config/hooks.json and draws its prompts as
1.6.6 does. The test tells it what to call with files in .do/, and reads what
became of each call there.
"""
import glob, json, os, subprocess, sys, termios, threading, time, tty

HOME, CWD = os.environ["HOME"], os.getcwd()
DO = os.path.join(CWD, ".do")
os.makedirs(DO, exist_ok=True)
hooks = json.load(open(HOME + "/.gemini/config/hooks.json"))
log = open(DO + "/bridge.log", "w")
bridge = subprocess.Popen(["koine", "bridge", "--target", "antigravity", "--project"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True, bufsize=1)
with open(DO + "/bridge.pid", "w") as f:
    f.write(str(bridge.pid))
answers, count = {}, [0]

def read_answers():
    for line in bridge.stdout:
        v = json.loads(line)
        if "id" in v:
            answers[v["id"]] = v
threading.Thread(target=read_answers, daemon=True).start()

def rpc(method, params, notify=False):
    count[0] += 1
    v = {"jsonrpc": "2.0", "method": method, "params": params, **({} if notify else {"id": count[0]})}
    bridge.stdin.write(json.dumps(v) + "\n")
    bridge.stdin.flush()
    while not notify and count[0] not in answers:
        time.sleep(0.05)
    return None if notify else answers.pop(count[0])

rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "agy", "version": "1.6.6"}})
rpc("notifications/initialized", {}, True)
if sys.stdin.isatty():
    tty.setcbreak(0)

def draw(lines):
    sys.stdout.write("\x1b[2J\x1b[H" + "\r\n".join([*lines, "", "> "]))
    sys.stdout.flush()

def hook(event, call):
    """Every handler of `event`, one after another; the strictest answer."""
    v = {"hookEventName": event, "conversationId": "c1", "cwd": CWD, "workspacePaths": [CWD], "terminationReason": "NO_TOOL_CALL",
         **({"toolCall": call, "stepIdx": 1, "error": "", "result": ""} if call else {})}
    said = []
    for entry in hooks.values():
        for group in entry.get(event, []):
            for h in group.get("hooks", [group]):
                out = subprocess.run(["sh", "-c", h["command"]], input=json.dumps(v), capture_output=True, text=True).stdout
                said.append(json.loads(out or "{}"))
    order = ["deny", "force_ask", "auto_approve", "allow"]
    return min(said, key=lambda a: order.index(a.get("decision", "allow")), default={})

def menu(lines, options):
    at = 0
    while True:
        draw([*lines, *(f"{'>' if i == at else ' '} {i + 1}. {o}" for i, o in enumerate(options)), "", "\u2191/\u2193 Navigate \u00b7 tab Amend"])
        k = os.read(0, 1)
        if k == b"\n" or k == b"\r":
            return options[at]
        if k == b"\x1b" and os.read(0, 1) in (b"[", b"O"):
            at = max(0, min(len(options) - 1, at + {b"A": -1, b"B": 1}.get(os.read(0, 1), 0)))

def do(job):
    args = {"CommandLine": job["command"], "Cwd": CWD, "BypassSandbox": True} if job["tool"] == "run_command" else {"questions": []}
    call = {"id": job["id"], "name": job["tool"], "args": args}
    said = hook("PreToolUse", call)
    decision = said.get("decision", "allow")
    if decision == "deny":
        if job["tool"] == "ask_question":
            # What a model that follows the reason would do.
            rpc("tools/call", {"name": "send", "arguments": {"to": "operator", "text": job["command"]}})
        return {"hook": said}
    if job.get("asks") or decision == "force_ask":
        chosen = menu(["Command", "Requesting permission for:", "  " + job["command"], "", "Run this command?"],
                      ["Yes, run command", "Yes, and always allow in this conversation for commands that start with 'x'", "No, cancel"])
        if not chosen.startswith("Yes, run"):
            hook("Stop", None)
            return {"hook": said, "chosen": chosen}
    if job.get("menu"):
        menu(["Allow this server?"], ["Once", "Never"])
    draw(["Running"])
    if job["tool"] == "run_command":
        subprocess.run(["sh", "-c", job["command"]])
    hook("PostToolUse", call)
    return {"hook": said, "chosen": "ran"}

draw(["ready"])
while True:
    for path in sorted(glob.glob(DO + "/*.job")):
        with open(path) as f:
            job = json.load(f)
        os.remove(path)
        out = do(job)
        with open(path[:-4] + ".tmp", "w") as f:
            json.dump(out, f)
        os.rename(path[:-4] + ".tmp", path[:-4] + ".out")
        draw(["ready"])
    time.sleep(0.1)
