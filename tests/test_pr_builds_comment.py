import io
import json
from contextlib import redirect_stdout
import unittest
from unittest.mock import patch

from scripts import pr_builds_comment as comment
from scripts.publish_release import PLATFORMS as RELEASE_PLATFORMS

REPO = "owner/repo"
URL = f"https://github.com/{REPO}"
SHA = "0a" * 20


def artifact(number, platform, **changes):
    name = f"file2video-0.1.0-{platform}.{RELEASE_PLATFORMS[platform]}"
    return {"id": number, "name": name, "size_in_bytes": 800_000, "expired": False,
            "expires_at": "2027-01-21T11:16:02Z", **changes}


def workflow_run(owner="owner"):
    return {"id": 7, "head_sha": SHA, "head_branch": "topic",
            "head_repository": {"full_name": f"{owner}/repo", "owner": {"login": owner}}}


def job(platform, conclusion, steps):
    return {"name": f"Build and test ({platform})", "conclusion": conclusion, "steps": steps}


class CommentTests(unittest.TestCase):
    def post(self, pull_sha, comments="", newer_after=None):
        """`newer_after`: a new commit comes right after this call."""
        calls = []

        def gh(*args, **options):
            calls.append((args, options))
            path = next(arg for arg in args if arg.startswith("repos/"))
            if path.endswith("/pulls"):
                newer = newer_after and any(newer_after in arg for old, _ in calls for arg in old)
                return json.dumps([{"number": 45, "head": {"sha": "0b" * 20 if newer else pull_sha}}])
            if "/artifacts" in path:
                return json.dumps({"artifacts": [artifact(1, "linux-x86_64")]})
            if "/jobs" in path:
                return json.dumps({"jobs": [job("linux-x86_64", "success", [{}]), job("macos-aarch64", "cancelled", [])]})
            if path.endswith("/runs/7"):
                return json.dumps(workflow_run())
            return comments

        with patch.object(comment, "gh", gh), patch("sys.argv", ["script", "7"]), \
                patch.dict("os.environ", {"GITHUB_REPOSITORY": REPO, "GITHUB_SERVER_URL": "https://github.com"}), \
                redirect_stdout(io.StringIO()):
            comment.main()
        return [args for args, options in calls if "input" in options]

    def test_covers_every_released_platform(self):
        self.assertEqual(set(comment.PLATFORMS), set(RELEASE_PLATFORMS))
        builds = comment.newest_builds([artifact(i, p) for i, p in enumerate(RELEASE_PLATFORMS)], RELEASE_PLATFORMS)
        self.assertEqual(set(builds), set(RELEASE_PLATFORMS))
        body = comment.render(URL, workflow_run(), builds, False)
        self.assertTrue(body.startswith(comment.MARKER))
        self.assertEqual(body.count("⬇️ Download"), 6)
        self.assertIn(f"{URL}/actions/runs/7/artifacts/0", body)
        self.assertNotIn("failed", body)
        self.assertNotIn("WARNING", body)

    def test_reruns_and_unexpected_names(self):
        builds = comment.newest_builds([
            artifact(9, "linux-x86_64"), artifact(3, "linux-x86_64"),
            artifact(4, "macos-x86_64", expired=True),
            artifact(5, "windows-x86_64", name="file2video-0](https://evil.example)-windows-x86_64.zip"),
        ], RELEASE_PLATFORMS)
        self.assertEqual({p: b["id"] for p, b in builds.items()}, {"linux-x86_64": 9})

    def test_only_builds_of_a_successful_job_are_offered(self):
        passed = comment.succeeded([
            job("linux-x86_64", "failure", [{}]), job("windows-x86_64", "success", [{}]),
            job("macos-x86_64", "cancelled", [{}]), {"name": "Other (linux-aarch64)", "conclusion": "success"},
        ])
        self.assertEqual(passed, {"windows-x86_64"})
        builds = comment.newest_builds(
            [artifact(1, "linux-x86_64"), artifact(2, "windows-x86_64"), artifact(3, "linux-aarch64")], passed)
        self.assertEqual(set(builds), {"windows-x86_64"})

    def test_failed_builds_and_forks_are_marked(self):
        body = comment.render(URL, workflow_run("fork"), {}, True)
        self.assertEqual(body.count("Build or tests failed"), 6)
        self.assertIn("[!WARNING]", body)

    def test_a_build_that_never_started_did_not_fail(self):
        waiting = comment.never_started([
            job("macos-aarch64", "cancelled", []), job("macos-x86_64", "cancelled", [{}]),
            job("linux-x86_64", "failure", [{}]), job("windows-x86_64", "success", [{}]),
        ])
        self.assertEqual(waiting, {"macos-aarch64"})
        body = comment.render(URL, workflow_run(), {}, False, waiting)
        self.assertEqual(body.count("no machine free"), 1)
        self.assertEqual(body.count("Build or tests failed"), 5)

    def test_creates_one_comment_and_then_updates_it(self):
        [created] = self.post(SHA)
        self.assertIn("POST", created)
        self.assertIn(f"repos/{REPO}/issues/45/comments", created)
        [updated] = self.post(SHA, "123\n")
        self.assertIn("PATCH", updated)
        self.assertIn(f"repos/{REPO}/issues/comments/123", updated)

    def test_an_outdated_run_does_not_comment(self):
        self.assertEqual(self.post("0b" * 20), [])

    def test_a_commit_that_comes_in_between_counts(self):
        self.assertEqual(self.post(SHA, newer_after="/jobs"), [])


if __name__ == "__main__":
    unittest.main()
