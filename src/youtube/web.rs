//! The addresses of Google, and sending requests to them.

pub use crate::web::{Answer, api, escape, form, is_test, unescape};

use anyhow::{Context, Result};
use std::time::Duration;

/// Where somebody logs in.
pub const LOGIN: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKENS: &str = "https://oauth2.googleapis.com/token";
const REVOKE: &str = "https://oauth2.googleapis.com/revoke";
const UPLOAD: &str = "https://youtube.googleapis.com/upload/youtube/v3/videos";
const THUMBNAIL: &str = "https://youtube.googleapis.com/upload/youtube/v3/thumbnails/set";

fn test_server() -> Option<String> {
    crate::web::test_server("YOUTUBE")
}

fn address(real: &str, test: &str) -> String {
    test_server().map_or_else(|| real.to_owned(), |server| server + test)
}

pub fn login() -> String {
    address(LOGIN, "/login")
}

pub fn tokens() -> String {
    address(TOKENS, "/token")
}

pub fn revoke() -> String {
    address(REVOKE, "/revoke")
}

pub fn upload() -> String {
    address(UPLOAD, "/upload")
}

/// For the small picture of a video.
pub fn thumbnail() -> String {
    address(THUMBNAIL, "/thumbnail")
}

/// Whether the login may be sent to this address, which came from the network.
pub fn is_google(address: &str) -> bool {
    if let Some(server) = test_server() {
        return address.starts_with(&(server + "/"));
    }
    let host = address
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    host.is_some_and(|host| host.ends_with(".googleapis.com") && !host.contains(['@', ':', '\\']))
}

impl Answer {
    /// Google's own word for what went wrong.
    pub fn reason(&self) -> String {
        let json = self.json();
        let reason = json["error"]["errors"][0]["reason"].as_str();
        let reason = reason.or(json["error"]["status"].as_str());
        reason
            .or(json["error"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// What went wrong, for people.
    pub fn problem(&self) -> String {
        let json = self.json();
        let message = json["error"]["message"].as_str();
        let message = message.or(json["error_description"].as_str());
        let (reason, status) = (self.reason(), self.status);
        match message {
            Some(message) if reason.is_empty() => format!("{message} (HTTP {status})"),
            Some(message) => format!("{message} ({reason}, HTTP {status})"),
            None if reason.is_empty() => format!("HTTP {status}"),
            None => format!("{reason}, HTTP {status}"),
        }
    }
}

/// How long Google may take for a form, which is small.
pub const FORM_TIME: Duration = Duration::from_secs(30);

/// Sends a form. The fields can be secret, so errors never show them.
pub fn post(address: &str, fields: &[(&str, &str)]) -> Result<Answer> {
    post_within(FORM_TIME, address, fields)
}

pub fn post_within(time: Duration, address: &str, fields: &[(&str, &str)]) -> Result<Answer> {
    let answer = api()
        .post(address)
        .config()
        .timeout_global(Some(time))
        .build()
        .content_type("application/x-www-form-urlencoded")
        .send(form(fields))
        .context("could not reach Google; is there internet?")?;
    Answer::read(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_only_goes_to_google() {
        assert!(is_google(
            "https://youtube.googleapis.com/upload?upload_id=1"
        ));
        for other in [
            "http://youtube.googleapis.com/upload",
            "https://googleapis.com.example.com/",
            "https://example.com/.googleapis.com",
            "https://a@example.com?.googleapis.com",
            "https://example.com:1@x.googleapis.com/",
            "",
        ] {
            assert!(!is_google(other), "{other}");
        }
    }

    #[test]
    fn problems_have_a_reason() {
        let answer = |status, text: &str| Answer {
            status,
            range: None,
            location: None,
            offset: None,
            text: text.to_owned(),
        };
        let quota =
            r#"{"error":{"code":403,"message":"Too many","errors":[{"reason":"quotaExceeded"}]}}"#;
        assert_eq!(answer(403, quota).reason(), "quotaExceeded");
        assert_eq!(
            answer(403, quota).problem(),
            "Too many (quotaExceeded, HTTP 403)"
        );
        let login = r#"{"error":"invalid_grant","error_description":"Expired"}"#;
        assert_eq!(answer(400, login).reason(), "invalid_grant");
        assert_eq!(answer(502, "<html>").problem(), "HTTP 502");
    }
}
