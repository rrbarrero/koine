"""Tests of the parts of deploy-release.py that need no server.

    python3 -m unittest deploy/scripts/deploy_release_test.py
"""

import importlib.util
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
_path = Path(__file__).with_name("deploy-release.py")
_spec = importlib.util.spec_from_file_location("deploy_release", _path)
d = importlib.util.module_from_spec(_spec)
sys.modules["deploy_release"] = d
_spec.loader.exec_module(d)

IMAGE = "ghcr.io/rrbarrero/koine-koined"
OLD, NEW = "sha256:" + "a" * 64, "sha256:" + "b" * 64
SER5 = f"""services:
  koined:
    # {IMAGE}@ is pinned below
    image: {IMAGE}@{OLD}
    networks:
      internal: {{aliases: [koine-koined]}}
  mosquitto:
    image: ghcr.io/rrbarrero/koine-mosquitto@{OLD}
"""


class Arguments(unittest.TestCase):
    def test_only_a_version_and_check(self):
        self.assertEqual(d.parse_args(["0.30.0"]), (False, "0.30.0"))
        self.assertEqual(d.parse_args(["--check", "0.30.0"]), (True, "0.30.0"))
        for bad in (
            [], ["--check"], ["v0.30.0"], ["0.30"], ["0.30.0-rc1"], ["00.3.0"], ["0.30.0\n"], ["0.30.0;id"],
            ["../0.30.0"], ["0.30.0", "--check"], ["0.30.0", "0.29.0"], ["--force", "0.30.0"], ["٠.٣٠.٠"],
        ):
            with self.subTest(bad), self.assertRaises(ValueError):
                d.parse_args(bad)

    def test_versions_compare_as_numbers(self):
        self.assertLess(d.version_key("0.9.10"), d.version_key("0.10.0"))
        for unknown in ("", None, "latest"):
            with self.assertRaises(d.Refused):
                d.version_key(unknown)


class Pin(unittest.TestCase):
    def test_only_the_image_line_changes(self):
        self.assertEqual(d.pinned(SER5, IMAGE), OLD)
        after = d.with_pin(SER5, IMAGE, NEW)
        self.assertEqual(d.pinned(after, IMAGE), NEW)
        changed = [(a, b) for a, b in zip(SER5.splitlines(), after.splitlines()) if a != b]
        self.assertEqual(changed, [(f"    image: {IMAGE}@{OLD}", f"    image: {IMAGE}@{NEW}")])
        self.assertEqual(d.with_pin(after, IMAGE, OLD), SER5)

    def test_quotes_and_a_comment_stay(self):
        line = f'    image: "{IMAGE}@{OLD}"  # 0.29.0\n'
        self.assertEqual(d.with_pin(line, IMAGE, NEW), line.replace(OLD, NEW))

    def test_anything_but_one_pin_is_refused(self):
        for text in ("", SER5 + SER5, SER5.replace(f"@{OLD}", ":0.29.0", 2), f"#   image: {IMAGE}@{OLD}\n"):
            with self.subTest(text[:40]), self.assertRaises(d.Refused):
                d.pinned(text, IMAGE)
        with self.assertRaises(d.Refused):
            d.with_pin(SER5, IMAGE, "sha256:short")


CONTAINER = {
    "NetworkSettings": {"Networks": {"koine_internal": {}, "koine_egress": {}}},
    "Mounts": [
        {"Type": "volume", "Name": "koine_koined-data", "Source": "/var/lib/x", "Destination": "/data"},
        {"Type": "bind", "Source": "/srv/koine/deploy/secrets/fcm_key", "Destination": "/run/secrets/fcm_key"},
    ],
    "HostConfig": {"Tmpfs": {"/tmp": "size=64m"}},
    "Config": {"Env": ["KOINED_DB=/data/koined.db", "KOINED_FCM_KEY_FILE=/run/secrets/fcm_key", "PATH=/bin"]},
}


def config(push=True):
    service = {
        "environment": {"KOINED_DB": "/data/koined.db"},
        "networks": {"internal": None},
        "volumes": [{"type": "volume", "source": "koined-data", "target": "/data"}],
        "tmpfs": ["/tmp:size=64m"],
    }
    top = {
        "name": "koine",
        "services": {"koined": service},
        "networks": {"internal": {"name": "koine_internal"}, "egress": {"name": "koine_egress"}},
        "volumes": {"koined-data": {"name": "koine_koined-data"}},
        "secrets": {"fcm_key": {"name": "koine_fcm_key", "file": "/srv/koine/deploy/secrets/fcm_key"}},
    }
    if push:
        service["environment"]["KOINED_FCM_KEY_FILE"] = "/run/secrets/fcm_key"
        service["networks"]["egress"] = None
        service["secrets"] = [{"source": "fcm_key"}]
    return top


