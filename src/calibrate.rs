//! Hardware calibration: measurements produced by `benchmark`, saved next to
//! the program, and reused by `encode` with an optimise target so the best
//! backend and frame mode for this machine is picked without benchmarking
//! again. The file records a hardware and FFmpeg fingerprint, so a driver
//! upgrade or a hardware change automatically triggers a fresh calibration.

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use std::path::Path;

/// What to optimise for when encoding. `Off` keeps the explicitly configured
/// backend and frame mode, i.e. the pre-optimisation behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Target {
    Off,
    Smallest,
    Fastest,
    Balanced,
}

impl Target {
    pub fn from_name(name: &str) -> Option<Target> {
        Some(match name {
            "off" | "none" => Target::Off,
            "smallest" | "size" => Target::Smallest,
            "fastest" | "speed" => Target::Fastest,
            "balanced" | "balance" => Target::Balanced,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Target::Off => "off",
            Target::Smallest => "smallest",
            Target::Fastest => "fastest",
            Target::Balanced => "balanced",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Measurement {
    /// Short backend name: "cpu" or a GPU encoder name such as "amf".
    pub backend: String,
    pub intra: bool,
    pub chroma: bool,
    pub frames: u64,
    pub payload: u64,
    pub encode_s: f64,
    pub decode_s: f64,
    pub mp4: u64,
}

impl Measurement {
    fn seconds_per_byte(&self) -> f64 {
        (self.encode_s + self.decode_s) / self.payload.max(1) as f64
    }

    fn size_ratio(&self) -> f64 {
        self.mp4 as f64 / self.payload.max(1) as f64
    }

    fn fields(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{:.3}|{:.3}|{}",
            self.backend,
            u8::from(self.intra),
            u8::from(self.chroma),
            self.frames,
            self.payload,
            self.encode_s,
            self.decode_s,
            self.mp4
        )
    }

    fn score(&self, target: Target, time: &Span, size: &Span) -> f64 {
        match target {
            Target::Off => 0.0,
            Target::Smallest => self.size_ratio(),
            Target::Fastest => self.seconds_per_byte(),
            Target::Balanced => {
                (self.seconds_per_byte() - time.min) / time.width
                    + (self.size_ratio() - size.min) / size.width
            }
        }
    }
}

/// Range of a metric across the candidate rows, for min-max normalisation.
struct Span {
    min: f64,
    width: f64,
}

impl Span {
    fn new(values: impl Iterator<Item = f64>) -> Span {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for value in values {
            min = min.min(value);
            max = max.max(value);
        }
        if min.is_finite() {
            Span {
                min,
                width: (max - min).max(f64::EPSILON * 8.0),
            }
        } else {
            Span {
                min: 0.0,
                width: 0.0,
            }
        }
    }
}

/// A stealth measurement. The profile names everything besides the encoder
/// that decides the result: the layer settings and the background video.
#[derive(Clone, Debug)]
pub struct Stealth {
    pub profile: String,
    pub preset: String,
    pub crf: u8,
    pub result: Measurement,
}

/// Stealth rows kept in the file; the oldest backgrounds make room first.
const MAX_STEALTH_ROWS: usize = 200;

#[derive(Clone, Debug, Default)]
pub struct Failure {
    pub backend: String,
    pub intra: bool,
    pub chroma: bool,
}

#[derive(Debug)]
pub struct Calibration {
    pub fingerprint: String,
    pub saved: u64,
    pub measurements: Vec<Measurement>,
    pub failures: Vec<Failure>,
    pub stealth: Vec<Stealth>,
}

pub const FILE_NAME: &str = "file2video-calibration.conf";

const MARKER: &str = "file2video-calibration v1";

fn saved_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn flag(field: &str) -> Result<bool> {
    match field.trim() {
        "1" => Ok(true),
        "0" => Ok(false),
        other => bail!("expected 0 or 1, found '{other}'"),
    }
}

fn parse_measurement(value: &str) -> Result<Measurement> {
    let fields: Vec<&str> = value.split('|').collect();
    if fields.len() != 8 {
        bail!("expected 8 |-separated fields");
    }
    Ok(Measurement {
        backend: fields[0].trim().to_owned(),
        intra: flag(fields[1])?,
        chroma: flag(fields[2])?,
        frames: fields[3].trim().parse()?,
        payload: fields[4].trim().parse()?,
        encode_s: fields[5].trim().parse()?,
        decode_s: fields[6].trim().parse()?,
        mp4: fields[7].trim().parse()?,
    })
}

fn parse_failure(value: &str) -> Result<Failure> {
    let fields: Vec<&str> = value.split('|').collect();
    if fields.len() != 3 {
        bail!("expected 3 |-separated fields");
    }
    Ok(Failure {
        backend: fields[0].trim().to_owned(),
        intra: flag(fields[1])?,
        chroma: flag(fields[2])?,
    })
}

fn parse_stealth(value: &str) -> Result<Stealth> {
    let fields: Vec<&str> = value.splitn(4, '|').collect();
    if fields.len() != 4 {
        bail!("expected a profile, preset, CRF and measurement");
    }
    Ok(Stealth {
        profile: fields[0].trim().to_owned(),
        preset: fields[1].trim().to_owned(),
        crf: fields[2].trim().parse()?,
        result: parse_measurement(fields[3])?,
    })
}

/// The best row for the target; time and size are normalised against the
/// other candidates.
fn best<T>(rows: Vec<T>, target: Target, measured: impl Fn(&T) -> &Measurement) -> Option<T> {
    if target == Target::Off {
        return None;
    }
    let time = Span::new(rows.iter().map(|row| measured(row).seconds_per_byte()));
    let size = Span::new(rows.iter().map(|row| measured(row).size_ratio()));
    let score = |row: &T| measured(row).score(target, &time, &size);
    rows.into_iter()
        .min_by(|a, b| score(a).total_cmp(&score(b)))
}

impl Calibration {
    pub fn new(fingerprint: String) -> Calibration {
        Calibration {
            fingerprint,
            saved: saved_now(),
            measurements: Vec::new(),
            failures: Vec::new(),
            stealth: Vec::new(),
        }
    }

    /// Whether the regular (cell) format was measured, not only stealth.
    pub fn has_cells(&self) -> bool {
        !self.measurements.is_empty() || !self.failures.is_empty()
    }

    /// Replaces the measurements of one stealth profile.
    pub fn set_stealth(&mut self, profile: &str, rows: &[Stealth]) {
        self.stealth.retain(|row| row.profile != profile);
        self.stealth.extend_from_slice(rows);
        let excess = self.stealth.len().saturating_sub(MAX_STEALTH_ROWS);
        self.stealth.drain(..excess);
    }

    /// Picks the best stealth measurement of exactly this profile.
    pub fn choose_stealth(&self, target: Target, profile: &str) -> Option<&Stealth> {
        let rows = self.stealth.iter().filter(|row| row.profile == profile);
        best(rows.collect(), target, |row| &row.result)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut text = String::new();
        text.push_str(MARKER);
        text.push_str("\nfingerprint = ");
        text.push_str(&self.fingerprint);
        text.push_str("\nsaved = ");
        text.push_str(&self.saved.to_string());
        text.push('\n');
        for failed in &self.failures {
            text.push_str(&format!(
                "failed = {}|{}|{}\n",
                failed.backend,
                u8::from(failed.intra),
                u8::from(failed.chroma)
            ));
        }
        for measurement in &self.measurements {
            text.push_str(&format!("measured = {}\n", measurement.fields()));
        }
        for row in &self.stealth {
            text.push_str(&format!(
                "stealth = {}|{}|{}|{}\n",
                row.profile,
                row.preset,
                row.crf,
                row.result.fields()
            ));
        }
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            crate::download::make_folder(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        std::fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
    }

    /// Loads the calibration file; `None` when it does not exist yet.
    pub fn load(path: &Path) -> Result<Option<Calibration>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("could not read the calibration file {}", path.display())
                });
            }
        };
        parse_calibration(&text, path).map(Some)
    }

    pub fn is_fresh(&self, fingerprint: &str) -> bool {
        self.fingerprint == fingerprint
    }

    /// Picks the best measurement for the target among the rows that respect
    /// the explicitly configured backend and frame modes. Rows outside those
    /// constraints never win; `None` means no measured candidate matches.
    pub fn choose(
        &self,
        target: Target,
        backend: Option<&str>,
        intra: Option<bool>,
        chroma: Option<bool>,
    ) -> Option<&Measurement> {
        let candidates: Vec<&Measurement> = self
            .measurements
            .iter()
            .filter(|row| row.backend == backend.unwrap_or(&row.backend))
            .filter(|row| row.intra == intra.unwrap_or(row.intra))
            .filter(|row| row.chroma == chroma.unwrap_or(row.chroma))
            .collect();
        best(candidates, target, |row| row)
    }
}

