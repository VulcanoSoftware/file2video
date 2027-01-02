"""The command builder of the website, in a page that is only pretended."""

import json
from pathlib import Path
import re
import shutil
import subprocess
import unittest

DOCS = Path(__file__).resolve().parent.parent / "docs"

PAGE = """
const fs = require("fs");
const [script, ids, steps] = JSON.parse(fs.readFileSync(0, "utf8"));
const made = [];
const node = () => {
  const events = {};
  const own = {
    value: "", checked: false, files: [], style: {}, dataset: {}, options: [],
    addEventListener: (name, run) => (events[name] ||= []).push(run),
    fire: (name) => (events[name] || []).forEach((run) => run({ target: self, preventDefault() {} })),
    classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    querySelectorAll: () => [], querySelector: () => null,
  };
  const self = new Proxy(own, {
    get: (own, name) => (name in own ? own[name] : () => {}),
    set: (own, name, value) => { own[name] = value; return true; },
  });
  made.push(self);
  return self;
};
const nodes = Object.fromEntries(ids.map((id) => [id, node()]));
globalThis.document = {
  getElementById: (id) => nodes[id] || null, createElement: node, createTextNode: node,
  querySelectorAll: () => [], querySelector: () => null, addEventListener() {},
};
globalThis.window = globalThis;
(0, eval)(script);
const answers = steps.map(({ file, press, show = "b-command", ...fields }) => {
  for (const [id, value] of Object.entries(fields)) {
    nodes[id][typeof value === "boolean" ? "checked" : "value"] = value;
    nodes[id].fire("input");
  }
  if (file !== undefined) {
    nodes["b-source-file"].files = file ? [file] : [];
    nodes["b-source-file"].fire("change");
  }
  if (press) nodes[press].fire("click");
  return show === "text" ? made.map((one) => one.textContent).filter((text) => typeof text === "string").join("|") : nodes[show].value;
});
console.log(JSON.stringify(answers));
process.exit(0);
"""


