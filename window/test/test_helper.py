# SPDX-License-Identifier: GPL-2.0-or-later
"""The helper (glassine-install-helper) against a stand-in installer program: what it passes on,
what it refuses, that the installation outlives the caller, how it ends, and that a cut run
carries on from its record. Run: python3 -m unittest discover -s window/test"""
import json
import os
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
HELPER = os.path.join(HERE, "..", "glassine-install-helper")

FAKE = textwrap.dedent(
    """\
    #!/bin/sh
    # a stand-in for glassine-install: facts, an install that writes a record and events, resume
    case "$1" in
    inspect) echo '{"format":1,"storage":{"disks":[]}}' ;;
    install|resume)
        rec=''; mode=$1
        while [ $# -gt 0 ]; do [ "$1" = --record ] && rec=$2; shift; done
        [ "$mode" = install ] && echo '{"steps":[{"step":"s1","state":"done"}]}' > "$rec"
        [ -n "$FAKE_SLEEP" ] && sleep "$FAKE_SLEEP"
        echo '{"event":"note","line":"hello"}'
        echo '{"event":"progress","step":"s1","done":5,"total":10}'
        if [ -f "$rec.cancel" ]; then echo '{"event":"end","outcome":"failed","message":"stopped"}'; exit 1; fi
        if [ -n "$FAKE_FAIL" ]; then echo "boom" >&2; exit 1; fi
        echo '{"event":"end","outcome":"complete","message":"done"}'
        ;;
    esac
    """
)


class Helper(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.TemporaryDirectory()
        r = self.t.name
        self.fake = os.path.join(r, "glassine-install")
        with open(self.fake, "w") as f:
            f.write(FAKE)
        os.chmod(self.fake, 0o755)
        os.makedirs(os.path.join(r, "release"))
        with open(os.path.join(r, "release", "release.json"), "w") as f:
            f.write('{"format":1,"artifacts":{}}')
        with open(os.path.join(r, "settings"), "w") as f:
            f.write("language=de\nkeyboard=de\n")
        self.conf = os.path.join(r, "helper.conf")
        with open(self.conf, "w") as f:
            f.write(
                f"installer={self.fake}\ndescription={r}/uefi-pc.toml\nrelease_dir={r}/release\nrecords={r}/records\n"
                f"settings={r}/settings\nstate={r}/state\ndeveloper=yes\n"
            )
        os.makedirs(os.path.join(r, "records"))
        self.env = dict(os.environ, GLASSINE_INSTALLER_CONF=self.conf)

    def tearDown(self):
        self.t.cleanup()

    def ask(self, verb, req=None, **env):
        e = dict(self.env, **env)
        r = subprocess.run([sys.executable, HELPER, verb], input=json.dumps(req or {}), capture_output=True, text=True, env=e, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def start(self, **env):
        plan = json.dumps({"status": "ready"})
        return self.ask("install-start", {"answers": {"choices": {"language": "de", "target-disk": "disk1"}, "hardware": {}, "developer": True},
                                          "plan": plan, "confirmation": "Install as planned"}, **env)

    def wait_end(self, tries=100):
        since = 0
        events = []
        for _ in range(tries):
            st = self.ask("install-state", {"since": since})
            events += st["events"]
            since = st["next"]
            if st["ended"]:
                return st, events
            time.sleep(0.1)
        self.fail("the installation didn't end")

    def test_hello_says_what_the_drive_carries(self):
        h = self.ask("hello")
        self.assertEqual(h["channel"], 1)
        self.assertEqual(h["settings"], {"language": "de", "keyboard": "de"})
        self.assertEqual(h["release"]["name"], "release")
        self.assertTrue(h["developer"])
        self.assertIsNone(h["previous"])

    def test_facts_are_the_installers(self):
        self.assertEqual(json.loads(self.ask("facts")["facts"])["format"], 1)

    def test_an_installation_runs_to_its_end_with_records(self):
        r = self.start()
        self.assertTrue(r["ok"], r)
        st, events = self.wait_end()
        self.assertEqual(st["ended"]["outcome"], "complete")
        kinds = [e["event"] for e in events]
        self.assertIn("progress", kinds)
        self.assertEqual(kinds[-1], "end")
        self.assertIn('"s1"', st["record"])
        self.assertEqual(self.ask("hello")["previous"]["state"], "complete")

    def test_the_arguments_are_the_confirmed_plan_and_the_answers_only(self):
        self.start()
        self.wait_end()
        argv = open(os.path.join(self.t.name, "state", "run.json")).read()
        rec = json.loads(argv)["record"]
        plan = os.path.join(os.path.dirname(rec), "confirmed-plan.json")
        self.assertEqual(json.load(open(plan)), {"status": "ready"})

    def test_a_failure_without_an_end_record_is_made_one(self):
        self.start(FAKE_FAIL="1")
        st, _ = self.wait_end()
        self.assertEqual(st["ended"]["outcome"], "failed")
        self.assertIn("boom", st["ended"]["message"])

    def test_the_installation_outlives_its_caller_and_is_found_again(self):
        self.start(FAKE_SLEEP="1.5")
        # a second window: hello finds it running, the state is read on
        h = self.ask("hello")
        self.assertEqual(h["previous"]["state"], "running")
        self.assertIn("steps", h["previous"]["record"])
        st, _ = self.wait_end(tries=200)
        self.assertEqual(st["ended"]["outcome"], "complete")

    def test_one_installation_at_a_time(self):
        self.start(FAKE_SLEEP="1.5")
        r = self.start()
        self.assertEqual(r["error"], "refused")
        self.wait_end(tries=200)

    def test_stop_makes_the_cancel_file_and_the_end_is_stopped(self):
        self.start(FAKE_SLEEP="1.5")
        self.assertTrue(self.ask("install-stop")["ok"])
        st, _ = self.wait_end(tries=200)
        self.assertEqual(st["ended"]["outcome"], "stopped")

    def test_resume_carries_on_from_the_record(self):
        self.start(FAKE_FAIL="1")
        self.wait_end()
        r = self.ask("install-resume")
        self.assertTrue(r["ok"], r)
        st, _ = self.wait_end()
        self.assertEqual(st["ended"]["outcome"], "complete")

    def test_refusals(self):
        bad = [
            {"answers": {"choices": {"language": "de; reboot"}}, "plan": "{}", "confirmation": "x"},
            {"answers": {"choices": {"a b": "de"}}, "plan": "{}", "confirmation": "x"},
            {"answers": {}, "plan": "{}", "confirmation": ""},
            {"answers": {}, "plan": "", "confirmation": "x"},
            {"answers": {"hardware": {"cable": "yes"}}, "plan": "{}", "confirmation": "x"},
        ]
        for req in bad:
            self.assertEqual(self.ask("install-start", req).get("error"), "refused", req)
        self.assertFalse(os.listdir(os.path.join(self.t.name, "records")), "nothing was made")

    def test_no_configuration_is_no_installer_session(self):
        r = self.ask("hello", GLASSINE_INSTALLER_CONF="/nonexistent")
        self.assertEqual(r["error"], "refused")

    def test_an_unknown_verb_is_refused_by_the_program(self):
        r = subprocess.run([sys.executable, HELPER, "rm-rf"], input="{}", capture_output=True, text=True, env=self.env)
        self.assertEqual(r.returncode, 2)


if __name__ == "__main__":
    unittest.main()
