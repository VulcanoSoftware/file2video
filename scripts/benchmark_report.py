"""Turn `file2video benchmark` calibration files into a Markdown report; only used in CI."""
import argparse
import datetime
import re
from pathlib import Path

MARKER = "file2video-calibration v1"
MODES = {
    (False, False): "base",
    (True, False): "intra",
    (False, True): "chroma",
    (True, True): "intra+chroma",
}
HARDWARE_HEADING = "### Hardware — "
SCENARIO_PATTERN = re.compile(r"^(?P<preset>.+)-block(?P<block>\d+)$")


def parse_calibration(path):
    measurements, failures = [], []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if line.startswith("measured = "):
            fields = line.removeprefix("measured = ").split("|")
            if len(fields) != 8:
                raise SystemExit(f"{path}: expected 8 |-separated fields in measured line")
            measurements.append(
                {
                    "backend": fields[0].strip(),
                    "intra": fields[1].strip() == "1",
                    "chroma": fields[2].strip() == "1",
                    "frames": int(fields[3]),
                    "payload": int(fields[4]),
                    "encode_s": float(fields[5]),
                    "decode_s": float(fields[6]),
                    "mp4": int(fields[7]),
                }
            )
        elif line.startswith("failed = "):
            fields = line.removeprefix("failed = ").split("|")
            if len(fields) != 3:
                raise SystemExit(f"{path}: expected 3 |-separated fields in failed line")
            failures.append(
                {
                    "backend": fields[0].strip(),
                    "intra": fields[1].strip() == "1",
                    "chroma": fields[2].strip() == "1",
                }
            )
    return measurements, failures


def platform_of(path, root, override):
    if override:
        return override
    for parent in path.relative_to(root).parents:
        name = parent.name
        if name.startswith("performance-"):
            label = name.removeprefix("performance-")
            scenario = path.stem
            if label.endswith(f"-{scenario}"):
                label = label[: -len(scenario) - 1]
            return label
    return "unknown"


def load_hardware_file(path):
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    if not lines or not lines[0].startswith(HARDWARE_HEADING):
        raise SystemExit(f"{path}: first line must be '{HARDWARE_HEADING}<platform>'")
    platform = lines[0].removeprefix(HARDWARE_HEADING).strip()
    if not platform:
        raise SystemExit(f"{path}: hardware heading has no platform label")
    return platform, [line for line in lines[1:] if line.strip()]


def format_mib(payload_bytes):
    return f"{payload_bytes / (1024 * 1024):.1f} MiB ({payload_bytes:,} bytes)"


def scenario_parameters(scenario, measurements, resolution):
    rows = []
    match = SCENARIO_PATTERN.match(scenario)
    if match:
        rows.append(("x264 preset", match.group("preset")))
        rows.append(("Block size", f"{match.group('block')} px"))
    if measurements:
        payload = max(measurement["payload"] for measurement in measurements)
        rows.append(("Payload size", format_mib(payload)))
        rows.append(("Video resolution", resolution or "1920x1080"))
        frames = max(measurement["frames"] for measurement in measurements)
        rows.append(("Video frames", str(frames)))
    return rows


def parameters_table(rows):
    lines = []
    if rows:
        lines.append("| Parameter | Value |")
        lines.append("| --- | --- |")
        for name, value in rows:
            lines.append(f"| {name} | {value} |")
    return lines


