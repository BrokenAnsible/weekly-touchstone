//! Downloads the FFmpeg build that Weekly Touchstone is tested with.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub const VERSION: &str = "9.1";

/// Builds from the end of a month are kept for years, others only for days.
const RELEASE: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45";

struct Build {
    file: &'static str,
    sha256: &'static str,
}

fn build_for_this_system() -> Option<Build> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(Build {
            file: "ffmpeg-n9.1-7-gb19b76de55-linux64-gpl-9.1.tar.xz",
            sha256: "1baa4ab43583a6c9882e7c7e61ed3bf16f8f09254c9a4265d616c30fe1fdf173",
        }),
        ("windows", "x86_64") => Some(Build {
            file: "ffmpeg-n9.1-7-gb19b76de55-win64-gpl-9.1.zip",
            sha256: "9eed0a1d7afe36f2ecb44c03104a545c62ef87cc017f7d862ea18bffe0204a14",
        }),
        _ => None,
    }
}

/// Where `install` puts FFmpeg.
pub fn folder() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("weekly-touchstone").join("ffmpeg"))
}

/// Whether the build this version of the app wants is already there.
pub fn is_current(folder: &Path) -> bool {
    let wanted = build_for_this_system().map(|build| build.sha256);
    wanted.is_some() && fs::read_to_string(folder.join("installed")).ok().as_deref() == wanted
}

/// Downloads, checks and unpacks FFmpeg into `folder`, replacing an older copy.
///
/// Uses `curl` and `tar`, which come with both Windows and Linux.
pub fn install(folder: &Path) -> io::Result<()> {
    let build = build_for_this_system().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "there is no FFmpeg build for this kind of computer",
        )
    })?;
    // Work next to the final place, so finishing is a quick rename.
    let work = folder.with_extension("partial");
    remove(&work)?;
    fs::create_dir_all(&work)?;
    let result = fetch(&build, &work).and_then(|()| {
        fs::write(work.join("installed"), build.sha256)?;
        remove(folder)?;
        fs::rename(&work, folder)
    });
    if result.is_err() {
        let _ = remove(&work);
    }
    result
}

fn fetch(build: &Build, work: &Path) -> io::Result<()> {
    let archive = work.join(build.file);
    run(
        "curl",
        Command::new("curl")
            .args(["--fail", "--location", "--progress-bar", "--output"])
            .arg(&archive)
            .arg(format!("{RELEASE}/{}", build.file)),
    )?;
    let actual = sha256(&archive)?;
    if actual != build.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the download is damaged or is not the file we expect, so it was thrown away",
        ));
    }
    run(
        "tar",
        Command::new("tar")
            .current_dir(work)
            .args(["-xf", build.file, "--strip-components=1"]),
    )?;
    // Keep the license, and only the two programs we use.
    for name in ["ffmpeg", "ffprobe"] {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        fs::rename(work.join("bin").join(&file), work.join(&file))?;
    }
    for extra in ["bin", "doc", "man", "presets", build.file] {
        remove(&work.join(extra))?;
    }
    Ok(())
}

fn run(name: &str, command: &mut Command) -> io::Result<()> {
    let status = command
        .status()
        .map_err(|error| io::Error::new(error.kind(), format!("could not run {name}: {error}")))?;
    match status.success() {
        true => Ok(()),
        false => Err(io::Error::other(format!("{name} failed"))),
    }
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            count => hash.update(&buffer[..count]),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Removes a file or folder if it is there.
fn remove(path: &Path) -> io::Result<()> {
    let result = match path.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    };
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_files() {
        let path = std::env::temp_dir().join(format!("touchstone-hash-{}", std::process::id()));
        fs::write(&path, "abc").unwrap();
        let hash = sha256(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(
            hash.starts_with("ba7816bf8f01cfea") && hash.len() == 64,
            "{hash}"
        );
    }

    #[test]
    fn an_empty_folder_is_not_current() {
        assert!(!is_current(Path::new("does-not-exist")));
    }
}
