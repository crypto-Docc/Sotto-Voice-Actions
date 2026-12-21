//! Whole-utterance, local music commands. No transport, audio or profile I/O.
use crate::voice_actions::Quality;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Music {
    pub enabled: bool,
    pub step: u8,
    pub fallback: bool,
    pub disabled: Vec<String>,
    pub aliases: BTreeMap<String, Vec<String>>,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            enabled: true,
            step: 10,
            fallback: true,
            disabled: Vec::new(),
            aliases: BTreeMap::new(),
        }
    }
}

// Keep the UI vocabulary and the accepted action identifiers in one place.
const BASE: &[(&str, &[&str])] = &[
    (
        "next",
        &["следующий трек", "переключи трек", "следующая песня"],
    ),
    (
        "previous",
        &["предыдущий трек", "предыдущая песня", "верни прошлый трек"],
    ),
    (
        "pause",
        &[
            "пауза",
            "поставь паузу",
            "поставь на паузу",
            "останови музыку",
        ],
    ),
    (
        "play",
        &["включи музыку", "продолжи музыку", "сними с паузы"],
    ),
    (
        "quieter",
        &["потише", "сделай потише", "тише", "убавь громкость"],
    ),
    (
        "louder",
        &["погромче", "сделай погромче", "громче", "прибавь громкость"],
    ),
    ("mute", &["выключи звук", "отключи звук", "убери звук"]),
    ("unmute", &["включи звук", "верни звук", "восстанови звук"]),
    ("pc_quieter", &["на компьютере потише", "на компе потише"]),
    (
        "pc_louder",
        &["на компьютере погромче", "на компе погромче"],
    ),
    (
        "pc_mute",
        &["выключи звук на компьютере", "отключи звук на компе"],
    ),
    (
        "pc_unmute",
        &["включи звук на компьютере", "верни звук на компе"],
    ),
];

pub(crate) fn examples() -> BTreeMap<String, Vec<String>> {
    BASE.iter()
        .map(|&(id, phrases)| {
            (
                id.to_owned(),
                phrases.iter().map(|s| (*s).to_owned()).collect(),
            )
        })
        .collect()
}

fn action_id(id: &str) -> Option<&'static str> {
    BASE.iter()
        .find(|(name, _)| *name == id)
        .map(|&(name, _)| name)
}

fn unsafe_word(word: &str) -> bool {
    matches!(
        word,
        "не" | "ни"
            | "нет"
            | "нельзя"
            | "ненадо"
            | "никогда"
            | "отмена"
            | "отменить"
            | "отмени"
            | "отбой"
            | "отставить"
            | "передумал"
            | "передумала"
            | "подожди"
            | "если"
            | "или"
            | "либо"
            | "и"
            | "а"
            | "но"
            | "ли"
            | "зачем"
            | "почему"
            | "можно"
            | "можешь"
            | "скажи"
            | "сказать"
            | "сказал"
            | "сказала"
            | "говорю"
            | "говорит"
            | "повтори"
            | "команда"
            | "фраза"
            | "цитирую"
            | "пример"
            | "например"
            | "no"
            | "not"
            | "dont"
            | "cancel"
    )
}

// Do not strip quotes, questions, decimal points, signs or utterance boundaries.
// In particular a negative percentage must never turn into a positive one.
fn normalize(text: &str) -> Option<String> {
    if text.len() > 320 {
        return None;
    }
    let text = text.trim();
    let text = text.strip_suffix(['.', '!']).unwrap_or(text);
    let folded = text.to_lowercase().replace('ё', "е");
    let mut cleaned = String::new();
    let mut chars = folded.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ',' if cleaned.ends_with(char::is_alphabetic) => cleaned.push(' '),
            '-' | '‑'
                if cleaned.ends_with(char::is_alphabetic)
                    && chars.peek().is_some_and(|v| v.is_alphabetic()) =>
            {
                cleaned.push(' ');
            }
            '%' => cleaned.push_str(" % "),
            ' ' | '\t' | '\u{a0}' => cleaned.push(' '),
            _ if c.is_alphabetic() || c.is_ascii_digit() => cleaned.push(c),
            _ => return None,
        }
    }
    let mut tokens = Vec::new();
    let mut polite = false;
    for token in cleaned.split_whitespace() {
        if unsafe_word(token) {
            return None;
        }
        if matches!(token, "пожалуйста" | "плиз") && !polite {
            polite = true;
        } else {
            tokens.push(token);
        }
    }
    if tokens.first() == Some(&"просто") {
        tokens.remove(0);
    }
    (!tokens.is_empty() && tokens.len() <= 12).then(|| tokens.join(" "))
}

