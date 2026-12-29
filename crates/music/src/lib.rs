//! Background music: the songs in a folder, and a deck that plays them.

mod deck;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use touchstone_core::{MusicMode, VOLUMES};

pub use deck::{Deck, Happened, Heard, Playing};

const KINDS: [&str; 8] = ["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma"];

/// Every song in the folder, by name. Makes the folder if it is not there, so there is
/// somewhere to put songs.
pub fn songs(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(folder)?;
    let mut songs: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_song(path))
        .collect();
    songs.sort_by_key(|path| title(path).to_lowercase());
    Ok(songs)
}

fn is_song(path: &Path) -> bool {
    let kind = path
        .extension()
        .map(|kind| kind.to_string_lossy().to_lowercase());
    kind.is_some_and(|kind| KINDS.contains(&kind.as_str()))
}

/// The file's name without its ending.
pub fn title(song: &Path) -> String {
    let name = song.file_stem().unwrap_or(song.as_os_str());
    name.to_string_lossy().into()
}

/// The song after this one. `None` if the folder is empty.
fn next_song(
    mode: MusicMode,
    songs: &[PathBuf],
    current: &Path,
    pick: impl FnOnce(usize) -> usize,
) -> Option<PathBuf> {
    let place = songs.iter().position(|song| song == current);
    match mode {
        // Even if it was moved out of the folder since.
        MusicMode::Repeat => Some(current.into()),
        MusicMode::Playlist => {
            let next = place.map_or(0, |place| place + 1) % songs.len().max(1);
            songs.get(next).cloned()
        }
        MusicMode::Random => {
            let others: Vec<_> = songs.iter().filter(|song| *song != current).collect();
            match others.is_empty() {
                true => songs.first().cloned(),
                false => Some(others[pick(others.len())].clone()),
            }
        }
    }
}

/// The next volume up or down, or the same one at either end.
pub fn step_volume(volume: u8, louder: bool) -> u8 {
    let step = match louder {
        true => VOLUMES.into_iter().find(|v| *v > volume),
        false => VOLUMES.into_iter().rev().find(|v| *v < volume),
    };
    step.unwrap_or(volume)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_choose_the_next_song() {
        let songs: Vec<PathBuf> = ["a", "b", "c"].map(PathBuf::from).into();
        let next = |mode, current: &str| {
            let song = next_song(mode, &songs, Path::new(current), |count| count - 1);
            song.map(|song| song.to_string_lossy().into_owned())
        };
        assert_eq!(next(MusicMode::Repeat, "b").as_deref(), Some("b"));
        assert_eq!(next(MusicMode::Playlist, "a").as_deref(), Some("b"));
        assert_eq!(next(MusicMode::Playlist, "c").as_deref(), Some("a"));
        // Never the same one twice in a row.
        assert_eq!(next(MusicMode::Random, "c").as_deref(), Some("b"));
        let one = [PathBuf::from("a")];
        let again = next_song(MusicMode::Random, &one, Path::new("a"), |_| 0);
        assert_eq!(again.as_deref(), Some(Path::new("a")));
        assert_eq!(
            next_song(MusicMode::Playlist, &[], Path::new("a"), |_| 0),
            None
        );
    }

    #[test]
    fn volume_steps_stop_at_the_ends() {
        assert_eq!(step_volume(25, true), 50);
        assert_eq!(step_volume(25, false), 10);
        assert_eq!(step_volume(10, false), 10);
        assert_eq!(step_volume(100, true), 100);
    }

    #[test]
    fn only_songs_are_listed() {
        let dir = std::env::temp_dir().join(format!("touchstone-songs-{}", std::process::id()));
        assert!(songs(&dir).unwrap().is_empty());
        for name in ["b.MP3", "A.flac", "cover.jpg"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let titles: Vec<String> = songs(&dir).unwrap().iter().map(|s| title(s)).collect();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(titles, ["A", "b"]);
    }
}
