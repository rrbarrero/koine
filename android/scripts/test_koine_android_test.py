"""Tests for koine-android-test that need no emulator, SDK or Gradle.

Run with:
    python3 -m unittest discover -s android/scripts -p 'test_*.py'
"""

import contextlib
import importlib.machinery
import importlib.util
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).with_name("koine-android-test")
_loader = importlib.machinery.SourceFileLoader("koine_android_test", str(SCRIPT))
_spec = importlib.util.spec_from_loader("koine_android_test", _loader)
kat = importlib.util.module_from_spec(_spec)
sys.modules["koine_android_test"] = kat
_loader.exec_module(kat)


def make_worktree(base: Path, *, application_id: str = kat.APP_ID) -> Path:
    (base / ".git").write_text("gitdir: elsewhere\n")
    (base / "crates" / "koined").mkdir(parents=True)
    (base / "android" / "app" / "src" / "androidTest").mkdir(parents=True)
    (base / "android" / "gradlew").write_text("#!/bin/sh\n")
    (base / "android" / "app" / "build.gradle.kts").write_text(
        f'android {{ defaultConfig {{ applicationId = "{application_id}" }} }}\n'
    )
    return base


def make_context(results: Path, **overrides) -> "kat.Context":
    values = dict(
        root=Path("/nonexistent"), sdk=Path("/sdk"), adb=Path("/sdk/adb"),
        emulator=Path("/sdk/emulator"), results=results, api=36,
        avd="koine-api36", test_class=None, env={},
    )
    values.update(overrides)
    return kat.Context(**values)


class ArgumentTests(unittest.TestCase):
    def parse(self, *argv):
        with contextlib.redirect_stderr(io.StringIO()):
            return kat.parse_args(list(argv))

    def test_defaults(self):
        args = self.parse("some/path")
        self.assertEqual(args.api, 36)
        self.assertIsNone(args.test_class)

    def test_accepts_known_api_levels_and_class(self):
        args = self.parse("p", "--api", "29", "--class", "Android060DeviceVerificationTest")
        self.assertEqual(args.api, 29)
        self.assertEqual(args.test_class, "Android060DeviceVerificationTest")

    def test_rejects_unknown_api_level(self):
        with self.assertRaises(SystemExit):
            self.parse("p", "--api", "28")

    def test_rejects_free_form_options(self):
        for extra in (["--adb", "x"], ["--serial", "emulator-5554"], ["--shell", "id"], ["-e", "class"]):
            with self.assertRaises(SystemExit, msg=str(extra)):
                self.parse("p", *extra)

    def test_rejects_second_positional(self):
        with self.assertRaises(SystemExit):
            self.parse("p", "q")

    def test_requires_worktree(self):
        with self.assertRaises(SystemExit):
            self.parse()

    def test_class_must_be_a_plain_identifier(self):
        for bad in ("A;reboot", "A B", "$(id)", "../X", "a/b", "A&B", "x\ny", "", "dev.koine.android.", "com.other.Test"):
            with self.assertRaises(SystemExit, msg=repr(bad)):
                self.parse("p", "--class", bad)

    def test_class_accepts_fully_qualified_name_in_the_app_package(self):
        args = self.parse("p", "--class", "dev.koine.android.ui.MyTest")
        self.assertEqual(args.test_class, "dev.koine.android.ui.MyTest")


