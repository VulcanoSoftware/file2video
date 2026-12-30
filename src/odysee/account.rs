//! Connecting an Odysee account.
//!
//! The user types an email address, and presses the link in the email that
//! Odysee sends. This program never sees a password. What it remembers is the
//! same as what a browser remembers, so it can do everything that the website
//! can; it only uploads.

use super::api::{self, Reply};
use super::{CHANNEL, NO_ACCOUNT, NO_CHANNEL, NOT_CONNECTED, SIGN_UP};
use crate::web;
use crate::{details, worker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs;
use std::io::{ErrorKind, IsTerminal, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How long somebody may take to find the email, and how often this looks.
const PATIENCE: Duration = Duration::from_secs(900);
const PAUSE: Duration = Duration::from_secs(4);

pub struct Account {
    login: Zeroizing<String>,
    /// The channel for the videos, when somebody chose one.
    channel: Option<String>,
}

/// A channel, which every video belongs to.
#[derive(Debug, PartialEq)]
pub struct Channel {
    pub name: String,
    pub id: String,
}

fn file() -> PathBuf {
    crate::download::settings_dir().join("odysee.json")
}

/// Whether an account was connected. It may have ended in the meantime.
pub fn is_connected() -> bool {
    Account::load().is_some()
}

impl Account {
    fn load() -> Option<Self> {
        let text = Zeroizing::new(fs::read_to_string(file()).ok()?);
        let json: Value = serde_json::from_str(&text).ok()?;
        Some(Self {
            login: Zeroizing::new(json["login"].as_str()?.to_owned()),
            channel: json["channel"].as_str().map(str::to_owned),
        })
    }

    pub fn open() -> Result<Self> {
        Self::load().with_context(|| {
            format!("{NOT_CONNECTED}; do that once with \"file2video odysee connect\"")
        })
    }

    fn save(&self) -> Result<()> {
        let folder = crate::download::settings_dir();
        let save = || -> Result<()> {
            crate::download::make_folder(&folder)?;
            // On Linux and macOS nobody else can read a temporary file, and on
            // Windows nobody else can read this folder.
            let mut file = tempfile::NamedTempFile::new_in(&folder)?;
            let text = json!({"login": self.login.as_str(), "channel": self.channel});
            file.write_all(Zeroizing::new(text.to_string()).as_bytes())?;
            file.persist(self::file())?;
            Ok(())
        };
        save().with_context(|| format!("could not remember the account in {}", folder.display()))
    }

    /// What to send along to show who is asking.
    pub fn login(&self) -> &str {
        &self.login
    }

    /// All channels of this account.
    fn channels(&self) -> Result<Vec<Channel>> {
        let params = json!({"page": 1, "page_size": 50, "resolve": true});
        let list = api::call("channel_list", &self.login, &params)?;
        let channels = list["items"].as_array().into_iter().flatten();
        let known = channels.filter_map(|channel| {
            Some(Channel {
                name: channel["name"].as_str()?.to_owned(),
                id: channel["claim_id"].as_str()?.to_owned(),
            })
        });
        Ok(known.collect())
    }

    /// The channel for the videos.
    pub fn channel(&self) -> Result<Channel> {
        let mut channels = self.channels()?;
        ensure!(
            !channels.is_empty(),
            "{NO_CHANNEL}; make one at {CHANNEL}, any name is good"
        );
        let Some(wanted) = &self.channel else {
            return Ok(channels.swap_remove(0));
        };
        let names: Vec<&str> = channels
            .iter()
            .map(|channel| channel.name.as_str())
            .collect();
        let place = names.iter().position(|name| same(name, wanted));
        let place = place.with_context(|| {
            format!(
                "your Odysee account has no channel {wanted}; it has {}",
                names.join(", ")
            )
        })?;
        Ok(channels.swap_remove(place))
    }
}

/// Whether these are the same channel, also without the `@`.
fn same(name: &str, wanted: &str) -> bool {
    let bare = |name: &str| name.trim_start_matches('@').to_lowercase();
    bare(name) == bare(wanted)
}

/// An identifier for this program, as every browser has one.
fn identifier() -> Result<String> {
    let mut bytes = [0; 33];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn ask_for_email() -> Result<String> {
    ensure!(
        !worker::active() && std::io::stdin().is_terminal(),
        "give the email address of your Odysee account with --email"
    );
    eprint!("The email address of your Odysee account: ");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .context("could not read the email address")?;
    Ok(line)
}

/// Asks Odysee to send the email with the link.
fn send_email(login: &str, email: &str) -> Result<()> {
    let known = api::account("user/exists", login, &[("email", email)])?;
    // 412 is an account without a password.
    match known.status {
        404 => bail!("{NO_ACCOUNT}; make one at {SIGN_UP}, that is free"),
        412 => {}
        _ => ensure!(known.worked(), "{}", known.problem),
    }
    // Without a password this is refused, but it tells Odysee who wants to
    // log in here.
    api::account("user/signin", login, &[("email", email)])?;
    let sent = api::account(
        "user_email/resend_token",
        login,
        &[("email", email), ("only_if_expired", "true")],
    )?;
    ensure!(
        sent.worked(),
        "Odysee did not send an email: {}",
        sent.problem
    );
    Ok(())
}

fn wait_for_click(login: &str) -> Result<()> {
    let (patience, pause) = if web::is_test() {
        (PATIENCE / 450, PAUSE / 100)
    } else {
        (PATIENCE, PAUSE)
    };
    let started = Instant::now();
    loop {
        worker::check()?;
        // The internet can be gone for a moment.
        let user = api::account("user/me", login, &[]);
        let ready = |user: &Reply| user.worked() && user.data["has_verified_email"] == true;
        if user.is_ok_and(|user| ready(&user)) {
            return Ok(());
        }
        ensure!(
            started.elapsed() < patience,
            "nobody pressed the link in the email of Odysee; try again, and also look in the folder for unwanted mail"
        );
        let until = Instant::now() + pause;
        while Instant::now() < until {
            worker::check()?;
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

/// Logs in with a link in an email. With only a channel, it chooses that one
/// for the account that is connected already.
pub fn connect(email: Option<&str>, channel: Option<&str>) -> Result<()> {
    let channel = channel.map(str::to_owned);
    if let (None, Some(_), Some(mut account)) = (email, &channel, Account::load()) {
        account.channel = channel;
        let chosen = account.channel()?;
        account.save()?;
        eprintln!("New videos go to {} on Odysee.", chosen.name);
        return Ok(());
    }
    let email = match email {
        Some(email) => email.to_owned(),
        None => ask_for_email()?,
    };
    let email = email.trim();
    ensure!(
        email
            .split_once('@')
            .is_some_and(|(name, place)| !name.is_empty() && place.contains('.'))
            && !email.contains(char::is_whitespace),
        "this is not an email address"
    );
    details::step("Asking Odysee for an email");
    let identifier = identifier()?;
    let new = api::account(
        "user/new",
        "",
        &[("language", "en"), ("app_id", &identifier)],
    )?;
    let login = new.data["auth_token"]
        .as_str()
        .with_context(|| format!("Odysee does not let a program log in: {}", new.problem))?;
    let account = Account {
        login: Zeroizing::new(login.to_owned()),
        channel,
    };
    send_email(&account.login, email)?;
    details::step("Press the link in the email from Odysee");
    eprintln!(
        "Odysee sent you an email. Press the link in it; file2video then goes on by itself. No email? Look in the folder for unwanted mail."
    );
    wait_for_click(&account.login)?;
    // Before the channel, which somebody can still make later.
    account.save()?;
    eprintln!("Connected to Odysee.");
    let chosen = account.channel()?;
    eprintln!("Videos go to {} on Odysee.", chosen.name);
    // The window waits for something that is ready.
    worker::send("done", &[&file().display()]);
    Ok(())
}

/// Forgets the account, here and at Odysee.
pub fn disconnect() -> Result<()> {
    let Some(account) = Account::load() else {
        eprintln!("No Odysee account is connected.");
        return forget();
    };
    let ended = api::account("user/signout", &account.login, &[]);
    forget()?;
    worker::send("done", &[&file().display()]);
    match ended {
        Ok(reply) if reply.worked() => eprintln!("Disconnected from Odysee."),
        _ => eprintln!(
            "Forgot the account on this computer, but could not reach Odysee to end the login there."
        ),
    }
    Ok(())
}

fn forget() -> Result<()> {
    let file = file();
    match fs::remove_file(&file) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("could not remove {}", file.display()))
        }
        _ => Ok(()),
    }
}

pub fn status() -> Result<()> {
    let channel = Account::open()?.channel()?;
    eprintln!("Connected to Odysee. Videos go to {}.", channel.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_has_a_name_with_or_without_at() {
        assert!(same("@Some", "some") && same("@Some", "@Some"));
        assert!(!same("@Some", "other"));
        assert_eq!(identifier().unwrap().len(), 66);
    }
}
