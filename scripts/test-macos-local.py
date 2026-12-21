#!/usr/bin/env python3
"""Run the installed model and synthetic speech/vision checks with IP traffic denied."""
import json
import os
from pathlib import Path
import platform
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
CLI = Path("/Applications/Skyhand.app/Contents/MacOS/skyhand")
PROFILE = """(version 1)
(allow default)
(deny network-outbound (remote ip "*:*"))
(deny network-inbound (local ip "*:*"))"""


def main():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        sys.exit("This check requires an Apple silicon Mac.")
    if not CLI.is_file():
        sys.exit("Install Skyhand in Applications first.")
    # Build before applying the test sandbox. Cargo may only use cached crates.
    build = subprocess.check_output([
        "cargo", "test", "--locked", "--release", "--offline", "-p", "skyhand-inference",
        "--features", "voice", "--lib", "--no-run", "--message-format=json",
    ], text=True, cwd=ROOT)
    binaries = [row["executable"] for row in map(json.loads, build.splitlines())
                if row.get("executable") and row["target"]["name"] == "skyhand_inference"]
    if len(binaries) != 1:
        sys.exit("Could not identify the local inference test executable.")

    # Keep the private Unix socket for the local model. No inherited API keys,
    # developer CLI paths or remote provider configuration in these processes.
    env = {key: os.environ[key] for key in ("HOME", "USER", "TMPDIR", "LANG", "SKYHAND_HOME")
           if key in os.environ}
    env["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"

    def offline(*args):
        subprocess.run(["/usr/bin/sandbox-exec", "-p", PROFILE, *args],
                       env=env, check=True, timeout=180)

    # Fail closed if the OS did not enforce the policy. Send no bytes.
    offline(sys.executable, "-c", """
import errno, socket, sys
with socket.socket() as sock:
    if sock.connect_ex(("127.0.0.1", 9)) not in (errno.EACCES, errno.EPERM):
        sys.exit("IP access was not blocked")
""")
    print("IP networking blocked for the following checks.", flush=True)
    offline(CLI, "doctor", "--test-local-model")
    tests = ["builtin::tests::local_planner_checks_fields_and_searches",
             "builtin::tests::verified_local_vision_sample",
             "voice::tests::macos_consecutive_voice_requests",
             "voice::tests::spoken_question_and_search_plan",
             "voice::tests::spoken_question_about_a_saved_page"]
    listing = subprocess.check_output(
        ["/usr/bin/sandbox-exec", "-p", PROFILE, binaries[0], "--ignored", "--list"],
        env=env, text=True, timeout=20)
    if any(f"{test}: test" not in listing.splitlines() for test in tests):
        sys.exit("Expected local test missing from this build.")
    offline(binaries[0], "--ignored", "--exact", "--nocapture", "--test-threads=1", *tests)


if __name__ == "__main__":
    main()
