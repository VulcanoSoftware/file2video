"""Post or refresh the pull request comment that links the tested binaries; CI only."""
import argparse
import json
import os
import re
import subprocess


MARKER = "<!-- file2video-pr-builds -->"
BOT = "github-actions[bot]"
PLATFORMS = {
    "windows-x86_64": ("🪟 Windows", "Intel / AMD (x64)"),
    "macos-aarch64": ("🍎 macOS", "Apple Silicon (M1 and newer)"),
    "macos-x86_64": ("🍎 macOS", "Intel"),
    "linux-x86_64": ("🐧 Linux", "Intel / AMD (x64)"),
    "linux-aarch64": ("🐧 Linux", "ARM64"),
    "linux-static-x86_64": ("🐧 Alpine, NixOS (no window)", "Intel / AMD (x64)"),
}
ARTIFACT = re.compile(
    r"file2video-[0-9][0-9A-Za-z.+-]*?-(" + "|".join(PLATFORMS) + r")\.(?:zip|tar\.gz)"
)
HOW_TO = """\
<details>
<summary><b>How do I test this?</b></summary>

Extract the archive and double-click `file2video` to open the window, or open a terminal in the extracted folder for the commands below.

**Windows** (if SmartScreen appears: *More info* → *Run anyway*)
```powershell
.\\file2video.exe encode input.zip video.mp4
.\\file2video.exe decode video.mp4 restored.zip
```

**macOS** (the first line allows the unsigned binary to run)
```bash
xattr -d com.apple.quarantine ./file2video
./file2video encode input.zip video.mp4
./file2video decode video.mp4 restored.zip
```

**Linux**
```bash
./file2video encode input.zip video.mp4
./file2video decode video.mp4 restored.zip
```

FFmpeg is downloaded automatically when it is missing.
</details>"""


def succeeded(jobs):
    """The platforms whose newest job passed all tests."""
    return {
        platform for platform in PLATFORMS for job in jobs
        if job["name"] == f"Build and test ({platform})" and job["conclusion"] == "success"
    }


def newest_builds(artifacts, passed):
    """The latest artifact per platform of `passed`; a re-run can leave older
    ones behind, also of a job that fails now."""
    builds = {}
    for artifact in sorted(artifacts, key=lambda item: item["id"]):
        # A fork controls its artifact names, so accept only the expected ones.
        match = ARTIFACT.fullmatch(artifact["name"])
        if match and match[1] in passed and not artifact["expired"]:
            builds[match[1]] = artifact
    return builds


def never_started(jobs):
    """The platforms whose job was cancelled because GitHub had no machine free."""
    return {
        platform for platform in PLATFORMS for job in jobs
        if job["name"] == f"Build and test ({platform})"
        and job["conclusion"] == "cancelled" and not job["steps"]
    }


def render(repo_url, run, builds, fork, waiting=()):
    sha, run_url = run["head_sha"], f"{repo_url}/actions/runs/{run['id']}"
    lines = [
        MARKER,
        "## 📦 Test builds",
        "",
        f"Built from the latest commit, [`{sha[:7]}`]({repo_url}/commit/{sha}).",
        "",
        "| System | Processor | Download |",
        "| --- | --- | --- |",
    ]
    for platform, (system, processor) in PLATFORMS.items():
        if build := builds.get(platform):
            size = f"{build['size_in_bytes'] / 1e6:.1f} MB"
            cell = f"[**⬇️ Download**]({run_url}/artifacts/{build['id']}) ({size})"
        elif platform in waiting:
            cell = f"⏳ [Not built: GitHub had no machine free]({run_url})"
        else:
            cell = f"❌ [Build or tests failed]({run_url})"
        lines.append(f"| {system} | {processor} | {cell} |")
    lines += ["", HOW_TO, ""]
    if fork:
        lines += ["> [!WARNING]", "> These binaries contain code from a fork. Review it before you run them.", ""]
    note = f"Sign in to GitHub to download. [Build log]({run_url})."
    if builds:
        expiry = min(build["expires_at"] for build in builds.values())[:10]
        note += f" Available until {expiry}."
    lines.append(f"<sub>{note} This comment is updated after every new commit.</sub>")
    return "\n".join(lines) + "\n"


def gh(*args, **options):
    return subprocess.run(
        ["gh", "api", *args], check=True, stdout=subprocess.PIPE, encoding="utf-8", **options
    ).stdout


def update_comment(repo, number, body):
    ids = gh(
        "--paginate", f"repos/{repo}/issues/{number}/comments?per_page=100", "--jq",
        f'.[] | select(.user.login == "{BOT}" and (.body | startswith("{MARKER}"))) | .id',
    ).split()
    method, path = (
        ("PATCH", f"repos/{repo}/issues/comments/{ids[0]}") if ids
        else ("POST", f"repos/{repo}/issues/{number}/comments")
    )
    print(gh("--method", method, path, "--input", "-", "--jq", ".html_url",
             input=json.dumps({"body": body})).strip())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_id", type=int)
    parser.add_argument("--dry-run", action="store_true", help="print the comment instead of posting it")
    args = parser.parse_args()
    repo = os.environ["GITHUB_REPOSITORY"]
    repo_url = f"{os.environ.get('GITHUB_SERVER_URL', 'https://github.com')}/{repo}"

    run = json.loads(gh(f"repos/{repo}/actions/runs/{args.run_id}"))
    head = run["head_repository"]
    if head is None:
        print("The head repository no longer exists")
        return
    artifacts = json.loads(gh(f"repos/{repo}/actions/runs/{args.run_id}/artifacts?per_page=100"))
    # Only the newest attempt of every job.
    jobs = json.loads(gh(f"repos/{repo}/actions/runs/{args.run_id}/jobs?filter=latest&per_page=100"))["jobs"]
    builds = newest_builds(artifacts["artifacts"], succeeded(jobs))
    body = render(repo_url, run, builds, head["full_name"] != repo, never_started(jobs))
    pulls = json.loads(gh(
        "--method", "GET", f"repos/{repo}/pulls", "-f", "state=open",
        "-f", f"head={head['owner']['login']}:{run['head_branch']}",
    ))
    # An older run can finish last; it must not replace the newest builds.
    # Asked last, because a new commit can come at any moment.
    numbers = [pull["number"] for pull in pulls if pull["head"]["sha"] == run["head_sha"]]
    if not numbers:
        print(f"{run['head_sha']} is not the latest commit of an open pull request")
        return
    for number in numbers:
        if args.dry_run:
            print(f"Pull request {number}:\n{body}")
        else:
            update_comment(repo, number, body)


if __name__ == "__main__":
    main()