class WorktreeTests(unittest.TestCase):
    def test_valid_worktree(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_worktree(Path(tmp))
            self.assertEqual(kat.validate_worktree(str(root)), root.resolve())

    def test_missing_path(self):
        with self.assertRaises(kat.Fail) as ctx:
            kat.validate_worktree("/nonexistent/koine")
        self.assertEqual(ctx.exception.code, kat.EXIT_USAGE)

    def test_file_is_not_a_worktree(self):
        with tempfile.NamedTemporaryFile() as handle:
            with self.assertRaises(kat.Fail) as ctx:
                kat.validate_worktree(handle.name)
        self.assertEqual(ctx.exception.code, kat.EXIT_USAGE)

    def test_other_project_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(kat.Fail) as ctx:
                kat.validate_worktree(tmp)
        self.assertEqual(ctx.exception.code, kat.EXIT_USAGE)

    def test_other_android_app_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_worktree(Path(tmp), application_id="com.example.other")
            with self.assertRaises(kat.Fail) as ctx:
                kat.validate_worktree(str(root))
        self.assertEqual(ctx.exception.code, kat.EXIT_USAGE)


class ClassResolutionTests(unittest.TestCase):
    def write_test(self, root: Path, relative: str, package: str, name: str):
        path = root / "android" / "app" / "src" / "androidTest" / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"package {package}\n\nclass {name} {{}}\n")

    def test_simple_name_gets_its_package(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_worktree(Path(tmp))
            self.write_test(root, "ui/MyTest.kt", "dev.koine.android.ui", "MyTest")
            self.assertEqual(kat.resolve_test_class(root, "MyTest"), "dev.koine.android.ui.MyTest")

    def test_unknown_class_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_worktree(Path(tmp))
            with self.assertRaises(kat.Fail) as ctx:
                kat.resolve_test_class(root, "Nope")
        self.assertEqual(ctx.exception.code, kat.EXIT_USAGE)

    def test_ambiguous_class_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_worktree(Path(tmp))
            self.write_test(root, "a/MyTest.kt", "dev.koine.android.a", "MyTest")
            self.write_test(root, "b/MyTest.kt", "dev.koine.android.b", "MyTest")
            with self.assertRaises(kat.Fail):
                kat.resolve_test_class(root, "MyTest")

    def test_fully_qualified_name_is_used_as_is(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_worktree(Path(tmp))
            self.assertEqual(
                kat.resolve_test_class(root, "dev.koine.android.x.Y"), "dev.koine.android.x.Y"
            )


class InstrumentationOutputTests(unittest.TestCase):
    def test_success(self):
        ok, detail = kat.parse_instrumentation("\nSome.Test:........\n\nTime: 5.6\n\nOK (8 tests)\n\n")
        self.assertTrue(ok)
        self.assertIn("8", detail)

    def test_single_test_wording(self):
        ok, _ = kat.parse_instrumentation("Time: 0.1\n\nOK (1 test)\n")
        self.assertTrue(ok)

    def test_failures(self):
        out = "There was 1 failure:\n1) x(y)\n\nFAILURES!!!\nTests run: 19,  Failures: 1\n"
        self.assertFalse(kat.parse_instrumentation(out)[0])

    def test_crash(self):
        self.assertFalse(kat.parse_instrumentation("INSTRUMENTATION_RESULT: shortMsg=Process crashed.\n")[0])

    def test_zero_tests_is_a_failure(self):
        self.assertFalse(kat.parse_instrumentation("OK (0 tests)\n")[0])

    def test_empty_output_is_a_failure(self):
        self.assertFalse(kat.parse_instrumentation("")[0])


class EmulatorSafetyTests(unittest.TestCase):
    def make(self, serial, calls=None, props=None, results=None):
        props = props or {}
        calls = calls if calls is not None else []

        def fake_run(cmd, **kwargs):
            calls.append(cmd)
            if "getprop" in cmd:
                return kat.Result(0, props.get(cmd[-1], "") + "\r\n")
            return kat.Result(0, "")

        ctx = make_context(results or Path("/tmp"))
        return ctx, fake_run, calls

    def test_physical_device_serial_is_refused_before_any_adb_call(self):
        ctx, fake_run, calls = self.make("R5CT123ABC")
        with mock.patch.object(kat, "run", fake_run):
            with self.assertRaises(kat.Fail) as err:
                kat.Emulator(ctx, "R5CT123ABC", owned=False)
        self.assertEqual(err.exception.code, kat.EXIT_ENV)
        self.assertEqual(calls, [])

    def test_wifi_adb_serial_is_refused(self):
        ctx, fake_run, _ = self.make("x")
        with mock.patch.object(kat, "run", fake_run):
            for serial in ("192.168.1.20:5555", "emulator-abc", "emulator-5554; id", "emulator-1"):
                with self.assertRaises(kat.Fail, msg=serial):
                    kat.Emulator(ctx, serial, owned=False)

    def test_emulator_serial_without_qemu_property_is_refused(self):
        ctx, fake_run, _ = self.make("emulator-5554")
        with mock.patch.object(kat, "run", fake_run):
            emu = kat.Emulator(ctx, "emulator-5554", owned=False)
            with self.assertRaises(kat.Fail):
                emu.verify()

    def test_either_qemu_property_is_enough(self):
        for prop in ("ro.kernel.qemu", "ro.boot.qemu"):
            ctx, fake_run, _ = self.make("emulator-5554", props={prop: "1"})
            with mock.patch.object(kat, "run", fake_run):
                kat.Emulator(ctx, "emulator-5554", owned=False).verify()

    def test_every_adb_call_names_the_serial(self):
        ctx, fake_run, calls = self.make("emulator-5556", props={"ro.kernel.qemu": "1"})
        with mock.patch.object(kat, "run", fake_run):
            emu = kat.Emulator(ctx, "emulator-5556", owned=False)
            emu.verify()
            emu.adb("install", "-r", "a.apk", timeout=1, what="install")
            emu.sdk_level()
        for cmd in calls:
            self.assertEqual(cmd[1:3], ["-s", "emulator-5556"], cmd)

    def test_only_owned_emulators_are_closed(self):
        for owned, expect_kill in ((True, True), (False, False)):
            ctx, fake_run, calls = self.make("emulator-5554")
            with mock.patch.object(kat, "run", fake_run):
                kat.Emulator(ctx, "emulator-5554", owned=owned).shutdown()
            self.assertEqual(any("kill" in cmd for cmd in calls), expect_kill)

    def test_shutdown_never_raises(self):
        ctx = make_context(Path("/tmp"))

        def broken(cmd, **kwargs):
            raise kat.Fail(kat.EXIT_TIMEOUT, "boom")

        with mock.patch.object(kat, "run", broken), contextlib.redirect_stderr(io.StringIO()):
            kat.Emulator(ctx, "emulator-5554", owned=True).shutdown()

    def test_pick_port_skips_busy_serials_and_ports(self):
        with mock.patch.object(kat, "port_is_free", lambda port: port != 5556):
            self.assertEqual(kat.pick_port({"emulator-5554"}), 5558)
        with mock.patch.object(kat, "port_is_free", lambda port: True):
            self.assertEqual(kat.pick_port(set()), 5554)
        with mock.patch.object(kat, "port_is_free", lambda port: False):
            with self.assertRaises(kat.Fail):
                kat.pick_port(set())


class InstallAndRunTests(unittest.TestCase):
    def test_install_uses_replace_and_downgrade_flags(self):
        ctx = make_context(Path("/tmp"))
        calls = []

        def fake_run(cmd, **kwargs):
            calls.append(cmd)
            return kat.Result(0, "Performing Streamed Install\nSuccess\n")

        with mock.patch.object(kat, "run", fake_run):
            emu = kat.Emulator(ctx, "emulator-5554", owned=False)
            kat.install_apk(emu, Path("a.apk"), kat.APP_ID)
        self.assertEqual(calls[0][3:6], ["install", "-r", "-d"])
        self.assertEqual(len(calls), 1)

    def test_signature_clash_replaces_only_the_fixed_package_once(self):
        ctx = make_context(Path("/tmp"))
        calls = []
        outputs = iter([
            kat.Result(1, "Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE: x]"),
            kat.Result(0, "Success"),
            kat.Result(0, "Success"),
        ])

        def fake_run(cmd, **kwargs):
            calls.append(cmd)
            return next(outputs)

        with mock.patch.object(kat, "run", fake_run), contextlib.redirect_stdout(io.StringIO()):
            emu = kat.Emulator(ctx, "emulator-5554", owned=False)
            kat.install_apk(emu, Path("a.apk"), kat.APP_ID)
        self.assertEqual(calls[1][3:], ["uninstall", kat.APP_ID])
        self.assertEqual(len(calls), 3)

    def test_other_install_failures_do_not_uninstall(self):
        ctx = make_context(Path("/tmp"))
        calls = []

        def fake_run(cmd, **kwargs):
            calls.append(cmd)
            return kat.Result(1, "Failure [INSTALL_FAILED_INSUFFICIENT_STORAGE]")

        with mock.patch.object(kat, "run", fake_run):
            emu = kat.Emulator(ctx, "emulator-5554", owned=False)
            with self.assertRaises(kat.Fail) as err:
                kat.install_apk(emu, Path("a.apk"), kat.APP_ID)
        self.assertEqual(err.exception.code, kat.EXIT_INSTALL)
        self.assertFalse(any("uninstall" in cmd for cmd in calls))

    def test_notification_permission_only_from_api_33(self):
        for level, expect_grant in (("29", False), ("32", False), ("33", True), ("36", True)):
            ctx = make_context(Path("/tmp"))
            calls = []

            def fake_run(cmd, **kwargs):
                calls.append(cmd)
                if cmd[-1] == "ro.build.version.sdk":
                    return kat.Result(0, level)
                return kat.Result(0, "")

            with mock.patch.object(kat, "run", fake_run):
                emu = kat.Emulator(ctx, "emulator-5554", owned=False)
                kat.grant_notifications(ctx, emu)
            granted = any("grant" in cmd for cmd in calls)
            self.assertEqual(granted, expect_grant, level)

    def test_instrument_command_only_carries_fixed_text_and_the_class(self):
        with tempfile.TemporaryDirectory() as tmp:
            ctx = make_context(Path(tmp), test_class="dev.koine.android.ui.MyTest")
            calls = []

            def fake_run(cmd, **kwargs):
                calls.append(cmd)
                return kat.Result(0, "OK (2 tests)\n")

            with mock.patch.object(kat, "run", fake_run), contextlib.redirect_stdout(io.StringIO()):
                emu = kat.Emulator(ctx, "emulator-5554", owned=False)
                ok, _ = kat.run_tests(ctx, emu)
        self.assertTrue(ok)
        instrument = calls[-1]
        self.assertEqual(
            instrument[3:],
            ["shell", "am", "instrument", "-w", "-e", "class",
             "dev.koine.android.ui.MyTest", kat.RUNNER],
        )

    def test_results_dir_is_named_after_time_and_api(self):
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.dict(kat.os.environ, {"XDG_STATE_HOME": tmp}):
                path = kat.make_results_dir(30, datetime_value())
            self.assertTrue(path.is_dir())
            self.assertEqual(path.name, "20261230-103000-api30")


def datetime_value():
    from datetime import datetime
    return datetime(2026, 12, 30, 10, 30, 0)


class MainFlowTests(unittest.TestCase):
    """Drives main() with every external step replaced."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        wt = Path(self.tmp.name) / "wt"
        wt.mkdir()
        self.root = make_worktree(wt)
        self.results = Path(self.tmp.name) / "results"
        self.results.mkdir()
        self.events = []
        self.emulator_owned = True

    def patches(self, *, build_error=None, test_result=(True, "8 tests passed"), tests_raise=None):
        events = self.events
        results = self.results
        owned = self.emulator_owned

        def fake_build(ctx):
            events.append("build")
            if build_error:
                raise build_error
            return Path("app.apk"), Path("test.apk")

        class FakeEmu:
            serial = "emulator-5554"

            def shutdown(self_inner):
                events.append("shutdown" if owned else "shutdown-skipped-owned")

        def fake_acquire(ctx):
            events.append("acquire")
            return FakeEmu()

        def fake_install(emu, apk, package):
            events.append(f"install {package}")

        def fake_grant(ctx, emu):
            events.append("grant")

        def fake_tests(ctx, emu):
            events.append("tests")
            if tests_raise:
                raise tests_raise
            return test_result

        def fake_collect(ctx, emu):
            events.append("collect")

        return [
            mock.patch.object(kat, "find_sdk_tools", lambda env: (Path("/sdk"), Path("/sdk/adb"), Path("/sdk/emu"))),
            mock.patch.object(kat, "make_results_dir", lambda api: results),
            mock.patch.object(kat, "ensure_avd_exists", lambda ctx: events.append("avd")),
            mock.patch.object(kat, "build", fake_build),
            mock.patch.object(kat, "acquire_emulator", fake_acquire),
            mock.patch.object(kat, "install_apk", fake_install),
            mock.patch.object(kat, "grant_notifications", fake_grant),
            mock.patch.object(kat, "run_tests", fake_tests),
            mock.patch.object(kat, "collect", fake_collect),
            mock.patch.object(kat.signal, "signal", lambda *a: None),
        ]

    def run_main(self, argv, **kwargs):
        with contextlib.ExitStack() as stack:
            for patch in self.patches(**kwargs):
                stack.enter_context(patch)
            stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            stack.enter_context(contextlib.redirect_stderr(io.StringIO()))
            return kat.main(argv)

    def test_success_runs_every_step_in_order_and_closes_the_emulator(self):
        code = self.run_main([str(self.root)])
        self.assertEqual(code, kat.EXIT_OK)
        self.assertEqual(
            self.events,
            ["avd", "build", "acquire", f"install {kat.APP_ID}", f"install {kat.TEST_ID}",
             "grant", "tests", "collect", "shutdown"],
        )
        self.assertIn("outcome", (self.results / "summary.txt").read_text())

    def test_failing_tests_exit_with_one_but_still_collect_and_clean_up(self):
        code = self.run_main([str(self.root)], test_result=(False, "failed (FAILURES!!!)"))
        self.assertEqual(code, kat.EXIT_TESTS)
        self.assertEqual(self.events[-2:], ["collect", "shutdown"])

    def test_build_failure_never_starts_an_emulator(self):
        code = self.run_main([str(self.root)], build_error=kat.Fail(kat.EXIT_BUILD, "build broke"))
        self.assertEqual(code, kat.EXIT_BUILD)
        self.assertNotIn("acquire", self.events)

    def test_interrupt_cleans_up_and_returns_130(self):
        code = self.run_main([str(self.root)], tests_raise=KeyboardInterrupt())
        self.assertEqual(code, kat.EXIT_INTERRUPTED)
        self.assertEqual(self.events[-2:], ["collect", "shutdown"])

    def test_timeout_keeps_its_exit_code(self):
        code = self.run_main(
            [str(self.root)], tests_raise=kat.Fail(kat.EXIT_TIMEOUT, "tests timed out")
        )
        self.assertEqual(code, kat.EXIT_TIMEOUT)
        self.assertEqual(self.events[-1], "shutdown")

    def test_not_a_koine_worktree_stops_before_anything_else(self):
        code = self.run_main([self.tmp.name])
        self.assertEqual(code, kat.EXIT_USAGE)
        self.assertEqual(self.events, [])


if __name__ == "__main__":
    unittest.main()
