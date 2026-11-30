"""Turn `file2video benchmark` calibration files into CSV and Markdown reports; only used in CI."""
import argparse
import csv
from pathlib import Path

MARKER = "file2video-calibration v1"
MODES = {
    (False, False): "base",
    (True, False): "intra",
    (False, True): "chroma",
    (True, True): "intra+chroma",
}
COLUMNS = [
    "platform",
    "scenario",
    "backend",
    "mode",
    "frames",
    "payload_bytes",
    "encode_s",
    "decode_s",
    "total_s",
    "encode_mb_s",
    "decode_mb_s",
    "mp4_bytes",
    "mp4_vs_payload_pct",
    "result",
]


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
        if parent.name.startswith("performance-"):
            return parent.name.removeprefix("performance-")
    return "unknown"


def report_rows(root, override):
    rows = []
    for path in sorted(root.rglob("*.conf")):
        if path.read_text(encoding="utf-8", errors="replace").splitlines()[0:1] != [MARKER]:
            continue
        platform = platform_of(path, root, override)
        scenario = path.stem
        measurements, failures = parse_calibration(path)
        for measurement in measurements:
            payload_mib = measurement["payload"] / (1024 * 1024)
            rows.append(
                {
                    "platform": platform,
                    "scenario": scenario,
                    "backend": measurement["backend"],
                    "mode": MODES[(measurement["intra"], measurement["chroma"])],
                    "frames": measurement["frames"],
                    "payload_bytes": measurement["payload"],
                    "encode_s": f"{measurement['encode_s']:.3f}",
                    "decode_s": f"{measurement['decode_s']:.3f}",
                    "total_s": f"{measurement['encode_s'] + measurement['decode_s']:.3f}",
                    "encode_mb_s": f"{payload_mib / measurement['encode_s']:.2f}",
                    "decode_mb_s": f"{payload_mib / measurement['decode_s']:.2f}",
                    "mp4_bytes": measurement["mp4"],
                    "mp4_vs_payload_pct": f"{measurement['mp4'] / measurement['payload'] * 100:.0f}",
                    "result": "measured",
                }
            )
        for failure in failures:
            rows.append(
                {
                    "platform": platform,
                    "scenario": scenario,
                    "backend": failure["backend"],
                    "mode": MODES[(failure["intra"], failure["chroma"])],
                    "frames": "",
                    "payload_bytes": "",
                    "encode_s": "",
                    "decode_s": "",
                    "total_s": "",
                    "encode_mb_s": "",
                    "decode_mb_s": "",
                    "mp4_bytes": "",
                    "mp4_vs_payload_pct": "",
                    "result": "failed",
                }
            )
    if not rows:
        raise SystemExit(f"no {MARKER} files found under {root}")
    return rows


def write_csv(rows, path):
    with open(path, "w", encoding="utf-8", newline="\n") as file:
        writer = csv.DictWriter(file, fieldnames=COLUMNS)
        writer.writeheader()
        writer.writerows(rows)


def write_markdown(rows, path):
    lines = []
    current = None
    for row in rows:
        key = (row["platform"], row["scenario"])
        if key != current:
            current = key
            lines.append(f"\n### {row['platform']} — {row['scenario']}\n")
            lines.append(
                "| Backend | Mode | Frames | Enc s | Enc MB/s | Dec s | Dec MB/s"
                " | MP4 MB | MP4 vs payload | Result |"
            )
            lines.append("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |")
        if row["result"] == "measured":
            lines.append(
                f"| {row['backend']} | {row['mode']} | {row['frames']} | {row['encode_s']}"
                f" | {row['encode_mb_s']} | {row['decode_s']} | {row['decode_mb_s']}"
                f" | {int(row['mp4_bytes']) / (1024 * 1024):.1f} | {row['mp4_vs_payload_pct']}%"
                f" | {row['result']} |"
            )
        else:
            lines.append(f"| {row['backend']} | {row['mode']} | - | - | - | - | - | - | - | failed |")
    Path(path).write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory scanned recursively for calibration files")
    parser.add_argument("--csv", type=Path, required=True, help="CSV report output path")
    parser.add_argument("--markdown", type=Path, required=True, help="Markdown report output path")
    parser.add_argument(
        "--platform",
        help="platform label for all rows (default: derived from performance-* directories)",
    )
    arguments = parser.parse_args()
    rows = report_rows(arguments.root, arguments.platform)
    write_csv(rows, arguments.csv)
    write_markdown(rows, arguments.markdown)


if __name__ == "__main__":
    main()
