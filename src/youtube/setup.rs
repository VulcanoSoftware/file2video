//! The steps with which somebody registers their own copy at Google. The
//! window shows them one by one, and the command line all at once. When Google
//! changes its pages, only this file (and the README) has to follow.

use super::account;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const CHANNEL: &str = "https://www.youtube.com/create_channel";
/// Where YouTube confirms a phone number.
pub const PHONE: &str = "https://www.youtube.com/verify";
/// Why somebody should do that.
pub const WHY_PHONE: &str = "Until YouTube knows your phone number, it refuses every video of more than 15 minutes, and most videos of file2video are longer. It is free and takes a minute.";
/// Where the YouTube Data API is turned on.
pub const API: &str = "https://console.cloud.google.com/apis/library/youtube.googleapis.com";

/// Where a registration that is not in "Personal mode" is published.
pub const AUDIENCE: &str = "https://console.cloud.google.com/auth/audience";

pub struct Step {
    pub title: &'static str,
    /// What to do, in order.
    pub lines: &'static [&'static str],
    /// The page where that is.
    pub page: Option<&'static str>,
}

/// What everybody should know before the first step.
pub const ABOUT: &str = "YouTube only takes videos from programs that are registered at Google. You make your own registration once. It is free, needs no credit card and takes a few minutes. Use the Google account of your YouTube channel in every step.";

/// The step about the phone number.
pub const CONFIRM: usize = 1;
/// The step that gives the file.
pub const REGISTER: usize = 2;

pub const STEPS: [Step; 5] = [
    Step {
        title: "Have a YouTube channel",
        lines: &[
            "Open the page and press \"Create channel\". Any name is good. Google only lets you do this yourself.",
            "Do you see your own channel or the start page of YouTube? Then you already have one.",
        ],
        page: Some(CHANNEL),
    },
    Step {
        title: "Allow long videos",
        lines: &[
            "Open the page, and choose your country and how you want to get a code: in a text message or in a call.",
            "Type your phone number, and then the code of 6 digits that you get.",
            "Does YouTube say that your number is verified? Then this is ready, also when it says so right away.",
        ],
        page: Some(PHONE),
    },
    // Google calls this "Personal mode": one page, only for the person who
    // makes it, without a review and without a login that ends after 7 days.
    Step {
        title: "Register file2video",
        lines: &[
            "Open the page. Google can ask for your country and to agree to its terms.",
            "Application type: \"Desktop app\". The other choices can stay as they are.",
            "Press \"Continue\".",
            "Press \"Download JSON\" in the window that appears. Google only shows it now; if it is gone, do this step again.",
        ],
        page: Some("https://console.cloud.google.com/auth/overview/personal?clientType=desktop"),
    },
    Step {
        title: "Turn on YouTube",
        lines: &[
            "Open the page and press \"Enable\". Do you see \"Manage\" instead? Then it is on already.",
            "Does Google ask for a project? Choose the one of the previous step.",
        ],
        page: Some(API),
    },
    Step {
        title: "Log in",
        lines: &[
            "Press \"Connect YouTube\". Your browser opens.",
            "Choose the same Google account as in the previous steps: Google refuses every other one.",
            "Allow it to upload videos.",
        ],
        page: None,
    },
];

/// A page of Google about this project.
pub fn page_of(page: &str, project: Option<&str>) -> String {
    match project {
        Some(project) if page == API => format!("{page}?project={}", super::web::escape(project)),
        _ => page.to_owned(),
    }
}

/// Where browsers put files.
pub fn downloads() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let folder = PathBuf::from(home).join("Downloads");
    folder.is_dir().then_some(folder)
}

/// The newest file with a registration in this folder. Only looks into files
/// that have the name that Google gives them.
pub fn find(folder: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(folder).ok()?.flatten();
    files
        .filter(|file| {
            let name = file.file_name();
            let name = name.to_string_lossy();
            name.starts_with("client_secret") && name.ends_with(".json")
        })
        .map(|file| file.path())
        .filter(|path| account::is_client(path))
        .max_by_key(|path| {
            let time = path.metadata().and_then(|file| file.modified());
            time.unwrap_or(SystemTime::UNIX_EPOCH)
        })
}

/// All steps but the last, for the command line.
pub fn text() -> String {
    let mut text = format!("{ABOUT}\n");
    let before = &STEPS[..STEPS.len() - 1];
    for (index, step) in before.iter().enumerate() {
        text += &format!("\n{}. {}\n", index + 1, step.title);
        if let Some(page) = step.page {
            text += &format!("   {page}\n");
        }
        for line in step.lines {
            text += &format!("   - {line}\n");
        }
        if index == CONFIRM {
            text += &format!("   {WHY_PHONE}\n");
        }
    }
    text + "\nThen run \"file2video youtube connect\" again, and log in with the same Google account. It looks for the file in your Downloads folder; if it is somewhere else, add --client <FILE>."
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn the_newest_file_of_google_is_found() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        assert!(find(folder).is_none() && find(&folder.join("missing")).is_none());
        let good = r#"{"installed":{"client_id":"a","client_secret":"b"}}"#;
        for (name, text, age) in [
            ("client_secret_1.json", good, 90),
            ("client_secret_2.json", good, 50),
            // For a website, half a file, and something else.
            ("client_secret_3.json", r#"{"web":{"client_id":"a"}}"#, 40),
            ("client_secret_4.json", r#"{"installed":{"cl"#, 30),
            ("other.json", good, 20),
        ] {
            let path = folder.join(name);
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        assert_eq!(find(folder), Some(folder.join("client_secret_2.json")));
    }

    #[test]
    fn every_page_is_of_google() {
        for page in STEPS.iter().filter_map(|step| step.page) {
            let good = [
                "https://console.cloud.google.com/",
                "https://www.youtube.com/",
            ];
            assert!(good.iter().any(|start| page.starts_with(start)));
            assert!(text().contains(page));
            let known = page_of(page, Some("my project"));
            assert_eq!(known.ends_with("?project=my%20project"), page == API);
        }
        assert_eq!(STEPS[CONFIRM].page, Some(PHONE));
        assert!(STEPS[REGISTER].page.unwrap().contains("/personal"));
    }
}
