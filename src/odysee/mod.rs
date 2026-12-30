//! Everything about Odysee. Each file does one thing:
//!
//! - `api.rs`: the addresses of Odysee, and what it answers.
//! - `account.rs`: connecting an account, with a link in an email.
//! - `upload.rs`: sending a video and publishing it.
//!
//! Odysee has no promise that programs can keep doing this: these are the
//! requests of its own website, which is open source
//! (<https://github.com/OdyseeTeam/odysee-frontend>: `web/setup/publish-v4.ts`
//! and `ui/redux/actions/user.ts`). When something stops working, look there.
//!
//! Unlike other websites, Odysee gives back exactly the file that it got. So
//! any kind of video of file2video is good for it.

pub mod account;
mod api;
mod upload;

pub use upload::open;

/// Where somebody makes an account, and a channel.
pub const SIGN_UP: &str = "https://odysee.com/$/signup";
pub const CHANNEL: &str = "https://odysee.com/$/channel/new";
/// The window looks for these.
pub const NOT_CONNECTED: &str = "file2video is not connected to Odysee";
pub const NO_CHANNEL: &str = "your Odysee account has no channel yet";
pub const NO_ACCOUNT: &str = "Odysee has no account with this email address";