fn base(phrase: &str) -> Option<&'static str> {
    if let Some(&(id, _)) = BASE.iter().find(|(_, phrases)| phrases.contains(&phrase)) {
        return Some(id);
    }
    Some(match phrase {
        "следующую песню"
        | "следующая композиция"
        | "песня вперед"
        | "трек вперед"
        | "смени трек"
        | "давай следующую"
        | "давай следующий трек"
        | "включи другую песню"
        | "переключи песню"
        | "переключи музыку"
        | "переключи на следующий трек"
        | "переключи на следующую песню"
        | "включи следующий трек"
        | "включи следующую песню"
        | "пропусти трек"
        | "поставь следующий трек"
        | "поставь следующую песню" => "next",
        "предыдущую песню"
        | "прошлый трек"
        | "прошлая песня"
        | "трек назад"
        | "песня назад"
        | "верни предыдущий трек"
        | "верни предыдущую песню"
        | "верни прошлую песню"
        | "включи предыдущий трек"
        | "включи предыдущую песню"
        | "поставь предыдущий трек"
        | "поставь предыдущую песню"
        | "переключи на предыдущий трек"
        | "предыдущая композиция" => "previous",
        "на паузу"
        | "паузу"
        | "поставь музыку на паузу"
        | "поставь на паузу музыку"
        | "поставь трек на паузу"
        | "поставь песню на паузу"
        | "останови воспроизведение"
        | "выключи музыку"
        | "приостанови музыку"
        | "музыку на паузу"
        | "останови трек"
        | "стоп музыка"
        | "музыка стоп"
        | "стоп музыку" => "pause",
        "включай музыку"
        | "продолжай музыку"
        | "продолжи воспроизведение"
        | "сними музыку с паузы"
        | "возобнови музыку"
        | "возобнови воспроизведение"
        | "включи воспроизведение"
        | "запусти музыку"
        | "воспроизведи музыку"
        | "сними паузу"
        | "поставь музыку"
        | "играй музыку"
        | "плей" => "play",
        "убавь звук"
        | "уменьши громкость"
        | "понизь громкость"
        | "убавь музыку"
        | "убавь громкость музыки"
        | "уменьши звук"
        | "сбавь громкость"
        | "чуть тише"
        | "немного тише"
        | "чуть потише"
        | "немного потише" => "quieter",
        "прибавь звук"
        | "увеличь громкость"
        | "повысь громкость"
        | "прибавь музыку"
        | "прибавь громкость музыки"
        | "увеличь звук"
        | "добавь громкости"
        | "добавь звук"
        | "чуть громче"
        | "немного громче"
        | "чуть погромче"
        | "немного погромче" => "louder",
        "выруби звук"
        | "звук выключи"
        | "звук отключи"
        | "выключи звук музыки"
        | "отключи звук музыки"
        | "заглуши музыку"
        | "заглуши звук"
        | "без звука" => "mute",
        "звук включи"
        | "звук верни"
        | "верни звук музыки"
        | "включи звук музыки"
        | "включи звук обратно"
        | "верни звук обратно" => "unmute",
        _ => return None,
    })
}

fn volume(phrase: &str) -> Option<&'static str> {
    let phrase = phrase
        .strip_prefix("сделай ")
        .or_else(|| phrase.strip_suffix(" сделай"))
        .unwrap_or(phrase);
    for subject in ["громкость музыки", "звук", "громкость", "музыку", "музыка"]
    {
        let value = phrase
            .strip_prefix(subject)
            .and_then(|rest| rest.strip_prefix(' '))
            .or_else(|| {
                phrase
                    .strip_suffix(subject)
                    .and_then(|rest| rest.strip_suffix(' '))
            });
        if let Some(value) = value {
            return match value {
                "тише" | "потише" => Some("quieter"),
                "громче" | "погромче" => Some("louder"),
                _ => None,
            };
        }
    }
    match phrase {
        "тише"
        | "потише"
        | "громче"
        | "погромче"
        | "чуть тише"
        | "чуть громче"
        | "чуть потише"
        | "чуть погромче"
        | "немного тише"
        | "немного громче" => base(phrase),
        _ => None,
    }
}