fn parse_calibration(text: &str, path: &Path) -> Result<Calibration> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(MARKER) {
        bail!(
            "{} is not a file2video calibration file; delete it and run the benchmark again",
            path.display()
        );
    }
    let mut fingerprint = None;
    let mut saved = 0u64;
    let mut measurements = Vec::new();
    let mut failures = Vec::new();
    let mut stealth = Vec::new();
    for (index, raw) in lines.enumerate() {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let number = index + 2;
        let (key, value) = raw.split_once('=').ok_or_else(|| {
            anyhow::anyhow!(
                "{}:{number}: expected 'key = value' (found '{raw}')",
                path.display()
            )
        })?;
        let which = || anyhow::anyhow!("{}:{number}: could not parse '{raw}'", path.display());
        match key.trim() {
            "fingerprint" => fingerprint = Some(value.trim().to_owned()),
            "saved" => saved = value.trim().parse().unwrap_or(0),
            "measured" => measurements.push(parse_measurement(value)?),
            "stealth" => stealth.push(parse_stealth(value).with_context(which)?),
            "failed" => failures.push(parse_failure(value).with_context(which)?),
            _ => {}
        }
    }
    let fingerprint = fingerprint.ok_or_else(|| {
        anyhow::anyhow!(
            "{} lacks a fingerprint; delete it and run the benchmark again",
            path.display()
        )
    })?;
    Ok(Calibration {
        fingerprint,
        saved,
        measurements,
        failures,
        stealth,
    })
}

