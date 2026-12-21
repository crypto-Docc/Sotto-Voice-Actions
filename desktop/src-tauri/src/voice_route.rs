//! One decision per clip. Only an action ID can reach the local command worker.
use crate::{
    music_commands::{self, Music},
    voice_actions::Quality,
    wake_context,
};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub(crate) enum Route<'a> {
    Wake(&'a str),
    Local(&'static str, Option<u8>),
    Miss,
}

pub(crate) fn resolve<'a>(
    text: &str,
    continuous: bool,
    names: &'a [String],
    quality: &Quality,
    music: &Music,
) -> Route<'a> {
    if let Some(word) = wake_context::recognize(text, names, continuous, quality) {
        return Route::Wake(word);
    }
    if music.enabled {
        if let Some(action) = music_commands::recognize(text, continuous, quality, music) {
            return Route::Local(action, None);
        }
        if !continuous {
            if let Some(percent) = music_commands::level(text, music) {
                return Route::Local("level", Some(percent));
            }
        }
    }
    Route::Miss
}

#[derive(Default)]
pub(crate) struct Repeats {
    last: Option<(&'static str, bool, Instant)>,
}

impl Repeats {
    pub(crate) fn admit(&mut self, id: &'static str, continuous: bool, now: Instant) -> bool {
        if let Some((last, overlap, at)) = self.last {
            // 3.6 s windows slide by 1.3 s. The same words can occur in three
            // windows. Isolated complete utterances can repeat much sooner.
            let guard = if overlap || continuous { 3800 } else { 900 };
            if id == last && now.saturating_duration_since(at) < Duration::from_millis(guard) {
                return false;
            }
        }
        self.last = Some((id, continuous, now));
        true
    }
}

pub(crate) fn journal(action: &str, result: Result<bool, &'static str>) -> &'static str {
    match result {
        Ok(true) => "music_fallback",
        Err("unavailable") => "music_unavailable",
        Err("ambiguous") => "music_ambiguous",
        Err("busy") => "music_busy",
        Err("unsupported") => "music_unsupported",
        Err(_) => "music_failed",
        Ok(false) => match action {
            "next" => "music_next",
            "previous" => "music_previous",
            "play" => "music_play",
            "pause" => "music_pause",
            "quieter" => "music_quieter",
            "louder" => "music_louder",
            "mute" => "music_mute",
            "unmute" => "music_unmute",
            "pc_quieter" => "music_pc_quieter",
            "pc_louder" => "music_pc_louder",
            "pc_mute" => "music_pc_mute",
            "pc_unmute" => "music_pc_unmute",
            "level" => "music_level",
            _ => "music_failed",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_utterance_one_destination() {
        let q = Quality::default();
        let mut m = Music::default();
        let names = ["Джарвис".to_owned()];
        assert_eq!(
            resolve("Джарвис", false, &names, &q, &m),
            Route::Wake("Джарвис")
        );
        assert_eq!(
            resolve("Переключи трек!", false, &names, &q, &m),
            Route::Local("next", None)
        );
        assert_eq!(
            resolve("Не переключай трек", false, &names, &q, &m),
            Route::Miss
        );
        assert_eq!(
            resolve("Сделай потише", false, &names, &q, &m),
            Route::Local("quieter", None)
        );
        assert_eq!(
            resolve("громкость музыки на 30 процентов", true, &names, &q, &m),
            Route::Miss
        );
        m.enabled = false;
        assert_eq!(
            resolve("Переключи трек", false, &names, &q, &m),
            Route::Miss
        );
        assert_eq!(
            resolve("Джарвис", false, &names, &q, &m),
            Route::Wake("Джарвис")
        );
    }

    #[test]
    fn overlapping_audio_is_not_a_second_action() {
        let mut gate = Repeats::default();
        let t = Instant::now();
        assert!(gate.admit("next", true, t));
        assert!(!gate.admit("next", true, t + Duration::from_millis(1300)));
        assert!(!gate.admit("next", false, t + Duration::from_millis(2600)));
        assert!(gate.admit("next", false, t + Duration::from_secs(4)));
        assert!(gate.admit("pause", false, t + Duration::from_secs(5)));
        assert!(!gate.admit("pause", false, t + Duration::from_millis(5400)));
    }

    #[test]
    fn every_menu_example_uses_the_matching_action_and_journal_code() {
        for (id, examples) in music_commands::examples() {
            for phrase in examples {
                let Route::Local(actual, _) =
                    resolve(&phrase, false, &[], &Quality::default(), &Music::default())
                else {
                    panic!("{id}: {phrase}");
                };
                assert_eq!(actual, id);
                assert_eq!(journal(actual, Ok(false)), format!("music_{id}"));
            }
        }
    }
}