fn pc(word: &str) -> bool {
    matches!(word, "компе" | "компьютере" | "пк" | "ноутбуке")
}

fn player(phrase: &str) -> &str {
    for marker in [
        "в яндекс музыке",
        "на яндекс музыке",
        "яндекс музыка",
        "в яндексмузыке",
        "яндексмузыка",
    ] {
        if let Some(rest) = phrase
            .strip_prefix(marker)
            .and_then(|s| s.strip_prefix(' '))
            .or_else(|| {
                phrase
                    .strip_suffix(marker)
                    .and_then(|s| s.strip_suffix(' '))
            })
        {
            return rest;
        }
    }
    phrase
}

fn builtin(phrase: &str) -> Option<&'static str> {
    let mut parts: Vec<_> = phrase.split_whitespace().collect();
    if let Some(index) = parts.windows(2).position(|w| w[0] == "на" && pc(w[1])) {
        parts.drain(index..index + 2);
        if parts
            .iter()
            .any(|part| part.starts_with("музык") || part.starts_with("яндекс"))
        {
            return None;
        }
        let command = parts.join(" ");
        return match base(&command).or_else(|| volume(&command))? {
            "quieter" => Some("pc_quieter"),
            "louder" => Some("pc_louder"),
            "mute" => Some("pc_mute"),
            "unmute" => Some("pc_unmute"),
            _ => None,
        };
    }
    let phrase = player(phrase);
    base(phrase).or_else(|| volume(phrase))
}

// Only one known transcription error. Never approximate a negation,
// change the device or infer the difference between mute and unmute.
fn corrected(phrase: &str, sensitive: bool) -> Option<&'static str> {
    let mut words: Vec<_> = phrase.split_whitespace().collect();
    for i in 0..words.len() {
        let word = words[i];
        let next = words.get(i + 1).copied();
        let replacement = match (word, next) {
            ("по", Some("тише")) => "потише",
            ("по", Some("громче")) => "погромче",
            ("па", Some("узу")) => "паузу",
            ("па", Some("уза")) => "пауза",
            ("зделай", _) => "сделай",
            ("трэк", _) => "трек",
            ("следущий", _) => "следующий",
            ("следущая", _) => "следующая",
            ("предидущий", _) => "предыдущий",
            ("пагромче", _) if sensitive => "погромче",
            ("патише", _) if sensitive => "потише",
            ("погромчи", _) if sensitive => "погромче",
            ("потиши", _) if sensitive => "потише",
            ("громчи", _) if sensitive => "громче",
            ("тиши", _) if sensitive => "тише",
            ("поузу", _) if sensitive => "паузу",
            ("поуза", _) if sensitive => "пауза",
            _ => continue,
        };
        if matches!(word, "по" | "па") {
            words.remove(i + 1);
        }
        words[i] = replacement;
        return builtin(&words.join(" "));
    }
    None
}

