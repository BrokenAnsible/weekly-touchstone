//! A character that takes your place: a folder of short clips, one for each mood, that
//! play while you talk or listen.

mod actor;
mod clip;
mod ears;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;

pub use actor::Actor;
pub use ears::Ears;

use clip::Clip;

/// What the first mood is called. It is how the character looks when nothing is going on.
pub const USUAL: &str = "idle";
const TALKING: &str = "talk";
/// What a file can be. Those that can move and be see-through at once come first.
const KINDS: [&str; 7] = ["webm", "mov", "apng", "png", "gif", "webp", "mp4"];
/// These get the first number keys. Others follow by name.
const FIRST: [&str; 9] = [
    USUAL,
    "smile",
    "laugh",
    "angry",
    "sad",
    "surprised",
    "shy",
    "smug",
    "tired",
];
/// Reading clips is mostly waiting for FFmpeg.
const READERS: usize = 4;

/// Every folder with a character in it, by name. Makes the outer folder if it is not
/// there, so there is somewhere to put them.
pub fn characters(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(folder)?;
    let mut found: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && files(path).is_ok_and(|files| !files.is_empty()))
        .collect();
    found.sort_by_key(|path| touchstone_overlay::name(path).to_lowercase());
    Ok(found)
}

/// One way the character can feel.
pub(crate) struct Mood {
    pub name: String,
    pub quiet: Clip,
    /// Without one, the quiet clip bounces along instead.
    pub talking: Option<Clip>,
}

/// Which file is for which mood, in the order of the number keys.
#[derive(Debug, Clone, PartialEq)]
struct Files {
    mood: String,
    quiet: PathBuf,
    talking: Option<PathBuf>,
}

/// `smile.webm` is the mood itself, and `smile-talk.webm` is for talking in that mood. The
/// usual mood is `idle.webm`, with `talk.webm`.
fn files(folder: &Path) -> io::Result<Vec<Files>> {
    let mut clips: Vec<(String, usize, PathBuf)> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            let kind = path.extension()?.to_str()?.to_lowercase();
            let kind = KINDS.iter().position(|known| *known == kind)?;
            let name = path.file_stem()?.to_str()?.trim().to_lowercase();
            (!name.starts_with('.')).then_some((name, kind, path))
        })
        .collect();
    clips.sort();
    // The same name twice, such as a picture and a clip: the better kind wins.
    clips.dedup_by(|later, first| later.0 == first.0);

    let find = |name: &str| {
        let found = clips.iter().find(|(known, _, _)| known == name);
        found.map(|(_, _, path)| path.clone())
    };
    let talking = |mood: &str| {
        let named = find(&format!("{mood}-{TALKING}"));
        match mood {
            USUAL => named.or_else(|| find(TALKING)),
            _ => named,
        }
    };
    let ending = format!("-{TALKING}");
    let mut moods: Vec<Files> = clips
        .iter()
        .filter(|(name, _, _)| name != TALKING && !name.ends_with(&ending))
        .map(|(name, _, path)| Files {
            mood: name.clone(),
            quiet: path.clone(),
            talking: talking(name),
        })
        .collect();
    moods.sort_by_key(|files| FIRST.iter().position(|n| *n == files.mood).unwrap_or(99));
    Ok(moods)
}

/// Reads every clip. They are all brought to the size of the first one, so the character
/// does not jump when its mood changes.
fn load(folder: &Path) -> io::Result<Vec<Mood>> {
    let files = files(folder)?;
    let first = files.first().ok_or_else(|| {
        let message = format!("there are no clips in {}", folder.display());
        io::Error::new(io::ErrorKind::NotFound, message)
    })?;
    let size = clip::size_of(&first.quiet)?;
    let paths = files.iter().flat_map(|files| {
        let talking = files.talking.iter();
        std::iter::once(&files.quiet).chain(talking)
    });
    let waiting = Mutex::new(paths.cloned().enumerate().collect::<Vec<_>>());
    let done = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..READERS {
            scope.spawn(|| {
                loop {
                    let next = waiting.lock().unwrap().pop();
                    let Some((place, path)) = next else { return };
                    let clip = Clip::read(&path, size).map_err(|error| {
                        let name = touchstone_overlay::name(&path);
                        io::Error::other(format!("{name}: {error}"))
                    });
                    done.lock().unwrap().push((place, clip));
                }
            });
        }
    });
    let mut clips = done.into_inner().unwrap();
    clips.sort_by_key(|(place, _)| *place);
    let mut clips = clips.into_iter().map(|(_, clip)| clip);
    let mut next = || clips.next().expect("there is one for every file");
    files
        .into_iter()
        .map(|files| {
            Ok(Mood {
                name: files.mood,
                quiet: next()?,
                talking: files.talking.map(|_| next()).transpose()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_become_moods_in_a_fixed_order() {
        let folder = std::env::temp_dir().join(format!("touchstone-moods-{}", std::process::id()));
        let me = folder.join("Me");
        fs::create_dir_all(&me).unwrap();
        fs::create_dir_all(folder.join("Empty")).unwrap();
        for name in [
            "talk.webm",
            "Idle.png",
            "idle.webm",
            "smile.webm",
            "Smile-Talk.webm",
            "bonk.gif",
            "angry.png",
            "notes.txt",
        ] {
            fs::write(me.join(name), "").unwrap();
        }
        let found = characters(&folder).unwrap();
        let files = files(&me).unwrap();
        fs::remove_dir_all(&folder).unwrap();

        assert_eq!(found, std::slice::from_ref(&me));
        let names: Vec<_> = files.iter().map(|files| files.mood.as_str()).collect();
        assert_eq!(names, ["idle", "smile", "angry", "bonk"]);
        assert_eq!(files[0].quiet, me.join("idle.webm"));
        assert_eq!(files[0].talking, Some(me.join("talk.webm")));
        assert_eq!(files[1].talking, Some(me.join("Smile-Talk.webm")));
        assert_eq!(files[2].talking, None);
    }
}