def results_table(measurements, failures):
    lines = [
        "| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s"
        " | Total s | MP4 MB | MP4 vs payload | Result |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for measurement in measurements:
        payload_mib = measurement["payload"] / (1024 * 1024)
        total_s = measurement["encode_s"] + measurement["decode_s"]
        lines.append(
            f"| {measurement['backend']} | {MODES[(measurement['intra'], measurement['chroma'])]}"
            f" | {measurement['frames']} | {measurement['encode_s']:.3f}"
            f" | {payload_mib / measurement['encode_s']:.2f} | {measurement['decode_s']:.3f}"
            f" | {payload_mib / measurement['decode_s']:.2f} | {total_s:.3f}"
            f" | {measurement['mp4'] / (1024 * 1024):.1f}"
            f" | {measurement['mp4'] / measurement['payload'] * 100:.0f}% | measured |"
        )
    for failure in failures:
        lines.append(
            f"| {failure['backend']} | {MODES[(failure['intra'], failure['chroma'])]}"
            " | - | - | - | - | - | - | - | - | failed |"
        )
    return lines


def report(root, override, hardware, resolution, meta):
    scenarios = []
    for path in sorted(root.rglob("*.conf")):
        if path.read_text(encoding="utf-8", errors="replace").splitlines()[0:1] != [MARKER]:
            continue
        scenario = path.stem
        platform = platform_of(path, root, override)
        measurements, failures = parse_calibration(path)
        scenarios.append(
            {
                "platform": platform,
                "scenario": scenario,
                "measurements": measurements,
                "failures": failures,
            }
        )
    if not scenarios:
        raise SystemExit(f"no {MARKER} files found under {root}")

    lines = ["# file2video benchmark results", ""]
    meta_rows = list(meta)
    generated = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")
    meta_rows.append(("Generated", generated))
    lines.extend(parameters_table(meta_rows))

    platforms = []
    for scenario in scenarios:
        if scenario["platform"] not in platforms:
            platforms.append(scenario["platform"])

    lines.extend(["", "## Overview", ""])
    lines.append("| Platform | Scenario | Best encode | Best decode | Status |")
    lines.append("| --- | --- | ---: | ---: | --- |")
    for scenario in scenarios:
        measured = scenario["measurements"]
        if measured:
            payload_mib = max(m["payload"] for m in measured) / (1024 * 1024)
            best_enc = max(measured, key=lambda m: m["encode_s"])
            best_dec = max(measured, key=lambda m: m["decode_s"])
            encode = f"{payload_mib / best_enc['encode_s']:.2f} MB/s ({MODES[(best_enc['intra'], best_enc['chroma'])]})"
            decode = f"{payload_mib / best_dec['decode_s']:.2f} MB/s ({MODES[(best_dec['intra'], best_dec['chroma'])]})"
            status = "partial" if scenario["failures"] else "measured"
        else:
            encode, decode, status = "-", "-", "failed"
        lines.append(
            f"| {scenario['platform']} | {scenario['scenario']} | {encode} | {decode} | {status} |"
        )

    for platform in platforms:
        lines.extend(["", f"## {platform}", ""])
        if platform in hardware:
            lines.extend(hardware[platform])
        for scenario in (s for s in scenarios if s["platform"] == platform):
            lines.extend(["", f"### {scenario['scenario']}", ""])
            parameters = scenario_parameters(scenario["scenario"], scenario["measurements"], resolution)
            lines.extend(parameters_table(parameters))
            lines.append("")
            lines.extend(results_table(scenario["measurements"], scenario["failures"]))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory scanned recursively for calibration files")
    parser.add_argument("--markdown", type=Path, required=True, help="Markdown report output path")
    parser.add_argument(
        "--platform",
        help="platform label for all rows (default: derived from performance-* directories)",
    )
    parser.add_argument(
        "--hardware",
        type=Path,
        action="append",
        default=[],
        help="hardware description file; its first line must be '### Hardware — <platform>'",
    )
    parser.add_argument("--resolution", help="video resolution used by the benchmark, e.g. 1920x1080")
    parser.add_argument(
        "--meta",
        action="append",
        default=[],
        metavar="NAME=VALUE",
        help="run-level metadata row rendered in the report header (repeatable)",
    )
    arguments = parser.parse_args()
    hardware = {}
    for path in arguments.hardware:
        platform, lines = load_hardware_file(path)
        hardware[platform] = lines
    meta = []
    for item in arguments.meta:
        name, separator, value = item.partition("=")
        if not separator:
            raise SystemExit(f"--meta expects NAME=VALUE, found '{item}'")
        meta.append((name, value))
    markdown = report(arguments.root, arguments.platform, hardware, arguments.resolution, meta)
    arguments.markdown.write_text(markdown, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
