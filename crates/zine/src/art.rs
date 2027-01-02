//! Pictures that you put in the `art` folder. They are found by their names.

use std::path::{Path, PathBuf};

/// The first is preferred.
const KINDS: [&str; 5] = ["svg", "png", "webp", "jpg", "jpeg"];

fn find(folder: &Path, name: &str) -> Option<PathBuf> {
    let files = KINDS.map(|end| folder.join(format!("{name}.{end}")));
    files.into_iter().find(|path| path.is_file())
}

/// The one for this issue, or else the one for all.
pub fn avatar(folder: &Path, issue: usize) -> Option<PathBuf> {
    find(folder, &format!("avatar-{issue}")).or_else(|| find(folder, "avatar"))
}

/// A finished picture to use as the whole cover.
pub fn cover(folder: &Path, issue: usize, language: &str) -> Option<PathBuf> {
    find(folder, &format!("cover-{issue}-{language}"))
}

/// A second picture beside the avatar, which can be another one in each language.
pub fn friend(folder: &Path, language: &str) -> Option<PathBuf> {
    find(folder, &format!("friend-{language}")).or_else(|| find(folder, "friend"))
}