@unittest.skipUnless(shutil.which("node"), "Node.js runs the page")
class BuilderTests(unittest.TestCase):
    def commands(self, *steps):
        page = (DOCS / "index.html").read_text(encoding="utf-8")
        (config,) = re.findall(r"<script>(.*?)</script>", page, re.S)
        script = config + (DOCS / "builder.js").read_text(encoding="utf-8")
        ids = re.findall(r'id="([^"]+)"', page)
        done = subprocess.run(
            ["node", "-e", PAGE],
            input=json.dumps([script, ids, steps]),
            capture_output=True,
            encoding="utf-8",
        )
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_only_a_chosen_file_has_a_known_number_of_videos(self):
        gibibyte = 1 << 30
        size = {"b-source-size": str(2 * gibibyte), "b-split": "1GB"}
        names = ["photos", "photos.2026", "a/photos/", "movie.mkv"]
        typed = self.commands(*({**size, "b-source-name": name} for name in names))
        for name, command in zip(names, typed):
            with self.subTest(name):
                self.assertIn("--split 1GB", command)
                self.assertRegex(command, r"# file2video decode \S*part1of<N>")
        chosen, changed = self.commands(
            {**size, "file": {"name": "LICENSE", "size": 2 * gibibyte + 1}},
            {"b-source-name": "photos"},
        )
        self.assertIn("\nfile2video decode LICENSE.part1of3.mp4", chosen)
        self.assertIn("encode photos photos.mp4", changed)
        self.assertIn("photos.part1of<N>", changed)

    def test_missing_videos_only_count_for_a_split(self):
        plain, moved, whole = self.commands({"b-split": "1GB"}, {"b-missing": "moved"}, {"b-split": ""})
        self.assertNotIn("--missing", plain)
        self.assertIn("--split 1GB --missing moved", moved)
        self.assertNotIn("--missing", whole)

    def test_a_website_limits_the_size_of_pictures(self):
        def size(**fields):
            large = {"b-source-size": "300000000", "show": "text"}
            (text,) = self.commands({**large, **{name.replace("_", "-"): value for name, value in fields.items()}})
            return re.findall(r"\((\d+)\u00d7(\d+), \d bits", text)[-1]

        self.assertEqual(size(b_online=True), ("3840", "2160"))
        self.assertEqual(size(b_youtube="unlisted"), ("3840", "2160"))
        self.assertEqual(size(b_rumble="rumble"), ("1920", "1080"))
        self.assertEqual(size(b_vk="vk=public"), ("1920", "1080"))
        # Chosen sizes stay.
        self.assertEqual(size(b_rumble="rumble", b_width="3840", b_height="2160"), ("3840", "2160"))

    def test_an_upload_implies_what_youtube_needs(self):
        plain, unlisted, private, split = self.commands(
            {"b-youtube": ""}, {"b-youtube": "unlisted"}, {"b-youtube": "private"}, {"b-split": "1GB"}
        )
        self.assertNotIn("--youtube", plain)
        self.assertRegex(unlisted, r"--youtube\s")
        self.assertIn("decode <the link", unlisted)
        self.assertIn("links of all videos", unlisted)
        for implied in ("--online", "--split"):
            self.assertNotIn(implied, unlisted)
        self.assertIn("--youtube=private", private)
        self.assertNotIn("<the link", private)
        self.assertIn("--split 1GB", split)

    def test_other_websites_get_the_video_that_they_need(self):
        unlisted, public, rumble, sizes, dense = self.commands(
            {"b-odysee": "odysee=unlisted", "b-youtube": ""},
            {"b-odysee": "odysee=public"},
            {"b-odysee": "", "b-rumble": "rumble"},
            {"b-split": "1GB"},
            {"b-rumble": "", "b-split": "", "b-odysee": "odysee=unlisted", "b-stealth-toggle": "on", "b-stealth-dense": True},
        )
        self.assertRegex(unlisted, r"--odysee\s")
        self.assertNotIn("--online", unlisted)
        self.assertIn("decode <the link", unlisted)
        self.assertIn("--odysee=public", public)
        self.assertIn("--site rumble", rumble)
        self.assertIn("decode <the link", rumble)
        for implied in ("--online", "--split"):
            self.assertNotIn(implied, rumble)
        self.assertIn("--split 1GB", sizes)
        self.assertIn("--stealth-dense", dense)
        vk, everybody, sent = self.commands(
            {"b-vk": "vk=unlisted"}, {"b-vk": "vk=public"}, {"b-vk": "", "b-rumble": "rumble=public"}
        )
        self.assertRegex(vk, r"--vk\s")
        self.assertIn("--vk=public", everybody)
        self.assertRegex(sent, r"--rumble\s")
        for command in (vk, everybody, sent):
            self.assertIn("decode <the link that encode prints>", command)
            for implied in ("--online", "--split", "--site"):
                self.assertNotIn(implied, command)

    def test_a_video_can_go_to_several_websites(self):
        fields = {"b-youtube": "unlisted", "b-odysee": "odysee=public", "b-rumble": "rumble", "b-rutube": "rutube"}
        several, sizes = self.commands({**fields, "b-online": True, "b-stealth-dense": True}, {"b-split": "1GB"})
        for option in ("--youtube", "--odysee=public", "--site rumble,rutube"):
            self.assertIn(option, several)
        # One of them destroys every other kind of video.
        for implied in ("--online", "--split", "--stealth-dense"):
            self.assertNotIn(implied, several)
        self.assertIn("decode <the link that encode prints>", several)
        self.assertIn("--split 1GB", sizes)

    def test_photos_can_stay_as_they_are(self):
        plain, off = self.commands({"b-photos": False}, {"b-photos": True})
        self.assertNotIn("--photos", plain)
        self.assertIn("--photos false", off)
        config = {"press": "b-to-config", "show": "output"}
        plain, off = self.commands(config, {"b-photos": True, **config})
        self.assertNotIn("photos =", plain)
        self.assertIn("\nphotos = off\n", off)


if __name__ == "__main__":
    unittest.main()