#[cfg(test)]
mod tests {
    use super::{Calibration, Failure, Measurement, Stealth, Target};

    fn row(backend: &str, intra: bool, chroma: bool, enc: f64, dec: f64, mp4: u64) -> Measurement {
        Measurement {
            backend: backend.to_owned(),
            intra,
            chroma,
            frames: 100,
            payload: 8 * 1024 * 1024,
            encode_s: enc,
            decode_s: dec,
            mp4,
        }
    }

    fn calibration_with(rows: Vec<Measurement>) -> Calibration {
        let mut calibration = Calibration::new("test machine".to_owned());
        calibration.measurements = rows;
        calibration
    }

    #[test]
    fn selects_the_target_optimum() {
        let calibration = calibration_with(vec![
            row("cpu", false, false, 8.0, 2.0, 14_000_000),
            row("cpu", true, false, 4.0, 4.0, 13_000_000),
            row("cpu", false, true, 6.5, 1.8, 14_100_000),
            row("cpu", true, true, 3.6, 3.4, 13_100_000),
            row("amf", false, false, 3.0, 3.0, 28_000_000),
        ]);
        let smallest = calibration
            .choose(Target::Smallest, None, None, None)
            .unwrap();
        assert_eq!(
            (smallest.backend.as_str(), smallest.intra, smallest.chroma),
            ("cpu", true, false)
        );
        let fastest = calibration
            .choose(Target::Fastest, None, None, None)
            .unwrap();
        assert_eq!(
            (fastest.backend.as_str(), fastest.intra, fastest.chroma),
            ("amf", false, false)
        );
        let balanced = calibration
            .choose(Target::Balanced, None, None, None)
            .unwrap();
        assert_eq!(
            (balanced.backend.as_str(), balanced.intra, balanced.chroma),
            ("cpu", true, true)
        );
        let forced = calibration
            .choose(Target::Smallest, Some("amf"), None, None)
            .unwrap();
        assert_eq!(forced.backend, "amf");
        assert!(
            calibration
                .choose(Target::Smallest, Some("nvenc"), None, None)
                .is_none()
        );
        assert!(calibration.choose(Target::Off, None, None, None).is_none());
        let intra_only = calibration
            .choose(Target::Smallest, None, Some(true), None)
            .unwrap();
        assert!(intra_only.intra);
    }

