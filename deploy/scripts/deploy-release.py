#!/usr/bin/python3
"""Deploys a published koined release on the server that pins it by digest.

    deploy-koined X.Y.Z           deploy that release
    deploy-koined --check X.Y.Z   say what it would do, and change nothing

Only koined changes: no other container, volume or image is touched. It stops
before touching anything if the new container would lose a mount, a network
or a variable the running one has, takes a checked copy of the database, and
puts the previous version back if the new one is not right. It never restores
the database: it says where the copy is.

Exit codes: 0 done, or nothing to do; 1 refused, nothing changed; 2 wrong
usage; 3 failed, and the previous version is back; 4 failed, and koined needs
a person.

KOINE_ROOT and KOINE_BACKUPS replace ~/koine and ~/koine-backups. Python 3.10
standard library, git and Docker with Compose.
"""

from __future__ import annotations

import sys

if sys.version_info < (3, 9):
    sys.exit("deploy-koined needs Python 3.10 or later")

import fcntl
import hashlib
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

VERSION = re.compile(r"(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}")
ANSI = re.compile(r"\x1b\[[0-9;]*m")
COMPOSE_STEP = re.compile(r"\s*(?:\S\s+)?(Container|Network|Volume|Image)\s+\S+\s+[A-Z]\w+\s*$")
PUSH_VARIABLE = "KOINED_FCM_KEY_FILE"
SERVICE = "koined"
MIB = 1024 * 1024


@dataclass
class Settings:
    """Where things are. Tests replace what they cannot have."""

    root: Path
    backups: Path
    image: str = "ghcr.io/rrbarrero/koine-koined"
    repository: str = "https://github.com/rrbarrero/koine.git"
    releases: str = "https://api.github.com/repos/rrbarrero/koine/releases/tags/"
    site: str = "https://{domain}/"
    wait: int = 120
    settle: float = 10
    site_wait: float = 60

    @property
    def deploy(self) -> Path:
        return self.root / "deploy"

    @property
    def pin_file(self) -> Path:
        return self.deploy / "docker-compose.ser5.yml"

    @property
    def push_file(self) -> Path:
        return self.deploy / "docker-compose.push.yml"

    @property
    def env_file(self) -> Path:
        return self.deploy / ".env"

    @property
    def push_key(self) -> Path:
        return self.deploy / "secrets" / "fcm_key"


class Refused(Exception):
    """Something is not as it should be."""


class Interrupted(BaseException):
    """A signal asked to stop."""


# ---------- pure parts ----------


def parse_args(argv: list[str]) -> tuple[bool, str]:
    check = argv[:1] == ["--check"]
    rest = argv[1:] if check else argv
    if len(rest) != 1 or not VERSION.fullmatch(rest[0]):
        raise ValueError("usage: deploy-koined [--check] X.Y.Z")
    return check, rest[0]


def version_key(version: str) -> tuple[int, ...]:
    if not VERSION.fullmatch(version or ""):
        raise Refused(f"cannot tell which version is running ({version or 'no label'})")
    return tuple(int(part) for part in version.split("."))


def _pins(text: str, image: str) -> list[re.Match]:
    line = rf"^([ \t]*image:[ \t]*([\"']?){re.escape(image)}@)(sha256:[0-9a-f]{{64}})(\2[ \t]*(?:#.*)?)$"
    return list(re.finditer(line, text, re.MULTILINE))


def pinned(text: str, image: str) -> str:
    """The digest the compose file pins; exactly one line must do it."""
    found = _pins(text, image)
    if len(found) != 1:
        raise Refused(f"expected one `image: {image}@sha256:…` line in the ser5 file, found {len(found)}")
    return found[0].group(3)


def with_pin(text: str, image: str, digest: str) -> str:
    if not DIGEST.fullmatch(digest):
        raise Refused("that is not an image digest")
    pinned(text, image)
    at = _pins(text, image)[0]
    return text[: at.start(3)] + digest + text[at.end(3) :]


def env_value(text: str, name: str) -> str:
    """The last value of `name` in an env file."""
    value = ""
    for line in text.splitlines():
        key, sep, rest = line.strip().removeprefix("export ").partition("=")
        if sep and key.strip() == name:
            rest = rest.strip()
            if len(rest) > 1 and rest[0] == rest[-1] and rest[0] in "\"'":
                rest = rest[1:-1]
            value = rest
    return value