impl Music {
    pub(crate) fn check(&mut self) -> Result<(), String> {
        let invalid = "invalid_music";
        let mut off = BTreeSet::new();
        if !(1..=20).contains(&self.step)
            || self
                .disabled
                .iter()
                .any(|id| action_id(id).is_none() || !off.insert(id))
        {
            return Err(invalid.into());
        }
        // Reserve all built-ins, even disabled actions and corrections that
        // would only become active after a mode change.
        let mut seen = BTreeSet::new();
        for (id, phrases) in &self.aliases {
            if action_id(id).is_none() || phrases.len() > 32 {
                return Err(invalid.into());
            }
            for raw in phrases {
                let key = normalize(raw).ok_or(invalid)?;
                if raw.chars().count() > 64
                    || key.chars().filter(|c| c.is_alphabetic()).count() < 3
                    || key.contains('%')
                    || key.split_whitespace().any(|s| s.starts_with("процент"))
                    || (!id.starts_with("pc_") && key.split_whitespace().any(pc))
                    || (id.starts_with("pc_")
                        && key
                            .split_whitespace()
                            .any(|s| s.starts_with("музык") || s.starts_with("яндекс")))
                    || builtin(&key).is_some()
                    || corrected(&key, true).is_some()
                    || !seen.insert(key)
                {
                    return Err(invalid.into());
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn recognize(
    text: &str,
    continuous: bool,
    quality: &Quality,
    music: &Music,
) -> Option<&'static str> {
    if !music.enabled {
        return None;
    }
    let phrase = normalize(text)?;
    let mut found = builtin(&phrase);
    // A rolling window can start or end in the middle of speech. Require
    // an exact built-in player command with two meaningful words. A player
    // label, preposition or intensifier cannot turn a fragment into a command.
    if continuous {
        let action = found?;
        if action.starts_with("pc_")
            || music.disabled.iter().any(|off| off == action)
            || player(&phrase)
                .split_whitespace()
                .filter(|word| !matches!(*word, "на" | "с" | "без" | "чуть" | "немного"))
                .nth(1)
                .is_none()
        {
            return None;
        }
        return Some(action);
    }
    if found.is_none()
        && quality.corrections
        && matches!(quality.mode.as_str(), "balanced" | "sensitive")
    {
        found = corrected(&phrase, quality.mode == "sensitive");
    }
    for (id, aliases) in &music.aliases {
        if aliases
            .iter()
            .any(|s| normalize(s).as_deref() == Some(phrase.as_str()))
        {
            if found.is_some() {
                return None;
            }
            found = Some(action_id(id)?);
        }
    }
    found.filter(|id| !music.disabled.iter().any(|off| off == *id))
}

fn number(words: &[&str]) -> Option<u8> {
    const SMALL: &[&str] = &[
        "ноль",
        "один",
        "два",
        "три",
        "четыре",
        "пять",
        "шесть",
        "семь",
        "восемь",
        "девять",
        "десять",
        "одиннадцать",
        "двенадцать",
        "тринадцать",
        "четырнадцать",
        "пятнадцать",
        "шестнадцать",
        "семнадцать",
        "восемнадцать",
        "девятнадцать",
    ];
    const TENS: &[&str] = &[
        "двадцать",
        "тридцать",
        "сорок",
        "пятьдесят",
        "шестьдесят",
        "семьдесят",
        "восемьдесят",
        "девяносто",
    ];
    let (&first, rest) = words.split_first()?;
    if rest.is_empty() {
        if first.bytes().all(|c| c.is_ascii_digit()) && (first == "0" || !first.starts_with('0')) {
            return first.parse::<u8>().ok().filter(|n| *n <= 100);
        }
        if first == "сто" {
            return Some(100);
        }
        if let Some(n) = SMALL.iter().position(|&word| word == first) {
            return Some(n as u8);
        }
    }
    let tens = 2 + TENS.iter().position(|&word| word == first)?;
    let units = match rest {
        [] => 0,
        [word] => 1 + SMALL[1..10].iter().position(|s| s == word)?,
        _ => return None,
    };
    Some((tens * 10 + units) as u8)
}

// Call only on completed short utterances. An absolute percentage is a
// player-only operation; there is no implicit or explicit system variant.
pub(crate) fn level(text: &str, music: &Music) -> Option<u8> {
    if !music.enabled {
        return None;
    }
    let phrase = normalize(text)?;
    // A percentage alone is common in conversation. Require a target or verb.
    if phrase.starts_with("на ") && player(&phrase) == phrase {
        return None;
    }
    let parts: Vec<_> = player(&phrase).split_whitespace().collect();
    let (unit, rest) = parts.split_last()?;
    if !matches!(*unit, "%" | "процент" | "процента" | "процентов") {
        return None;
    }
    let words = match rest {
        ["поставь" | "установи" | "сделай" | "выставь", other @ ..] => {
            other
        }
        _ => rest,
    };
    let value = match words {
        ["на", value @ ..] => value,
        ["громкость" | "звук", "музыки", value @ ..]
        | ["громкость" | "звук", "яндекс", "музыки", value @ ..]
        | ["яндекс", "музыку", value @ ..]
        | ["громкость" | "звук" | "музыка" | "музыку", value @ ..] => {
            value.strip_prefix(&["на"]).unwrap_or(value)
        }
        _ => return None,
    };
    number(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(text: &str) -> Option<&'static str> {
        recognize(text, false, &Quality::default(), &Music::default())
    }

    #[test]
    fn defaults_and_every_ui_example_round_trip() {
        let mut music: Music = serde_json::from_str("{}").unwrap();
        music.check().unwrap();
        assert!(music.enabled && music.fallback);
        assert_eq!(music.step, 10);
        let examples = examples();
        assert_eq!(examples.len(), 12);
        for (id, phrases) in examples {
            assert!(!phrases.is_empty());
            music.disabled = vec![id.clone()];
            for phrase in phrases {
                assert_eq!(heard(&phrase), Some(id.as_str()), "{phrase}");
                assert_eq!(recognize(&phrase, true, &Quality::default(), &music), None);
                assert_eq!(recognize(&phrase, false, &Quality::default(), &music), None);
            }
        }
    }

    #[test]
    fn music_under_speech_requires_an_exact_player_command_pair() {
        let quality = Quality {
            mode: "sensitive".into(),
            ..Quality::default()
        };
        let music = Music::default();
        for (phrase, id) in [
            ("переключи трек", "next"),
            ("предыдущая песня", "previous"),
            ("поставь на паузу", "pause"),
            ("поставь паузу", "pause"),
            ("включи музыку", "play"),
            ("Сделай потише!", "quieter"),
            ("погромче сделай", "louder"),
            ("выключи звук", "mute"),
            ("включи звук", "unmute"),
        ] {
            assert_eq!(
                recognize(phrase, true, &quality, &music),
                Some(id),
                "{phrase}"
            );
        }
        for phrase in [
            "пауза",
            "погромче",
            "просто потише",
            "пожалуйста тише",
            "на паузу",
            "чуть громче",
            "немного потише",
            "без звука",
            "Яндекс Музыка, громче",
            "на компе потише",
            "сделай громче на компьютере",
            "звук на пк отключи",
            "сделай по тише",
            "зделай громче",
            "переключи трэк",
            "поставь поузу",
            "на 30%",
            "громкость музыки на тридцать процентов",
            "не переключи трек",
            "переключи трек нет",
            "он сказал поставь паузу",
            "и сделай потише",
            "поставь на паузу и включи музыку",
            "погромче сделай завтра",
        ] {
            assert_eq!(recognize(phrase, true, &quality, &music), None, "{phrase}");
        }
    }

    #[test]
    fn standalone_requests_and_explicit_targets() {
        for (text, action) in [
            ("Сделай потише!", "quieter"),
            ("просто потише", "quieter"),
            ("Сделай, пожалуйста, музыку потише.", "quieter"),
            ("погромче сделай", "louder"),
            ("прибавь звук", "louder"),
            ("громче в Яндекс Музыке", "louder"),
            ("ПЕРЕКЛЮЧИ ТРЕК", "next"),
            ("Яндекс Музыка, следующую песню", "next"),
            ("трек назад", "previous"),
            ("поставь паузу", "pause"),
            ("поставь музыку на паузу", "pause"),
            ("сними с паузы", "play"),
            ("отключи звук", "mute"),
            ("включи звук", "unmute"),
            ("на компе потише", "pc_quieter"),
            ("сделай звук на компьютере тише", "pc_quieter"),
            ("на ПК прибавь громкость", "pc_louder"),
            ("на компьютере выключи звук", "pc_mute"),
            ("верни звук на компе", "pc_unmute"),
        ] {
            assert_eq!(heard(text), Some(action), "{text}");
        }
    }

    #[test]
    fn never_extract_a_command_from_other_speech() {
        for text in [
            "не ставь паузу",
            "Нет, погромче",
            "переключи трек не надо",
            "не-погромче",
            "сделай потише?",
            "просто потише…",
            "«поставь паузу»",
            "он сказал громче",
            "как сделать потише",
            "на компьютере погромче и потише",
            "пауза или плей",
            "пауза. включи музыку",
            "включи звук, выключи звук",
            "я хочу предыдущий трек",
            "можно потише",
            "Джарвис, сделай погромче",
            "прибавь громкость на компьютере в Яндекс Музыке",
            "громче на компе на пк",
            "на компьютере следующий трек",
            "музыку погромче на компьютере",
            "громче на 30%",
            "следующий",
            "назад",
            "давай",
            "продолжай",
            "стоп",
            "звук",
            "тише едешь дальше будешь",
            "переиграй трек",
            "потише пожалуйста нет",
        ] {
            assert_eq!(heard(text), None, "{text}");
        }
    }

    #[test]
    fn corrections_obey_mode_and_never_guess_between_opposites() {
        let music = Music::default();
        let check = |text, q: &Quality| recognize(text, false, q, &music);
        let mut q = Quality::default();
        assert_eq!(check("сделай по тише", &q), Some("quieter"));
        assert_eq!(check("переключи трэк", &q), Some("next"));
        assert_eq!(check("пагромче", &q), None);
        q.mode = "sensitive".into();
        assert_eq!(check("пагромче", &q), Some("louder"));
        assert_eq!(check("на компе по громче", &q), Some("pc_louder"));
        for text in [
            "включ звук",
            "выключ звук",
            "по тише не надо",
            "зделай по тише",
        ] {
            assert_eq!(check(text, &q), None);
        }
        q.corrections = false;
        assert_eq!(check("сделай по тише", &q), None);
        assert_eq!(check("пагромче", &q), None);
        assert_eq!(check("сделай потише", &q), Some("quieter"));
    }

    #[test]
    fn settings_reject_reserved_and_ambiguous_aliases_even_if_disabled() {
        for step in [0, 21, 255] {
            assert!(Music {
                step,
                ..Music::default()
            }
            .check()
            .is_err());
        }
        let mut music = Music::default();
        music.disabled = vec!["other".into()];
        assert!(music.check().is_err());
        music.disabled = vec!["next".into(), "next".into()];
        assert!(music.check().is_err());
        music.disabled.pop();
        for alias in [
            "",
            "НЕ НАДО",
            "х",
            "Следующий трек!",
            "просто потише",
            "погромче сделай",
            "по-громче",
            "паГромче",
            "на тридцать процентов",
            "на 30%",
            "на компе потише",
        ] {
            music.aliases.insert("pause".into(), vec![alias.into()]);
            assert!(music.check().is_err(), "{alias}");
        }
        music
            .aliases
            .insert("pause".into(), vec!["Всё замри".into()]);
        music
            .aliases
            .insert("next".into(), vec!["ВСЕ   замри.".into()]);
        assert!(music.check().is_err());
        assert_eq!(
            recognize("всё замри", false, &Quality::default(), &music),
            None
        );
        music.aliases.remove("next");
        music.check().unwrap();
        assert_eq!(
            recognize("все замри", false, &Quality::default(), &music),
            Some("pause")
        );
        assert_eq!(
            recognize("все замри", true, &Quality::default(), &music),
            None
        );
        music.enabled = false;
        assert_eq!(
            recognize("все замри", false, &Quality::default(), &music),
            None
        );
        assert_eq!(
            recognize("погромче", false, &Quality::default(), &music),
            None
        );
        assert_eq!(level("на 30%", &music), None);
        music
            .aliases
            .insert("other".into(), vec!["другой режим".into()]);
        assert!(music.check().is_err());
    }

    #[test]
    fn percentage_is_absolute_bounded_and_player_only() {
        let music = Music::default();
        for n in 0..=100 {
            assert_eq!(level(&format!("громкость на {n}%"), &music), Some(n));
            assert_eq!(level(&format!("на {n}%"), &music), None);
        }
        for (text, n) in [
            ("громкость на тридцать процентов", 30),
            ("поставь музыку на двадцать один процент", 21),
            ("Яндекс Музыка, на 45 %", 45),
            ("сделай громкость музыки на семьдесят два процента", 72),
            ("установи громкость сто процентов", 100),
            ("сделай на ноль процентов", 0),
        ] {
            assert_eq!(level(text, &music), Some(n), "{text}");
            assert_eq!(heard(text), None, "{text}");
        }
        for text in [
            "30%",
            "на 30",
            "на 101%",
            "на сто один процент",
            "на -30%",
            "на +30%",
            "на 3.5%",
            "на 3,5%",
            "на 3 5%",
            "на 010%",
            "на 30%%",
            "не на 30%",
            "на 30% нет",
            "громкость на компьютере на 30%",
            "на 30% на компе",
            "тише на 30%",
            "прибавь на 30%",
            "процентов 30",
            "на 30% или 40%",
            "на 30%?",
            "сказал на 30%",
        ] {
            assert_eq!(level(text, &music), None, "{text}");
        }
    }
}
