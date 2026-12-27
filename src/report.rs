//! The result of a job as JSON (`--json`), for scripts.
//!
//! The answer is one object on the standard output, also after a failure.
//! Only a command that is written wrong gets no answer there.
//! Everything that people read goes to the standard error, as always.

use std::fmt::{self, Display, Formatter, Write as _};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

pub enum Value {
    Text(String),
    Count(u64),
    Real(f64),
    Flag(bool),
    List(Vec<Value>),
    Object(Vec<(&'static str, Value)>),
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<&Path> for Value {
    fn from(path: &Path) -> Self {
        Self::Text(path.display().to_string())
    }
}

impl From<u64> for Value {
    fn from(count: u64) -> Self {
        Self::Count(count)
    }
}

impl From<usize> for Value {
    fn from(count: usize) -> Self {
        Self::Count(count as u64)
    }
}

impl From<f64> for Value {
    fn from(number: f64) -> Self {
        Self::Real(number)
    }
}

impl From<bool> for Value {
    fn from(flag: bool) -> Self {
        Self::Flag(flag)
    }
}

impl Display for Value {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Text(text) => {
                f.write_char('"')?;
                for letter in text.chars() {
                    match letter {
                        '"' | '\\' => write!(f, "\\{letter}")?,
                        letter if letter < ' ' => write!(f, "\\u{:04x}", letter as u32)?,
                        letter => f.write_char(letter)?,
                    }
                }
                f.write_char('"')
            }
            Self::Count(count) => write!(f, "{count}"),
            Self::Real(number) if number.is_finite() => write!(f, "{number}"),
            Self::Real(_) => f.write_str("null"),
            Self::Flag(flag) => write!(f, "{flag}"),
            Self::List(list) => {
                f.write_char('[')?;
                for (index, value) in list.iter().enumerate() {
                    let comma = if index > 0 { "," } else { "" };
                    write!(f, "{comma}{value}")?;
                }
                f.write_char(']')
            }
            Self::Object(fields) => {
                f.write_char('{')?;
                for (index, (name, value)) in fields.iter().enumerate() {
                    let comma = if index > 0 { "," } else { "" };
                    write!(f, "{comma}{}:{value}", Value::from(*name))?;
                }
                f.write_char('}')
            }
        }
    }
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static FIELDS: Mutex<Vec<(&'static str, Value)>> = Mutex::new(Vec::new());

fn fields() -> MutexGuard<'static, Vec<(&'static str, Value)>> {
    FIELDS.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn start() {
    ACTIVE.store(true, Ordering::Relaxed);
}

/// Whether the standard output is for JSON only.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn set(name: &'static str, value: impl Into<Value>) {
    if active() && !crate::worker::measuring() {
        let mut fields = fields();
        fields.retain(|(other, _)| *other != name);
        fields.push((name, value.into()));
    }
}

/// Adds an object to the list with this name.
pub fn add(name: &'static str, object: Vec<(&'static str, Value)>) {
    if !active() || crate::worker::measuring() {
        return;
    }
    let mut fields = fields();
    let object = Value::Object(object);
    match fields.iter_mut().find(|(other, _)| *other == name) {
        Some((_, Value::List(list))) => list.push(object),
        _ => fields.push((name, Value::List(vec![object]))),
    }
}

/// Forgets what was said so far.
pub fn clear() {
    fields().clear();
}

/// Writes the answer.
pub fn finish(error: Option<&str>) {
    if !active() {
        return;
    }
    let mut all = vec![("ok", Value::Flag(error.is_none()))];
    if let Some(error) = error {
        all.push(("error", error.into()));
    }
    all.append(&mut fields());
    let answer = Value::Object(all).to_string();
    let _ = writeln!(io::stdout(), "{answer}");
    crate::log::note(format_args!("{answer}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_text_becomes_valid_json() {
        let value = Value::Object(vec![
            ("name", "a \"b\" \\ c\n\u{1}é".into()),
            ("size", 5u64.into()),
            ("seconds", 0.5.into()),
            ("wrong", f64::NAN.into()),
            ("list", Value::List(vec![true.into(), Value::List(vec![])])),
        ]);
        assert_eq!(
            value.to_string(),
            r#"{"name":"a \"b\" \\ c\u000a\u0001é","size":5,"seconds":0.5,"wrong":null,"list":[true,[]]}"#
        );
    }
}