@dataclass
class Shape:
    """What a container has: names only, never a value."""

    networks: set[str] = field(default_factory=set)
    mounts: dict[str, str] = field(default_factory=dict)
    variables: set[str] = field(default_factory=set)

    def to_json(self) -> dict:
        return {
            "networks": sorted(self.networks),
            "mounts": self.mounts,
            "variables": sorted(self.variables),
        }

    @classmethod
    def from_json(cls, data: dict) -> Shape:
        return cls(set(data["networks"]), dict(data["mounts"]), set(data["variables"]))


def _names(environment: list[str] | None) -> set[str]:
    return {entry.partition("=")[0] for entry in environment or []}


def shape_of_container(info: dict) -> Shape:
    """From `docker inspect`."""
    mounts = {}
    for m in info.get("Mounts") or []:
        what = m.get("Name") if m["Type"] == "volume" else m.get("Source", "")
        # Docker Desktop shows the host's paths under this one.
        mounts[m["Destination"]] = f"{m['Type']} {(what or '').removeprefix('/host_mnt')}"
    for target in (info.get("HostConfig") or {}).get("Tmpfs") or {}:
        mounts[target] = "tmpfs "
    return Shape(
        set((info["NetworkSettings"].get("Networks") or {}).keys()),
        mounts,
        _names(info["Config"].get("Env")),
    )


def shape_of_config(config: dict, image_environment: list[str] | None) -> Shape:
    """From `docker compose config --format json` and the image's variables."""
    service = config["services"][SERVICE]
    networks = {
        (config.get("networks", {}).get(key) or {}).get("name", key)
        for key in service.get("networks") or {}
    }
    mounts = {}
    for v in service.get("volumes") or []:
        kind, source = v["type"], v.get("source", "")
        if kind == "volume" and source:
            source = (config.get("volumes", {}).get(source) or {}).get("name", source)
        mounts[v["target"]] = f"{kind} {source}"
    for section, base in (("secrets", "/run/secrets/"), ("configs", "/")):
        for entry in service.get(section) or []:
            source = entry["source"]
            target = entry.get("target") or source
            if not target.startswith("/"):
                target = base + target
            file = (config.get(section, {}).get(source) or {}).get("file", "")
            mounts[target] = f"bind {file}"
    tmpfs = service.get("tmpfs") or []
    for entry in [tmpfs] if isinstance(tmpfs, str) else tmpfs:
        mounts[entry.partition(":")[0]] = "tmpfs "
    environment = service.get("environment") or {}
    return Shape(networks, mounts, set(environment) | _names(image_environment))


def lost(before: Shape, after: Shape) -> list[str]:
    """What `before` has and `after` does not, for a person to read."""
    out = [f"network {n}" for n in sorted(before.networks - after.networks)]
    for target, what in sorted(before.mounts.items()):
        if target not in after.mounts:
            out.append(f"mount {target}")
        elif after.mounts[target] != what:
            out.append(f"mount {target} (it was {what.strip()}, it would be {after.mounts[target].strip()})")
    out += [f"variable {v}" for v in sorted(before.variables - after.variables)]
    return out


def gained(before: Shape, after: Shape) -> list[str]:
    out = [f"network {n}" for n in sorted(after.networks - before.networks)]
    out += [f"mount {m}" for m in sorted(after.mounts.keys() - before.mounts.keys())]
    out += [f"variable {v}" for v in sorted(after.variables - before.variables)]
    return out


def hidden(text: str, secrets: set[str]) -> str:
    """`text` without the values in `secrets`."""
    for value in sorted(secrets, key=len, reverse=True):
        text = text.replace(value, "***")
    return text


def bad_log_lines(log: str, push: bool) -> list[str]:
    """Lines of a koined log that say it is not right."""
    bad = []
    for raw in log.splitlines():
        line = ANSI.sub("", raw)
        if re.search(r"(^|\s)ERROR\s", line) or "panicked at" in line:
            bad.append(line)
        elif push and f"{PUSH_VARIABLE} not set" in line:
            bad.append(line)
    return bad


def others_touched(plan: str, container: str) -> list[str]:
    """Lines of a Compose dry run about something that exists, other than
    koined's container, that would change."""
    out = []
    seen = False
    for raw in plan.splitlines():
        line = ANSI.sub("", raw).strip()
        line = re.sub(r"^DRY-RUN MODE -\s*", "", line)
        m = re.match(r"(?:\S\s+)?(Container|Network|Volume)\s+(\S+)\s+(\w+)", line)
        if not m:
            continue
        kind, name, action = m.groups()
        if kind == "Container":
            # While it is replaced, its name carries a prefix.
            if name.strip('"') == container or name.strip('"').endswith(f"_{container}"):
                seen = True
                continue
            if action not in {"Running", "Healthy", "Waiting", "Exited"}:
                out.append(f"{kind} {name} {action}")
        elif action not in {"Creating", "Created"}:
            out.append(f"{kind} {name} {action}")
    if not seen:
        # Another way of saying it could hide anything.
        raise Refused("cannot read what Compose would do: its dry run does not mention koined")
    return out