    #[test]
    fn round_trips_the_file_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calibration.conf");
        let mut calibration = Calibration::new("windows x86_64 | test machine".to_owned());
        calibration.measurements = vec![row("cpu", true, true, 3.6, 3.3, 13_100_000)];
        calibration.failures = vec![Failure {
            backend: "amf".to_owned(),
            intra: false,
            chroma: true,
        }];
        calibration.save(&path).unwrap();
        let loaded = Calibration::load(&path).unwrap().unwrap();
        assert_eq!(loaded.fingerprint, "windows x86_64 | test machine");
        assert!(loaded.is_fresh("windows x86_64 | test machine"));
        assert!(!loaded.is_fresh("other machine"));
        assert_eq!(loaded.measurements.len(), 1);
        assert_eq!(loaded.measurements[0].backend, "cpu");
        assert!(loaded.measurements[0].intra);
        assert!(loaded.measurements[0].chroma);
        assert_eq!(loaded.measurements[0].encode_s, 3.6);
        assert_eq!(loaded.measurements[0].mp4, 13_100_000);
        assert_eq!(loaded.failures.len(), 1);
        assert!(loaded.failures[0].chroma);
    }

    #[test]
    fn stealth_rows_are_kept_per_profile() {
        let stealth = |profile: &str, preset: &str, enc, mp4| Stealth {
            profile: profile.to_owned(),
            preset: preset.to_owned(),
            crf: 16,
            result: row("cpu", false, false, enc, 1.0, mp4),
        };
        let mut calibration = Calibration::new("test machine".to_owned());
        calibration.set_stealth(
            "a",
            &[
                stealth("a", "ultrafast", 1.0, 90),
                stealth("a", "medium", 5.0, 40),
            ],
        );
        calibration.set_stealth("b", &[stealth("b", "faster", 0.1, 1)]);
        assert!(!calibration.has_cells());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calibration.conf");
        calibration.save(&path).unwrap();
        let mut loaded = Calibration::load(&path).unwrap().unwrap();
        let preset = |calibration: &Calibration, target, profile: &str| {
            calibration
                .choose_stealth(target, profile)
                .map(|row| row.preset.clone())
        };
        let found = |target, profile| preset(&loaded, target, profile);
        assert_eq!(found(Target::Smallest, "a").as_deref(), Some("medium"));
        assert_eq!(found(Target::Fastest, "a").as_deref(), Some("ultrafast"));
        assert_eq!(found(Target::Fastest, "b").as_deref(), Some("faster"));
        assert_eq!(found(Target::Fastest, "c"), None);
        assert_eq!(found(Target::Off, "a"), None);

        loaded.set_stealth("a", &[stealth("a", "slow", 9.0, 30)]);
        assert_eq!(loaded.stealth.len(), 2);
        assert_eq!(
            preset(&loaded, Target::Fastest, "a").as_deref(),
            Some("slow")
        );
    }

    #[test]
    fn missing_file_is_none_and_garbage_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Calibration::load(&dir.path().join("absent.conf"))
                .unwrap()
                .is_none()
        );
        let path = dir.path().join("garbage.conf");
        std::fs::write(&path, "hello\nworld\n").unwrap();
        assert!(Calibration::load(&path).is_err());
    }
}
