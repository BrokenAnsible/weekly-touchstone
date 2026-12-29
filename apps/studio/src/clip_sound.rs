//! Turns what a clip should sound like into where that sound comes from.

use touchstone_library::ClipMusic;
use touchstone_media::SoundPlan;

/// The tracks of a recording that keeps them apart.
const EVERYTHING: usize = 0;
const GAME: usize = 1;
const MUSIC: usize = 2;

/// Older recordings have one track with everything, and never any music in it.
pub fn plan(separate: bool, music: &ClipMusic) -> SoundPlan {
    let game = if separate { GAME } else { EVERYTHING };
    match music {
        ClipMusic::Captured => SoundPlan::Track(EVERYTHING),
        ClipMusic::CapturedAt(volume) if separate => SoundPlan::WithTrack {
            game,
            music: MUSIC,
            volume: *volume,
        },
        ClipMusic::CapturedAt(_) | ClipMusic::None => SoundPlan::Track(game),
        ClipMusic::Song { song, volume } => SoundPlan::WithSong {
            game,
            song: song.clone(),
            volume: *volume,
        },
    }
}