class Guard(unittest.TestCase):
    before = d.shape_of_container(CONTAINER)

    def test_a_container_and_its_compose_file_have_the_same_shape(self):
        after = d.shape_of_config(config(), ["PATH=/bin"])
        self.assertEqual(self.before, after)
        self.assertEqual((d.lost(self.before, after), d.gained(self.before, after)), ([], []))

    def test_without_the_push_file_it_names_what_would_go(self):
        after = d.shape_of_config(config(push=False), ["PATH=/bin"])
        gone = ["network koine_egress", "mount /run/secrets/fcm_key", "variable KOINED_FCM_KEY_FILE"]
        self.assertEqual(d.lost(self.before, after), gone)
        self.assertEqual(d.gained(after, self.before), gone)

    def test_another_volume_in_the_same_place_is_a_loss(self):
        other = config()
        other["volumes"]["koined-data"]["name"] = "other_koined-data"
        found = d.lost(self.before, d.shape_of_config(other, ["PATH=/bin"]))
        self.assertEqual(len(found), 1)
        self.assertIn("mount /data (it was volume koine_koined-data", found[0])

    def test_a_shape_keeps_no_value_and_survives_the_journal(self):
        kept = self.before.to_json()
        self.assertNotIn("koined.db", str(kept))
        self.assertEqual(d.Shape.from_json(kept), self.before)

    def test_only_koined_may_change(self):
        fine = """ Network koine_egress Creating
 Network koine_egress Created
 Container koine-koined-1 Recreate
 Container koine-koined-1 Recreated
 Container c54fca95ca63_koine-koined-1 Starting
 DRY-RUN MODE -  Container koine-koined-1  Started
"""
        self.assertEqual(d.others_touched(fine, "koine-koined-1"), [])
        bad = fine + " Network koine_internal Removed\n Container koine-traefik-1 Stopping\n"
        self.assertEqual(
            d.others_touched(bad, "koine-koined-1"),
            ["Network koine_internal Removed", "Container koine-traefik-1 Stopping"],
        )
        for unreadable in ("", "koine-koined-1: would be recreated\n"):
            with self.assertRaises(d.Refused):
                d.others_touched(unreadable, "koine-koined-1")


class Text(unittest.TestCase):
    def test_env_values(self):
        text = "# KOINE_DOMAIN=no\nKOINE_DOMAIN=old.example.com\nexport KOINE_DOMAIN=\"bus.example.com\"\nX=1\n"
        self.assertEqual(d.env_value(text, "KOINE_DOMAIN"), "bus.example.com")
        self.assertEqual(d.env_value(text, "DOMAIN"), "")

    def test_known_values_do_not_show(self):
        self.assertEqual(d.hidden("bad key s3cret-long at s3cret", {"s3cret", "s3cret-long"}), "bad key *** at ***")

    def test_the_log_of_a_normal_start_is_fine(self):
        dim = "\x1b[2m2026-12-29T23:00:00Z\x1b[0m "
        warn = f"{dim}\x1b[33m WARN\x1b[0m koined::card_watch: card watch disconnected: ERRORS none; retrying in 1s"
        off = f"{dim}\x1b[32m INFO\x1b[0m koined: KOINED_FCM_KEY_FILE not set: no notifications to devices"
        error = f"{dim}\x1b[31mERROR\x1b[0m koined: storage failed"
        panic = "thread 'main' panicked at src/main.rs:1:1:"
        self.assertEqual(d.bad_log_lines(f"{warn}\n{off}", push=False), [])
        self.assertEqual(len(d.bad_log_lines(f"{warn}\n{off}", push=True)), 1)
        self.assertEqual(len(d.bad_log_lines(f"{error}\n{panic}", push=False)), 2)

    def test_a_backup_never_takes_a_name_in_use(self):
        with tempfile.TemporaryDirectory() as name:
            first = d.free_name(Path(name), "koined-x", ".db")
            first.touch()
            self.assertEqual(d.free_name(Path(name), "koined-x", ".db").name, "koined-x-2.db")


class Commands(unittest.TestCase):
    def setUp(self):
        self.deployment = d.Deployment(d.Settings(Path("/nonexistent"), Path("/nonexistent")), "0.30.0", True)
        self.deployment.say = lambda text: None

    def test_errors_hide_what_must_not_show(self):
        self.deployment.secrets = {"s3cret-value"}
        with self.assertRaises(d.Refused) as caught:
            self.deployment.run("sh", "-c", "echo no: s3cret-value >&2; exit 3")
        self.assertIn("failed (3): no: ***", str(caught.exception))

    def test_a_command_that_hangs_is_ended_with_its_children(self):
        with tempfile.TemporaryDirectory() as name:
            pid_file = Path(name) / "pid"
            with self.assertRaises(d.Refused) as caught:
                self.deployment.run("sh", "-c", f"sleep 60 & echo $! > {pid_file}; wait", timeout=0.5)
            self.assertIn("did not end", str(caught.exception))
            pid = int(pid_file.read_text())
            for _ in range(50):
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    return
                time.sleep(0.1)
            self.fail("the child is still there")

    def test_the_shells_variables_do_not_reach_compose(self):
        os.environ["KOINE_DOMAIN"] = "elsewhere.example.com"
        self.addCleanup(os.environ.pop, "KOINE_DOMAIN")
        self.assertNotIn("KOINE_DOMAIN", self.deployment.run("env"))

    def test_only_the_first_signal_counts(self):
        with self.assertRaises(d.Interrupted):
            self.deployment.on_signal(signal.SIGTERM, None)
        self.deployment.on_signal(signal.SIGTERM, None)


class Program(unittest.TestCase):
    def test_wrong_usage_and_a_missing_checkout(self):
        def run(*args):
            env = {**os.environ, "KOINE_ROOT": "/nonexistent/koine", "KOINE_BACKUPS": "/nonexistent/backups"}
            return subprocess.run([sys.executable, str(_path), *args], capture_output=True, text=True, env=env)

        wrong = run("latest")
        self.assertEqual((wrong.returncode, wrong.stdout), (2, ""))
        self.assertIn("usage", wrong.stderr)
        missing = run("0.30.0")
        self.assertEqual(missing.returncode, 1)
        self.assertIn("does not exist", missing.stdout)
        self.assertIn("Nothing was changed", missing.stdout)


if __name__ == "__main__":
    unittest.main()