def free_name(folder: Path, stem: str, suffix: str) -> Path:
    path = folder / f"{stem}{suffix}"
    n = 2
    while path.exists():
        path = folder / f"{stem}-{n}{suffix}"
        n += 1
    return path


# ---------- the deployment ----------


class Deployment:
    def __init__(self, settings: Settings, version: str, check: bool):
        self.s = settings
        self.version = version
        self.check = check
        self.started = time.monotonic()
        self.secrets: set[str] = set()
        self.quarantine: dict[str, str] = {}
        self.deaf = False
        self.lock_file = None

    # ----- talking and running -----

    def say(self, text: str) -> None:
        line = f"[{time.monotonic() - self.started:4.0f}s] {text}"
        try:
            print(line, flush=True)
        except (OSError, ValueError):
            # Whoever was reading is gone: that must not stop anything.
            sys.stdout = open(os.devnull, "w")

    def on_signal(self, number, _frame) -> None:
        if self.deaf:
            return
        self.deaf = True
        raise Interrupted(signal.Signals(number).name)

    @staticmethod
    def environment(extra: dict[str, str]) -> dict[str, str]:
        # Nothing else: a variable of the shell would win over deploy/.env.
        keep = ("PATH", "HOME", "USER", "LOGNAME", "LANG", "TMPDIR", "XDG_RUNTIME_DIR",
                "DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_CONFIG")
        env = {k: os.environ[k] for k in keep if k in os.environ}
        return {**env, "GIT_TERMINAL_PROMPT": "0", "LC_ALL": "C", **extra}

    def run(self, *command: str, timeout: float = 30, env: dict[str, str] | None = None,
            both: bool = False, may_fail: bool = False, what: str = "") -> str:
        """Runs a command and returns its output. Its errors never carry a
        known secret."""
        what = what or " ".join(command[:2])
        process = subprocess.Popen(
            command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT if both else subprocess.PIPE,
            text=True, errors="replace", env=self.environment(env or {}),
            # A Ctrl-C is for this script, which decides what to do.
            start_new_session=True,
            # If this script is killed, the lock lasts as long as what it
            # was running, so nobody puts things back under it.
            pass_fds=(self.lock_file.fileno(),) if self.lock_file else (),
        )
        began = time.monotonic()
        try:
            while True:
                left = began + timeout - time.monotonic()
                try:
                    out, err = process.communicate(timeout=max(0.1, min(20, left)))
                    break
                except subprocess.TimeoutExpired:
                    spent = time.monotonic() - began
                    if spent >= timeout:
                        raise Refused(f"`{what}` did not end in {timeout:.0f} s") from None
                    self.say(f"  … still on `{what}`, {spent:.0f} s")
        except BaseException:
            self.kill(process)
            raise
        if process.returncode and not may_fail:
            said = hidden(ANSI.sub("", err or out or ""), self.secrets).strip().splitlines()
            # Compose tells each step it took before what went wrong.
            told = [line.strip() for line in said if not COMPOSE_STEP.match(line)]
            raise Refused(f"`{what}` failed ({process.returncode}): " + ("\n  ".join(told[-6:]) or "no message"))
        return out

    @staticmethod
    def kill(process: subprocess.Popen) -> None:
        for number, patience in ((signal.SIGTERM, 5), (signal.SIGKILL, 5)):
            try:
                os.killpg(process.pid, number)
            except (ProcessLookupError, PermissionError):
                pass
            try:
                process.communicate(timeout=patience)
                return
            except (subprocess.TimeoutExpired, ValueError, OSError):
                continue

    def git(self, *args: str, timeout: float = 30, env: dict[str, str] | None = None, may_fail: bool = False) -> str:
        options = ("--no-optional-locks", "-c", "core.hooksPath=/dev/null", "-c", "gc.auto=0", "-c", "maintenance.auto=false")
        return self.run("git", "-C", str(self.s.root), *options, *args, timeout=timeout, env=env, may_fail=may_fail,
                        what=f"git {args[0]}").strip()

    def compose(self, files: list[Path], *args: str, timeout: float = 60, both: bool = False) -> str:
        chosen = [part for f in files for part in ("-f", str(f))]
        return self.run("docker", "compose", *chosen, "--project-directory", str(self.s.deploy),
                        "--env-file", str(self.s.env_file), *args, timeout=timeout, both=both,
                        what=f"docker compose {next(a for a in args if not a.startswith('-'))}")

    def inspect(self, kind: str, name: str) -> dict:
        return json.loads(self.run("docker", kind, "inspect", name))[0]

    def fetch(self, url: str, timeout: float = 20) -> tuple[int, bytes]:
        request = urllib.request.Request(url, headers={"User-Agent": "koine-deploy"})
        try:
            with urllib.request.urlopen(request, timeout=timeout) as answer:
                return answer.status, answer.read(4 * MIB)
        except urllib.error.HTTPError as e:
            return e.code, b""

    # ----- koined as it is -----

    def container(self) -> dict | None:
        """koined's container of this project, running or not."""
        ids = self.run(
            "docker", "ps", "-aq", "--no-trunc",
            "--filter", f"label=com.docker.compose.project={self.project}",
            "--filter", f"label=com.docker.compose.service={SERVICE}",
            "--filter", "label=com.docker.compose.oneoff=False",
        ).split()
        if len(ids) > 1:
            raise Refused(f"there are {len(ids)} koined containers in the project {self.project}")
        return self.inspect("container", ids[0]) if ids else None

    @staticmethod
    def healthy(info: dict | None) -> bool:
        state = (info or {}).get("State") or {}
        return state.get("Status") == "running" and (state.get("Health") or {}).get("Status") == "healthy"

    @staticmethod
    def running_version(info: dict) -> str:
        return (info["Config"].get("Labels") or {}).get("org.opencontainers.image.version", "")

    def has_digest(self, info: dict, digest: str) -> bool:
        wanted = f"{self.s.image}@{digest}"
        if info["Config"]["Image"] == wanted:
            return True
        return wanted in (self.inspect("image", info["Image"]).get("RepoDigests") or [])

    def learn_secrets(self, config: dict, info: dict | None) -> None:
        """Remembers every value that must not show, if a command prints it."""
        values = [line.partition("=")[2] for line in self.s.env_file.read_text().splitlines()]
        for service in config.get("services", {}).values():
            values += [str(v) for v in (service.get("environment") or {}).values()]
        values += [e.partition("=")[2] for e in ((info or {}).get("Config") or {}).get("Env") or []]
        values = [v.strip().strip("\"'") for v in values]
        # A path says where a secret is, not what it is, and it is needed to
        # understand an error.
        self.secrets |= {v for v in values if len(v) >= 6 and not v.startswith("/")}

    # ----- 1 and 2: checks -----

    def files(self, push: bool) -> list[Path]:
        return [self.s.pin_file, self.s.push_file] if push else [self.s.pin_file]

    def look_around(self) -> None:
        for path in (self.s.root / ".git", self.s.pin_file, self.s.env_file):
            if not path.exists():
                raise Refused(f"{path} does not exist")
        for tool in ("git", "docker"):
            if not shutil.which(tool):
                raise Refused(f"{tool} is not installed")
        self.git_dir = Path(self.git("rev-parse", "--absolute-git-dir"))
        self.journal_file = self.git_dir / "deploy-koined.json"

    def lock(self):
        path = self.git_dir / "deploy-koined.lock"
        if self.check and not path.exists():
            return None
        handle = open(path, "r" if self.check else "a")
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Refused("another deployment is running") from None
        return handle

    def read_project(self) -> None:
        self.learn_secrets({}, None)
        config = json.loads(self.compose([self.s.pin_file], "config", "--format", "json"))
        self.project = config["name"]
        self.learn_secrets(config, None)
        if SERVICE not in config["services"]:
            raise Refused("the ser5 file has no koined")

    def release(self) -> None:
        self.say(f"1/8 Looking for the release v{self.version}")
        try:
            status, body = self.fetch(f"{self.s.releases}v{self.version}")
        except OSError as e:
            raise Refused(f"cannot ask GitHub for the release: {e}") from None
        if status == 404:
            raise Refused(f"there is no published release v{self.version}")
        if status != 200:
            raise Refused(f"GitHub answered {status} when asked for the release")
        data = json.loads(body)
        if data.get("tag_name") != f"v{self.version}" or data.get("draft") or data.get("prerelease"):
            raise Refused(f"v{self.version} is a draft or a prerelease")
        tag = f"refs/tags/v{self.version}"
        refs = dict(
            reversed(line.split("\t"))
            for line in self.run("git", "ls-remote", self.s.repository, tag, f"{tag}^{{}}", timeout=60).splitlines()
        )
        self.commit = refs.get(f"{tag}^{{}}") or refs.get(tag) or ""
        if not COMMIT.fullmatch(self.commit):
            raise Refused(f"the tag v{self.version} is not in the repository")

    def running(self) -> None:
        self.say("2/8 Checking the running koined, the checkout and the disk")
        info = self.container()
        if info is None:
            raise Refused(f"the project {self.project} has no koined")
        if not self.healthy(info):
            raise Refused("koined is not running and healthy: look at it before deploying")
        self.old = info
        self.old_shape = shape_of_container(info)
        self.old_version = self.running_version(info)
        if version_key(self.version) < version_key(self.old_version):
            raise Refused(f"{self.old_version} is running: going back to {self.version} is not done here, "
                          "because the older version may not know the database")
        self.pin_text = self.s.pin_file.read_text()
        self.old_digest = pinned(self.pin_text, self.s.image)
        if self.git("status", "--porcelain", "--untracked-files=no"):
            raise Refused("the checkout has changes in tracked files")
        self.head = self.git("rev-parse", "HEAD")

    def disk(self) -> None:
        listed = self.run("docker", "exec", self.old["Id"], "du", "-sk", "/data", timeout=20)
        size = int(listed.split()[0]) * 1024
        folder = self.s.backups
        while not folder.exists():
            folder = folder.parent
        need = 3 * size + 512 * MIB
        free = shutil.disk_usage(folder).free
        if free < need:
            raise Refused(f"only {free // MIB} MiB free for the backup, and it takes {need // MIB} MiB to be safe")
        self.say(f"  koined {self.old_version} healthy, {size // MIB} MiB of data, {free // MIB} MiB free")

    def pull(self) -> None:
        name = f"{self.s.image}:{self.version}"
        self.say(f"3/8 Pulling {name}")
        self.run("docker", "pull", "--quiet", name, timeout=600)
        info = self.inspect("image", name)
        digests = [d.partition("@")[2] for d in info.get("RepoDigests") or [] if d.startswith(f"{self.s.image}@")]
        if len(digests) != 1 or not DIGEST.fullmatch(digests[0]):
            raise Refused(f"cannot tell the digest of {name}")
        self.digest = digests[0]
        labels = info["Config"].get("Labels") or {}
        if labels.get("org.opencontainers.image.revision") != self.commit:
            raise Refused(f"the image {self.version} was not built from the commit of the tag v{self.version}")
        if labels.get("org.opencontainers.image.version") != self.version:
            raise Refused(f"the image {name} says it is another version")
        self.image_environment = info["Config"].get("Env")
        self.say(f"  {self.digest}, built from {self.commit[:12]}")

    # ----- 3 and 4: the plan -----

    def borrow_release(self, folder: Path) -> None:
        """Reads the release's commit without writing in the checkout: what
        it brings goes to `folder`."""
        objects = folder / "objects"
        objects.mkdir()
        own = self.git("rev-parse", "--path-format=absolute", "--git-path", "objects")
        self.quarantine = {"GIT_OBJECT_DIRECTORY": str(objects), "GIT_ALTERNATE_OBJECT_DIRECTORIES": own}
        self.git("fetch", "--quiet", "--no-tags", "--no-write-fetch-head", self.s.repository,
                 f"refs/tags/v{self.version}", timeout=180, env=self.quarantine)
        common = self.git("merge-base", self.head, self.commit, env=self.quarantine, may_fail=True)
        if common != self.head:
            raise Refused(f"the checkout ({self.head[:12]}) has commits that v{self.version} does not: "
                          "it cannot fast-forward")

    def plan(self) -> bool:
        """Works out the new koined. False: there is nothing to do."""
        self.say("4/8 Working out what the new koined will have")
        self.push = self.s.push_key.exists()
        with tempfile.TemporaryDirectory(prefix="deploy-koined-") as name:
            folder = Path(name)
            self.borrow_release(folder)
            files = [folder / "ser5.yml"]
            files[0].write_text(with_pin(self.pin_text, self.s.image, self.digest))
            if self.push:
                path = "deploy/docker-compose.push.yml"
                if not self.git("ls-tree", self.commit, "--", path, env=self.quarantine):
                    raise Refused(f"there is a notifications key, but v{self.version} has no {path}")
                files.append(folder / "push.yml")
                files[1].write_text(self.git("show", f"{self.commit}:{path}", env=self.quarantine) + "\n")
            config = json.loads(self.compose(files, "config", "--format", "json"))
            self.learn_secrets(config, self.old)
            self.new_shape = shape_of_config(config, self.image_environment)
            changed = self.git("diff", "--name-only", self.head, self.commit, "--", "deploy", env=self.quarantine)
            missing = lost(self.old_shape, self.new_shape)
            if missing:
                raise Refused("the new koined would lose what the running one has:\n  - " + "\n  - ".join(missing)
                              + "\nLook at deploy/docker-compose.ser5.yml, "
                                "deploy/docker-compose.push.yml and deploy/secrets.")
            if self.push and PUSH_VARIABLE not in self.new_shape.variables:
                raise Refused(f"there is a notifications key, but koined would not get {PUSH_VARIABLE}")
            dry = self.compose(files, "--dry-run", "up", "-d", "--no-deps", "--no-build", SERVICE, both=True)
            touched = others_touched(dry, self.old["Name"].lstrip("/"))
            if touched:
                raise Refused("Compose would also touch:\n  - " + "\n  - ".join(touched))
        new = gained(self.old_shape, self.new_shape)
        same = self.has_digest(self.old, self.digest)
        if same and not new and self.old_digest == self.digest:
            self.say(f"koined {self.version} is already running with everything it should have. Nothing to do.")
            if self.head != self.commit:
                self.say(f"  Note: the checkout is at {self.head[:12]}, not at v{self.version}.")
            return False
        self.say(f"  koined {self.old_version} -> {self.version}, notifications {'on' if self.push else 'off'}")
        self.say(f"  networks: {', '.join(sorted(self.new_shape.networks))}")
        self.say(f"  mounts: {', '.join(sorted(self.new_shape.mounts))}")
        self.say(f"  variables: {len(self.new_shape.variables)}, by name; none is lost")
        self.say(f"  new: {', '.join(new) or 'nothing'}")
        scripts = ("deploy/scripts/", "deploy/docker-compose.push.yml", "deploy/koined/")
        others = [f for f in changed.splitlines() if not f.startswith(scripts)]
        if others:
            self.say(f"  Note: v{self.version} also changes {', '.join(others)}; only koined is deployed.")
        return True

    def ask_site(self) -> int | None:
        """The status the public address answers with; None: no connection."""
        domain = env_value(self.s.env_file.read_text(), "KOINE_DOMAIN")
        if not domain:
            raise Refused("KOINE_DOMAIN is not in deploy/.env")
        try:
            return self.fetch(self.s.site.format(domain=domain), timeout=10)[0]
        except (OSError, ValueError):
            return None

    def site_before(self) -> None:
        if (problem := self.site_problem(10)) is not None:
            raise Refused(f"before deploying, the public address {problem}")

    # ----- 5 to 8: the change -----

    def write_journal(self, **more) -> None:
        """What is needed to put things back, on disk before any change: the
        next run finds it if this one is killed."""
        self.journal.update(more)
        self.write(self.journal_file, json.dumps(self.journal, indent=1))

    @staticmethod
    def write(path: Path, text: str, mode: int = 0o600) -> None:
        """Replaces `path` in one step."""
        handle, name = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
        try:
            with os.fdopen(handle, "w") as f:
                f.write(text)
                f.flush()
                os.fsync(f.fileno())
            os.chmod(name, mode)
            os.replace(name, path)
        except BaseException:
            Path(name).unlink(missing_ok=True)
            raise

    def change(self) -> None:
        stamp = time.strftime("%Y%m%d-%H%M%S")
        self.s.backups.mkdir(mode=0o700, parents=True, exist_ok=True)
        saved = free_name(self.s.backups, f"docker-compose.ser5-{stamp}-pre-v{self.version}", ".yml")
        self.write(saved, self.pin_text)
        self.journal = {}
        self.write_journal(
            version=self.version, commit=self.commit, old_version=self.old_version, old_digest=self.old_digest,
            old_push=PUSH_VARIABLE in self.old_shape.variables, old_shape=self.old_shape.to_json(),
            head=self.head, pin=str(saved), project=self.project, backup=None,
        )

        self.say(f"5/8 Moving the checkout to v{self.version}")
        tag = f"refs/tags/v{self.version}"
        self.git("fetch", "--quiet", "--no-tags", self.s.repository, f"{tag}:{tag}", timeout=180)
        if self.git("rev-parse", f"{tag}^{{commit}}") != self.commit:
            raise Refused(f"the tag v{self.version} moved while deploying")
        self.git("merge", "--quiet", "--ff-only", self.commit)

        self.back_up(stamp)

        self.say(f"7/8 Pinning the new image and starting koined {self.version}")
        self.write(self.s.pin_file, with_pin(self.pin_text, self.s.image, self.digest),
                   self.s.pin_file.stat().st_mode & 0o777)
        self.up(self.files(self.push))

        self.say("8/8 Verifying")
        self.verify(self.version, self.digest, self.old_shape, self.push)
        missing = lost(self.new_shape, shape_of_container(self.container()))
        if missing:
            raise Refused(f"the new koined lacks what was planned: {', '.join(missing)}")
        if (problem := self.site_problem(self.s.site_wait)) is not None:
            raise Refused(f"the public address {problem}")
        self.say("  the public address answers 200")

    def up(self, files: list[Path]) -> None:
        self.compose(files, "up", "-d", "--no-deps", "--no-build", "--wait", "--wait-timeout", str(self.s.wait),
                     SERVICE, timeout=self.s.wait + 60, both=True)

    def back_up(self, stamp: str) -> None:
        self.say("6/8 Stopping koined and copying its database")
        path = next((e.partition("=")[2] for e in self.old["Config"]["Env"] if e.startswith("KOINED_DB=")), "")
        if not path.startswith("/data/"):
            raise Refused("koined's database is not under /data")
        self.run("docker", "stop", "-t", "10", self.old["Id"], timeout=60)
        with tempfile.TemporaryDirectory(dir=self.s.backups, prefix=".copying-") as name:
            # With its write-ahead log: koined may not have closed it.
            self.run("docker", "cp", f"{self.old['Id']}:/data/.", name, timeout=600)
            copy = Path(name) / path.removeprefix("/data/")
            if not copy.is_file():
                raise Refused("the copy has no database")
            os.chmod(copy, 0o600)
            db = sqlite3.connect(copy)
            try:
                db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchall()
                db.execute("PRAGMA journal_mode=DELETE").fetchall()
                result = db.execute("PRAGMA integrity_check").fetchall()
                tables = db.execute("SELECT COUNT(*) FROM sqlite_master WHERE name = 'agents'").fetchone()[0]
            except sqlite3.Error as e:
                raise Refused(f"the copy of the database cannot be read: {e}") from None
            finally:
                db.close()
            if result != [("ok",)] or tables != 1:
                raise Refused("the copy of the database is damaged")
            digest = hashlib.sha256()
            with open(copy, "rb") as f:
                while block := f.read(MIB):
                    digest.update(block)
                os.fsync(f.fileno())
            backup = free_name(self.s.backups, f"koined-{stamp}-pre-v{self.version}", ".db")
            # A link never replaces a file that is there.
            os.link(copy, backup)
        self.write_journal(backup=str(backup))
        self.say(f"  {backup}, {backup.stat().st_size // 1024} KiB, integrity ok")
        self.say(f"  sha256 {digest.hexdigest()}")

    def verify(self, version: str, digest: str, before: Shape, push: bool) -> None:
        """Raises if koined is not `version`, healthy and complete."""
        end = time.monotonic() + self.s.settle
        while True:
            info = self.container()
            if not self.healthy(info):
                raise Refused("koined is not healthy")
            if time.monotonic() >= end:
                break
            time.sleep(1)
        if not self.has_digest(info, digest) or self.running_version(info) != version:
            raise Refused(f"the koined running is not {version}")
        missing = lost(before, shape_of_container(info))
        if missing:
            raise Refused(f"koined lost {', '.join(missing)}")
        log = self.run("docker", "logs", "--since", info["State"]["StartedAt"], info["Id"], both=True)
        bad = bad_log_lines(log, push)
        if bad:
            shown = "\n  ".join(hidden(line, self.secrets)[:300] for line in bad[:5])
            raise Refused(f"koined's log has {len(bad)} lines of failure:\n  {shown}")

    def site_problem(self, patience: float) -> str | None:
        """What is wrong with the public address once `patience` is over."""
        end = time.monotonic() + patience
        while (status := self.ask_site()) != 200:
            if time.monotonic() >= end:
                return "cannot be reached" if status is None else f"answers {status}"
            time.sleep(2)
        return None

    # ----- 9: putting it back -----

    def last_words(self) -> None:
        """The end of the log of a new koined that is not healthy."""
        try:
            info = self.container()
            if info is None or info["Id"] == self.old["Id"] or self.healthy(info):
                return
            log = self.run("docker", "logs", "--tail", "8", info["Id"], both=True)
        except (Refused, OSError, ValueError):
            return
        for line in hidden(ANSI.sub("", log), self.secrets).splitlines():
            if line.strip():
                self.say(f"  | {line[:300]}")

    def put_back(self) -> bool:
        """Leaves the version of the journal running, from whatever point the
        deployment reached. Signals do not stop it."""
        self.deaf = True
        j = self.journal
        self.project = j["project"]
        self.say(f"Putting koined {j['old_version']} back")
        try:
            if self.git("rev-parse", "HEAD") == j["commit"] != j["head"]:
                # Unlike --hard, it refuses to lose anybody's changes.
                self.git("reset", "--quiet", "--keep", j["head"])
        except (Refused, OSError) as e:
            self.say(f"  Warning: the checkout stays at v{j['version']}: {e}")
        before = Shape.from_json(j["old_shape"])
        try:
            text = Path(j["pin"]).read_text()
            if self.s.pin_file.read_text() != text:
                self.write(self.s.pin_file, text, self.s.pin_file.stat().st_mode & 0o777)
            info = self.container()
            if not (self.healthy(info) and self.has_digest(info, j["old_digest"])
                    and not lost(before, shape_of_container(info))):
                self.up(self.files(j["old_push"]))
            self.verify(j["old_version"], j["old_digest"], before, j["old_push"])
        except (Refused, OSError, KeyError, ValueError) as e:
            self.say(f"  {e}")
            info = self.now()
            self.say(f"KOINED NEEDS A PERSON: {info}")
            self.tell_backup()
            return False
        self.journal_file.unlink(missing_ok=True)
        self.say(f"koined {j['old_version']} is running and healthy, as before.")
        self.tell_backup()
        return True

    def tell_backup(self) -> None:
        if self.journal.get("backup"):
            self.say(f"The database as it was before is in {self.journal['backup']}; it is never restored by itself.")

    def now(self) -> str:
        try:
            info = self.container()
        except Refused:
            return "Docker does not answer"
        if info is None:
            return "there is no koined container"
        state = info["State"]
        health = (state.get("Health") or {}).get("Status", "no health check")
        return f"koined {self.running_version(info) or '?'} is {state['Status']}, {health}"

    # ----- all of it -----

    def main(self) -> int:
        self.look_around()
        self.lock_file = self.lock()
        return self.locked()

    def locked(self) -> int:
        self.read_project()
        if self.journal_file.exists():
            self.journal = json.loads(self.journal_file.read_text())
            text = f"a deployment of {self.journal['version']} was cut short"
            if self.check:
                raise Refused(f"{text}: run it without --check to put {self.journal['old_version']} back. "
                              f"Now {self.now()}")
            self.say(f"{text[0].upper()}{text[1:]}.")
            if not self.put_back():
                return 4
            self.say("Run the same command again to deploy.")
            return 3
        self.release()
        self.running()
        self.disk()
        self.pull()
        if not self.plan():
            return 0
        self.site_before()
        if self.check:
            self.say("Checked: it can be deployed. Nothing was changed.")
            return 0
        self.journal = {}
        try:
            self.change()
            self.deaf = True
        except (Exception, Interrupted) as e:
            self.deaf = True
            why = f"stopped by {e}" if isinstance(e, Interrupted) else str(e) or type(e).__name__
            self.say(f"FAILED: {why}")
            if not self.journal:
                return 1
            self.last_words()
            return 3 if self.put_back() else 4
        self.journal_file.unlink(missing_ok=True)
        self.say(f"DONE: koined {self.version} is running, healthy and complete.")
        self.tell_backup()
        return 0


def main(argv: list[str], settings: Settings | None = None) -> int:
    try:
        check, version = parse_args(argv)
    except ValueError as e:
        print(e, file=sys.stderr)
        return 2
    settings = settings or Settings(
        root=Path(os.environ.get("KOINE_ROOT") or "~/koine").expanduser().resolve(),
        backups=Path(os.environ.get("KOINE_BACKUPS") or "~/koine-backups").expanduser().resolve(),
    )
    deployment = Deployment(settings, version, check)
    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT):
        signal.signal(number, deployment.on_signal)
    try:
        return deployment.main()
    except Refused as e:
        deployment.say(f"REFUSED: {e}")
    except Interrupted as e:
        deployment.say(f"Stopped by {e}.")
    except (OSError, ValueError, KeyError) as e:
        deployment.say(f"REFUSED: unexpected {type(e).__name__}: {hidden(str(e), deployment.secrets)}")
    deployment.say("Nothing was changed.")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
