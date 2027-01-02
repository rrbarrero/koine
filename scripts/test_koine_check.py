#!/usr/bin/env python3
"""Tests of koine-check: no network, no Docker, no cargo. A real git
repository and bundle in a temporary folder; the steps and `docker` are
small scripts that say what they were asked.

    python3 scripts/test_koine_check.py
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
loader = importlib.machinery.SourceFileLoader("koine_check", str(HERE / "koine-check"))
spec = importlib.util.spec_from_loader("koine_check", loader)
kc = importlib.util.module_from_spec(spec)
sys.modules["koine_check"] = kc
loader.exec_module(kc)


def git(cwd: Path, *args: str) -> str:
    env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.com",
           "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.com"}
    return subprocess.run(["git", "-C", str(cwd), *args], check=True, capture_output=True, text=True, env=env).stdout.strip()


class World:
    """A koine-like repository, a bundle of one commit on top of it, a fake
    docker, and a results folder."""

    def __init__(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.repo = root / "repo"
        (self.repo / "crates" / "koined").mkdir(parents=True)
        (self.repo / "Cargo.toml").write_text("[workspace]\n")
        (self.repo / "crates" / "koined" / ".keep").write_text("")
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "base")
        base = git(self.repo, "rev-parse", "HEAD")
        (self.repo / "feature.txt").write_text("new\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "feature")
        self.tip = git(self.repo, "rev-parse", "HEAD")
        self.bundle = root / "feature.bundle"
        git(self.repo, "bundle", "create", str(self.bundle), f"{base}..main")
        git(self.repo, "reset", "-q", "--hard", base)
        self.sha = kc.sha256_of(self.bundle)
        self.calls = root / "docker-calls.txt"
        self.docker = root / "docker"
        self.docker.write_text(textwrap.dedent(f"""\
            #!/bin/sh
            echo "$*" >> {self.calls}
            case "$*" in
              "network ls -q") echo net1 ;;
              "network inspect net1") echo '[{{"IPAM": {{"Config": [{{"Subnet": "10.247.31.0/24"}}]}}}}]' ;;
              "compose ls -a --format json") echo '[{{"Name": "koine-check-old-run"}}, {{"Name": "koine-dev"}}]' ;;
            esac
            exit 0
            """))
        self.docker.chmod(0o755)
        self.results = root / "results"

    def settings(self, **commands: list[str]) -> "kc.Settings":
        s = kc.Settings(results_root=self.results, docker=str(self.docker))
        ok = ["sh", "-c", "echo fine"]
        s.commands = {name: ok for name in ("check", "css", "public", "tmux", "deploy", "e2e-up", "e2e")}
        s.commands.update(commands)
        return s

    def run(self, *extra: str, settings=None) -> int:
        argv = [str(self.bundle), self.sha, self.tip, *extra]
        return kc.main(argv, settings or self.settings(), self.repo)

    def only_run(self) -> Path:
        runs = list(self.results.iterdir())
        assert len(runs) == 1, runs
        return runs[0]

    def summary(self) -> dict:
        return json.loads((self.only_run() / "summary.json").read_text())

    def leftovers_in_repo(self) -> tuple[str, str]:
        return git(self.repo, "worktree", "list"), git(self.repo, "for-each-ref", "refs/koine-check")


class Arguments(unittest.TestCase):
    def test_a_closed_set_of_steps_and_strict_ids(self):
        sha, tip = "a" * 64, "b" * 40
        a = kc.parse_args(["x.bundle", sha, tip])
        self.assertEqual(a.steps, ["check", "css", "public", "tmux", "deploy", "e2e"])
        a = kc.parse_args(["x.bundle", sha, tip, "--compare", "0.33.0"])
        self.assertIn("compare", a.steps)
        a = kc.parse_args(["x.bundle", sha, tip, "--only", "e2e,check"])
        self.assertEqual(a.steps, ["check", "e2e"])
        for bad in (["x", "A" * 64, tip], ["x", sha, "b" * 12], ["x", sha, tip, "--only", "check,rm -rf"],
                    ["x", sha, tip, "--only", "compare"], ["x", sha, tip, "--compare", "v1.0"],
                    ["x", sha, tip, "--only", ""], ["x", sha, tip, "--make", "deploy"]):
            with self.assertRaises(SystemExit, msg=bad):
                kc.parse_args(bad)


class Networks(unittest.TestCase):
    def test_subnets_avoid_docker_routes_and_the_dev_stack(self):
        text = "10.247.40.0/24 dev br-x\ndefault via 192.168.1.1\n10.247.41.7 something\n"
        self.assertEqual(kc.prefixes_in(text), {"10.247.40", "10.247.41"})
        used = {f"10.247.{n}" for n in range(31, 254)}
        self.assertEqual(kc.free_subnet(used), "10.247.254")
        with self.assertRaises(kc.Unfit):
            kc.free_subnet(used, {"10.247.254"})
        for _ in range(50):
            self.assertNotEqual(kc.free_subnet(set()), "10.247.30")

    def test_a_free_port_is_free(self):
        import socket
        port = kc.free_port()
        self.assertTrue(19000 <= port <= 19999)
        with socket.socket() as s:
            s.bind(("127.0.0.1", port))


class Runs(unittest.TestCase):
    def setUp(self):
        self.w = World()

    def tearDown(self):
        self.w.tmp.cleanup()

    def test_a_wrong_digest_or_tip_runs_nothing(self):
        argv = [str(self.w.bundle), "0" * 64, self.w.tip]
        self.assertEqual(kc.main(argv, self.w.settings(), self.w.repo), 3)
        argv = [str(self.w.bundle), self.w.sha, "c" * 40]
        self.assertEqual(kc.main(argv, self.w.settings(), self.w.repo), 3)
        self.assertFalse(self.w.results.exists(), "nothing created")
        self.assertEqual(self.w.leftovers_in_repo()[1], "")

    def test_a_bundle_whose_base_is_missing_is_refused(self):
        other = Path(self.w.tmp.name) / "other"
        other.mkdir()
        (other / "Cargo.toml").write_text("")
        (other / "crates" / "koined").mkdir(parents=True)
        git(other, "init", "-q")
        argv = [str(self.w.bundle), self.w.sha, self.w.tip]
        self.assertEqual(kc.main(argv, self.w.settings(), other), 3)

    def test_every_step_runs_in_its_own_worktree_and_everything_it_made_goes(self):
        record = Path(self.w.tmp.name) / "where.txt"
        settings = self.w.settings(check=["sh", "-c", f"git rev-parse HEAD >> {record}; pwd >> {record}; env >> {record}"])
        self.assertEqual(self.w.run(settings=settings), 0)
        seen = record.read_text()
        self.assertIn(self.w.tip, seen)
        self.assertIn("/tree", seen)
        self.assertIn("CARGO_TARGET_DIR=", seen)
        self.assertNotIn("TMUX=", seen, "never nested in a tmux")
        summary = self.w.summary()
        self.assertEqual([s["code"] for s in summary["steps"]], [0] * 6)
        self.assertEqual(summary["e2e"]["KOINE_E2E_PROJECT"][:12], "koine-check-")
        self.assertEqual(summary["e2e"]["KOINE_E2E_CLEANUP"], "one", "the stack is thrown away")
        self.assertNotEqual(summary["e2e"]["KOINE_E2E_SUBNET"], "10.247.31", "used by a docker network")
        self.assertTrue((self.w.only_run() / "summary.txt").read_text().rstrip().endswith("ALL PASSED"))
        worktrees, refs = self.w.leftovers_in_repo()
        self.assertEqual(worktrees.count("\n"), 0, worktrees)
        self.assertEqual(refs, "")
        self.assertFalse((self.w.only_run() / "tree").exists())
        calls = self.w.calls.read_text()
        project = summary["e2e"]["KOINE_E2E_PROJECT"]
        self.assertIn(f"-p {project} down -v --rmi local", calls)
        self.assertNotIn("koine-check-old-run down", calls, "leftovers are listed, never deleted")
        self.assertNotIn("koine-dev down", calls)
        self.assertIn("koine-check-old-run", (self.w.only_run() / "summary.txt").read_text())

    def test_a_failing_step_fails_the_run_and_says_which(self):
        settings = self.w.settings(public=["sh", "-c", "echo the public check found something; exit 7"])
        self.assertEqual(self.w.run("--only", "public,css", settings=settings), 1)
        steps = {s["name"]: s for s in self.w.summary()["steps"]}
        self.assertEqual(steps["public"]["code"], 7)
        self.assertIn("found something", steps["public"]["note"])
        self.assertEqual(steps["css"]["code"], 0)

    def test_a_stack_that_does_not_come_up_is_tried_elsewhere_a_few_times(self):
        tries = Path(self.w.tmp.name) / "tries.txt"
        up = ["sh", "-c", f"echo $KOINE_E2E_SUBNET $KOINE_E2E_PORT >> {tries}; exit 1"]
        self.assertEqual(self.w.run("--only", "e2e", settings=self.w.settings(**{"e2e-up": up})), 1)
        lines = tries.read_text().split("\n")[:-1]
        self.assertEqual(len(lines), 3)
        self.assertEqual(len({line.split()[0] for line in lines}), 3, "another subnet each time")
        self.assertEqual(self.w.calls.read_text().count(" down -v"), 4, "its own project after each try and at the end")

    def test_a_step_over_its_time_is_stopped(self):
        settings = self.w.settings(css=["sh", "-c", "sleep 30"])
        settings.timeouts["css"] = 1
        began = time.monotonic()
        self.assertEqual(self.w.run("--only", "css", settings=settings), 1)
        self.assertLess(time.monotonic() - began, 20)
        self.assertEqual(self.w.summary()["steps"][0]["code"], 124)

    def test_a_missing_tag_for_compare_fails_that_step_only(self):
        self.assertEqual(self.w.run("--only", "compare,css", "--compare", "9.9.9"), 1)
        steps = {s["name"]: s for s in self.w.summary()["steps"]}
        self.assertIn("not in this repository", steps["compare"]["note"])
        self.assertEqual(steps["css"]["code"], 0)

    def test_a_signal_stops_the_steps_and_cleans_up(self):
        driver = Path(self.w.tmp.name) / "driver.py"
        marker = Path(self.w.tmp.name) / "started"
        driver.write_text(textwrap.dedent(f"""\
            import importlib.machinery, importlib.util, sys
            from pathlib import Path
            loader = importlib.machinery.SourceFileLoader("kc", {str(HERE / 'koine-check')!r})
            spec = importlib.util.spec_from_loader("kc", loader)
            kc = importlib.util.module_from_spec(spec); sys.modules["kc"] = kc; loader.exec_module(kc)
            s = kc.Settings(results_root=Path({str(self.w.results)!r}), docker={str(self.w.docker)!r})
            s.commands = {{n: ["sh", "-c", "echo fine"] for n in ("check", "css", "public", "tmux", "deploy", "e2e-up", "e2e")}}
            s.commands["check"] = ["sh", "-c", "touch {marker}; sleep 60"]
            sys.exit(kc.main([{str(self.w.bundle)!r}, {self.w.sha!r}, {self.w.tip!r}, "--only", "check"], s, Path({str(self.w.repo)!r})))
            """))
        p = subprocess.Popen([sys.executable, str(driver)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        for _ in range(200):
            if marker.exists():
                break
            time.sleep(0.05)
        p.send_signal(signal.SIGTERM)
        out, _ = p.communicate(timeout=60)
        self.assertEqual(p.returncode, 130, out.decode())
        self.assertIn("INTERRUPTED", out.decode())
        self.assertNotIn("PASSED", out.decode())
        worktrees, refs = self.w.leftovers_in_repo()
        self.assertEqual(worktrees.count("\n"), 0, worktrees)
        self.assertEqual(refs, "")
        self.assertTrue((self.w.only_run() / "summary.json").exists())

    def test_the_header_says_it_runs_the_bundles_code(self):
        text = (HERE / "koine-check").read_text()
        self.assertIn("IT RUNS THE BUNDLE'S CODE", text)
        for never in ("git push", "\"push\"", "\"tag\"", "deploy-koined"):
            self.assertNotIn(never, text.split('"""', 2)[2])


if __name__ == "__main__":
    unittest.main()
