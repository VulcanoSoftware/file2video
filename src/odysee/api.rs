//! The addresses of Odysee, and what it answers.

use super::NOT_CONNECTED;
use crate::web::{self, Answer};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// Accounts.
const ACCOUNTS: &str = "https://api.odysee.com";
/// Everything about videos.
const VIDEOS: &str = "https://api.na-backend.odysee.com/api/v1";
/// The header with the login.
const LOGIN: &str = "X-Lbry-Auth-Token";

fn address(real: &str, test: &str) -> String {
    web::test_server("ODYSEE").map_or_else(|| real.to_owned(), |server| server + test)
}

/// Whether a permission may be sent to this address, which came from the
/// network.
pub fn is_odysee(address: &str) -> bool {
    if let Some(server) = web::test_server("ODYSEE") {
        return address.starts_with(&(server + "/"));
    }
    let host = address
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    host.is_some_and(|host| host.ends_with(".odysee.com") && !host.contains(['@', ':', '\\']))
}

/// What went wrong, in the words of Odysee.
fn problem(answer: &Answer) -> String {
    let json = answer.json();
    let said = [
        &json["error"]["message"],
        &json["error"],
        &json["payload"]["message"],
        &json["message"],
        &json["status"],
    ];
    match said.into_iter().find_map(Value::as_str) {
        Some(said) => format!("{said} (HTTP {})", answer.status),
        None => format!("HTTP {}", answer.status),
    }
}

/// An answer about an account.
pub struct Reply {
    pub status: u16,
    pub data: Value,
    pub problem: String,
}

impl Reply {
    pub fn worked(&self) -> bool {
        self.status == 200 && self.problem.is_empty()
    }
}

/// Asks something about an account. The fields can be secret, so errors never
/// show them.
pub fn account(action: &str, login: &str, fields: &[(&str, &str)]) -> Result<Reply> {
    let mut fields = fields.to_vec();
    fields.push(("auth_token", login));
    let answer = web::api()
        .post(format!("{}/{action}", address(ACCOUNTS, "/accounts")))
        .content_type("application/x-www-form-urlencoded")
        .send(web::form(&fields))
        .context("could not reach Odysee; is there internet?")?;
    let answer = Answer::read(answer)?;
    let mut json = answer.json();
    let good = answer.status == 200 && json["success"] != false;
    Ok(Reply {
        status: answer.status,
        problem: if good {
            String::new()
        } else {
            problem(&answer)
        },
        data: json["data"].take(),
    })
}

/// A part of the answers about videos.
fn login_failed(status: u16, said: &str) -> bool {
    matches!(status, 401 | 403)
        || said.contains("auth_error")
        || said.contains("authentication required")
}

/// Sends a request about videos. This fails when the login ended.
fn send(path: &str, login: &str, body: Option<&Value>) -> Result<Answer> {
    let answer = ask(path, login, body)?;
    logged_in(&answer)?;
    Ok(answer)
}

fn logged_in(answer: &Answer) -> Result<()> {
    let said = problem(answer);
    if login_failed(answer.status, &said) {
        bail!("{NOT_CONNECTED} any more ({said})");
    }
    Ok(())
}

fn ask(path: &str, login: &str, body: Option<&Value>) -> Result<Answer> {
    let place = format!("{}{path}", address(VIDEOS, "/videos"));
    let answer = match body {
        Some(body) => web::api()
            .post(place)
            .header(LOGIN, login)
            .content_type("application/json")
            .send(body.to_string()),
        None => web::api().get(place).header(LOGIN, login).call(),
    };
    Answer::read(answer.context("could not reach Odysee; is there internet?")?)
}

/// The result of a call to the blockchain.
fn result(answer: &Answer) -> Result<Value> {
    let mut json = answer.json();
    if json["error"]["code"] == -32080 {
        bail!("{NOT_CONNECTED} any more ({})", problem(answer));
    }
    if answer.status != 200 || !json["error"].is_null() || json["result"].is_null() {
        bail!("{}", problem(answer));
    }
    Ok(json["result"].take())
}

fn request(method: &str, params: &Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params, "id": 1})
}

