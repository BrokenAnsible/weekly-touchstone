//! A magazine made from the event log. Every opinion you ship goes into the next issue, until you
//! finish that issue. The result is a website in a folder, which needs nothing else to work.

mod art;
mod cover;
mod issue;
mod page;
mod server;
mod site;
mod text;

pub use issue::{Issue, Refused, finish, issues, reopen};
pub use server::serve;
pub use site::{Built, art_folder, build, site_folder};
