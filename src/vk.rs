//! Uploading to VK Video.
//!
//! VK lets programs upload with its official API (`video.save`,
//! <https://dev.vk.com/method/video.save>). As at Google, every user makes
//! their own registration, which VK calls an app. Then VK gives a permission
//! in the address of an empty page, which the user copies: that is how VK
//! wants it for programs on a computer.

use crate::sites::{Site, Visible};
use crate::uploads::{self, IsThere, MayBeThere, Place, Rows, Sent, TRIES, again};
use crate::web::{self, Answer, escape, unescape};
use crate::{details, worker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs::File;
use std::path::Path;
use std::time::Duration;
use zeroize::Zeroizing;

/// Where somebody makes an app, and where the apps are.
pub const NEW_APP: &str = "https://dev.vk.com/ru/admin/create-app";
pub const APPS: &str = "https://dev.vk.com/ru/admin/apps-list";
/// The window looks for this.
pub const NO_RIGHT: &str = "VK does not let your app upload videos";
const API: &str = "https://api.vk.com/method";
const VERSION: &str = "5.199";
/// The bit of "video" in the permissions of an app.
const VIDEO: u64 = 16;

pub struct Account {
    app: String,
    login: Zeroizing<String>,
}

/// When an empty video could not be removed.
const LEFT: &str = "VK may keep an empty video of this try; you can remove it at your videos there";

/// The page that asks the user for permission. "offline" means that it does
/// not end after a day.
pub fn login_page(app: &str) -> String {
    format!(
        "https://oauth.vk.com/authorize?client_id={}&display=page&redirect_uri=https://oauth.vk.com/blank.html&scope=video,offline&response_type=token&v={VERSION}",
        escape(app.trim())
    )
}

/// Whether this can be the number of an app.
pub fn is_app(text: &str) -> bool {
    let text = text.trim();
    (4..=12).contains(&text.len()) && text.bytes().all(|digit| digit.is_ascii_digit())
}

impl Account {
    pub fn open() -> Result<Self> {
        let load = || {
            let json = uploads::load(Site::Vk)?;
            Some(Self {
                app: json["app"].as_str()?.to_owned(),
                login: Zeroizing::new(json["login"].as_str()?.to_owned()),
            })
        };
        load().with_context(|| {
            format!(
                "{}; do that once with \"file2video vk connect\"",
                uploads::not_connected(Site::Vk)
            )
        })
    }

    /// Asks VK something. The fields can be secret, so errors never show them.
    fn call(&self, method: &str, fields: &[(&str, &str)]) -> Result<Value> {
        let mut fields = fields.to_vec();
        fields.extend([("access_token", self.login.as_str()), ("v", VERSION)]);
        let server = web::test_server("VK").unwrap_or_else(|| API.to_owned());
        let answer = web::api()
            .post(format!("{server}/{method}"))
            .content_type("application/x-www-form-urlencoded")
            .send(web::form(&fields))
            .context("could not reach VK; is there internet?")?;
        let answer = Answer::read(answer)?;
        let mut json = answer.json();
        if !json["response"].is_null() {
            return Ok(json["response"].take());
        }
        let said = json["error"]["error_msg"]
            .as_str()
            .map_or_else(|| format!("HTTP {}", answer.status), str::to_owned);
        match json["error"]["error_code"].as_u64() {
            Some(5) => bail!("{} any more: {said}", uploads::not_connected(Site::Vk)),
            // Not allowed, no permission, or the wrong kind of app.
            Some(7 | 15 | 27 | 28 | 1051) => bail!("{NO_RIGHT}: {said}"),
            _ => bail!("VK said: {said}"),
        }
    }

    fn check(&self) -> Result<String> {
        let user = again(|| self.call("users.get", &[]))?;
        let word = |name: &str| user[0][name].as_str().unwrap_or_default().to_owned();
        let rights = again(|| self.call("account.getAppPermissions", &[]))?;
        ensure!(
            rights.as_u64().is_some_and(|rights| rights & VIDEO != 0),
            "{NO_RIGHT}: the permission for videos is missing"
        );
        let name = format!("{} {}", word("first_name"), word("last_name"));
        Ok(name.trim().to_owned())
    }
}

/// An account that can upload.
pub fn open() -> Result<Account> {
    let account = Account::open()?;
    account.check()?;
    Ok(account)
}

/// Takes the permission out of the address that VK ended at.
fn permission(address: &str) -> Result<Zeroizing<String>> {
    let parts = address.split(['#', '?', '&']);
    let value = |name: &str| {
        let mut values = parts
            .clone()
            .filter_map(|part| part.split_once('='))
            .filter(|(key, _)| *key == name);
        values.next().map(|(_, value)| unescape(value))
    };
    if let Some(login) = value("access_token").filter(|login| !login.is_empty()) {
        return Ok(Zeroizing::new(login));
    }
    if let Some(said) = value("error_description").or(value("error")) {
        bail!("VK gave no permission: {said}");
    }
    bail!(
        "this is not the address of the page after the login; copy all of it, it starts with https://oauth.vk.com/blank.html#access_token="
    )
}

/// Connects an account. The window opens the page itself, and sends the
/// address as if it is a password.
pub fn connect(app: Option<u64>) -> Result<()> {
    let app = match app {
        Some(app) => app.to_string(),
        None => Account::open().map(|account| account.app).map_err(|_| {
            anyhow::anyhow!(
                "make an app of the kind \"Standalone\" at {NEW_APP}, which is free, and give its number with --app"
            )
        })?,
    };
    ensure!(is_app(&app), "the number of an app has only digits");
    if !worker::active() {
        let page = login_page(&app);
        web::show_page(&page);
        eprintln!(
            "1. Log in on this page, and allow it: {page}\n2. An empty page comes. Copy its whole address, and paste it here."
        );
    }
    let address = uploads::ask("The address of the empty page: ")?;
    let account = Account {
        app,
        login: permission(&address)?,
    };
    details::step("Asking VK");
    let name = account.check()?;
    uploads::save(
        Site::Vk,
        &json!({"app": account.app, "login": account.login.as_str()}),
    )?;
    eprintln!("Connected to VK Video as {name}.");
    uploads::account_changed(Site::Vk);
    Ok(())
}

pub fn disconnect() -> Result<()> {
    uploads::forget(Site::Vk)?;
    eprintln!(
        "Forgot the account on this computer. To end the permission at VK too, remove your app at https://vk.com/settings?act=apps"
    );
    uploads::account_changed(Site::Vk);
    Ok(())
}

pub fn status() -> Result<()> {
    let name = Account::open()?.check()?;
    eprintln!("Connected to VK Video as {name}.");
    Ok(())
}

const UNKNOWN: &str =
    "VK did not say whether it has the video; look at your videos there before you try again";

/// A place at VK for one video.
struct Spot {
    address: String,
    owner: String,
    video: String,
    key: Option<String>,
}

fn word(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

impl Account {
    /// Asks for a place, which makes an empty video. When this gives an error,
    /// that video is gone again, unless the answer with its number got lost.
    fn spot(&self, title: &str, privacy: &str) -> Result<Spot> {
        let made = self.call(
            "video.save",
            &[
                ("name", title),
                ("privacy_view", privacy),
                ("wallpost", "0"),
            ],
        )?;
        let need =
            |name: &str| word(&made[name]).with_context(|| format!("VK gave no {name}. {LEFT}"));
        let spot = Spot {
            address: word(&made["upload_url"]).unwrap_or_default(),
            owner: need("owner_id")?,
            video: need("video_id")?,
            key: word(&made["access_key"]),
        };
        let safe = match web::test_server("VK") {
            Some(server) => spot.address.starts_with(&(server + "/")),
            None => spot.address.starts_with("https://"),
        };
        if !safe {
            let error = anyhow::anyhow!("VK did not say where to send the video");
            return Err(self.remove(&spot, error).unwrap_or_else(|error| error));
        }
        Ok(spot)
    }

    /// Removes the empty video of an upload that did not work, and gives the
    /// reason back. When VK may still have it, that is an error that says so.
    fn remove(&self, spot: &Spot, reason: anyhow::Error) -> Result<anyhow::Error> {
        let fields = [
            ("owner_id", spot.owner.as_str()),
            ("video_id", spot.video.as_str()),
        ];
        // Once in any case, also when somebody stopped the job.
        let delete = || {
            let gone = self.call("video.delete", &fields)?;
            ensure!(gone == 1, "VK answered {gone}");
            Ok(())
        };
        match delete().or_else(|_| again(delete)) {
            Ok(()) => Ok(reason),
            Err(error) => {
                crate::log::note(format_args!("VK keeps an empty video: {error:#}"));
                bail!("{reason:#}. {LEFT}")
            }
        }
    }
}

impl Place for Account {
    fn send(&self, path: &Path, file: &File, visible: Visible, rows: &mut Rows) -> Result<String> {
        let title = uploads::title(path, visible);
        let privacy = match visible {
            Visible::Unlisted => "by_link",
            Visible::Public => "all",
        };
        let mut tries = 0;
        let spot = loop {
            rows.busy = "asking VK for a place for the video";
            // Not again and again: every time can make another video.
            let spot = self.spot(&title, privacy)?;
            let sent = uploads::post_file(&spot.address, &[], "video_file", file, rows);
            let error = match sent {
                Ok(Sent::Answered(answer)) => match refusal(&answer) {
                    None if answer.json().is_object() => break spot,
                    None => bail!(MayBeThere(UNKNOWN.into())),
                    Some(said) => anyhow::anyhow!("VK did not take the video: {said}"),
                },
                Ok(Sent::Unknown(error)) => {
                    return Err(error.context(MayBeThere(UNKNOWN.into())));
                }
                Ok(Sent::Broken(error)) => error.context("could not send the video to VK"),
                Err(error) => return Err(self.remove(&spot, error)?),
            };
            // Another try would only leave more of them.
            let error = self.remove(&spot, error)?;
            tries += 1;
            rows.problems += 1;
            if tries == TRIES {
                return Err(error);
            }
            eprintln!("{error:#}; the upload starts again.");
            uploads::rest(Duration::from_secs(5))?;
        };
        details::step("VK has the video");
        let link = format!("https://vkvideo.ru/video{}_{}", spot.owner, spot.video);
        if visible == Visible::Public {
            return Ok(link);
        }
        // Says it once more, because VK then also gives the key for the link.
        let fields = [
            ("owner_id", spot.owner.as_str()),
            ("video_id", spot.video.as_str()),
            ("privacy_view", privacy),
        ];
        let edited = again(|| self.call("video.edit", &fields)).with_context(|| IsThere {
            link: Some(link.clone()),
            problem: format!(
                "VK did not say that only people with the link can see {link}; look at its settings there"
            ),
        })?;
        let key = word(&edited["access_key"]).or(spot.key);
        Ok(match key {
            Some(key) => format!("{link}?list={}", escape(&key)),
            None => link,
        })
    }
}

/// Why VK did not take a video, if it did not.
fn refusal(answer: &Answer) -> Option<String> {
    let json = answer.json();
    let said = [&json["error"], &json["error_msg"], &json["error_code"]];
    if let Some(said) = said.into_iter().find_map(word) {
        return Some(said);
    }
    (answer.status != 200).then(|| format!("HTTP {}", answer.status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_permission_is_in_the_address() {
        let address =
            "https://oauth.vk.com/blank.html#access_token=vk1.a.b-c_d&expires_in=0&user_id=1";
        assert_eq!(*permission(address).unwrap(), "vk1.a.b-c_d");
        let error = permission(
            "https://oauth.vk.com/blank.html#error=access_denied&error_description=User+denied",
        );
        assert!(error.unwrap_err().to_string().contains("User denied"));
        for text in ["", "https://oauth.vk.com/blank.html", "access_token="] {
            assert!(permission(text).is_err());
        }
    }

    #[test]
    fn an_app_is_a_number() {
        assert!(is_app(" 51234567 ") && !is_app("abc") && !is_app("") && !is_app("5&x=1"));
        assert!(login_page("51234567 ").contains("client_id=51234567&"));
    }
}