/// Asks something that is known at once.
pub fn call(method: &str, login: &str, params: &Value) -> Result<Value> {
    let path = format!("/proxy?m={method}");
    result(&send(&path, login, Some(&request(method, params)))?)
}

/// Where a video goes, and the permission for only that.
pub fn place(login: &str) -> Result<(String, String)> {
    let answer = send("/asynqueries/uploads/", login, Some(&json!({})))?;
    let payload = &answer.json()["payload"];
    let text = |name: &str| payload[name].as_str().map(str::to_owned);
    match (text("location"), text("token")) {
        (Some(place), Some(token)) if is_odysee(&place) => Ok((place, token)),
        _ => bail!("Odysee takes no video now: {}", problem(&answer)),
    }
}

/// Whether Odysee clearly says no.
fn refuses(answer: &Answer) -> bool {
    let json = answer.json();
    (400..500).contains(&answer.status)
        || answer.status < 400 && (!json["error"].is_null() || json["status"] == "error")
}

/// Whether this is about something on the blockchain.
fn is_complete(answer: &Answer) -> bool {
    answer.json()["result"]["outputs"][0].is_object()
}

/// Publishes a video that was sent; gives the number of that work, or why
/// Odysee does not want it. An error says nothing about that, and neither
/// does an answer that is not complete.
pub fn publish(login: &str, params: &Value) -> Result<Result<String>> {
    let request = request("stream_create", params);
    let answer = ask("/asynqueries/", login, Some(&request))?;
    if let Err(error) = logged_in(&answer) {
        // It did not even look at the video.
        return Ok(Err(error));
    }
    match &answer.json()["payload"]["query_id"] {
        Value::String(id) if id.bytes().all(|byte| byte.is_ascii_alphanumeric()) => {
            Ok(Ok(id.clone()))
        }
        Value::Number(id) => Ok(Ok(id.to_string())),
        _ if !refuses(&answer) => bail!("{}", problem(&answer)),
        _ => Ok(Err(anyhow::anyhow!(
            "Odysee refused the video: {}",
            problem(&answer)
        ))),
    }
}

/// How that work goes; `None` as long as it is busy.
pub fn published(login: &str, work: &str) -> Result<Option<Result<Value>>> {
    let answer = send(&format!("/asynqueries/{work}"), login, None)?;
    match answer.status {
        200 if refuses(&answer) || is_complete(&answer) => Ok(Some(result(&answer))),
        // It can take a moment before Odysee knows its own number.
        202 | 204 | 404 => Ok(None),
        _ => bail!("{}", problem(&answer)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_permission_only_goes_to_odysee() {
        assert!(is_odysee(
            "https://uploads-v4.na-backend.odysee.com/v1/uploads/"
        ));
        for other in [
            "http://uploads.odysee.com/",
            "https://odysee.com.example.com/",
            "https://example.com/.odysee.com",
            "https://a@example.com?.odysee.com",
            "https://example.com:1@x.odysee.com/",
            "",
        ] {
            assert!(!is_odysee(other), "{other}");
        }
    }

    #[test]
    fn only_a_clear_no_is_a_refusal() {
        for (status, text, no) in [
            (201, "{}", false),
            (200, "<html>", false),
            (200, r#"{"result":null}"#, false),
            (502, r#"{"error":"busy"}"#, false),
            (200, r#"{"error":{"message":"no money"}}"#, true),
            (200, r#"{"status":"error"}"#, true),
            (400, "", true),
        ] {
            let answer = Answer {
                status,
                range: None,
                location: None,
                offset: None,
                text: text.to_owned(),
            };
            assert_eq!(refuses(&answer), no, "{status} {text}");
        }
    }

    #[test]
    fn problems_are_told_in_the_words_of_odysee() {
        let answer = |text: &str| Answer {
            status: 400,
            range: None,
            location: None,
            offset: None,
            text: text.to_owned(),
        };
        for text in [
            r#"{"error":{"code":-1,"message":"no money"}}"#,
            r#"{"success":false,"error":"no money","data":null}"#,
            r#"{"status":"error","payload":{"message":"no money"}}"#,
        ] {
            assert_eq!(problem(&answer(text)), "no money (HTTP 400)");
        }
        assert_eq!(problem(&answer("<html>")), "HTTP 400");
    }
}
