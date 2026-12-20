//! A hit returns only the configured spelling. No transcript leaves this module.
use crate::voice_actions::Quality;

fn folded(s: &str) -> String {
    s.to_lowercase()
        .replace('ё', "е")
        .replace(['‐', '‑'], "-")
        .replace(['\'', '’'], "")
        .split(|ch: char| !ch.is_alphanumeric() && ch != '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn verb(s: &str) -> bool {
    matches!(
        s,
        "откройся" | "запустись" | "включись" | "проснись" | "отзовись" | "появись"
    )
}

fn greeting(s: &str) -> bool {
    matches!(s, "эй" | "hey" | "привет" | "слушай")
}

fn cancel(s: &str) -> bool {
    matches!(
        s,
        "не" | "нет"
            | "ни"
            | "никогда"
            | "нельзя"
            | "стоп"
            | "остановись"
            | "останови"
            | "остановить"
            | "хватит"
            | "отмена"
            | "отмени"
            | "отменить"
            | "отбой"
            | "выключись"
            | "замолчи"
            | "перестань"
            | "выключи"
            | "отключись"
            | "прекрати"
            | "закройся"
            | "отставить"
            | "стой"
            | "подожди"
            | "погоди"
            | "отключи"
            | "передумал"
            | "передумала"
            | "ненадо"
            | "невключайся"
            | "неоткрывайся"
            | "незапускайся"
            | "stop"
            | "dont"
            | "not"
            | "no"
            | "never"
            | "cancel"
            | "abort"
            | "wait"
    )
}

fn reported(s: &str) -> bool {
    matches!(
        s,
        "скажи"
            | "скажите"
            | "говорю"
            | "говорим"
            | "говорит"
            | "говорят"
            | "говорил"
            | "говорила"
            | "говорили"
            | "говори"
            | "сказал"
            | "сказала"
            | "сказали"
            | "сказать"
            | "написано"
            | "написал"
            | "написала"
            | "напиши"
            | "произнеси"
            | "произнес"
            | "произнесла"
            | "произнести"
            | "повтори"
            | "повторяй"
            | "повторил"
            | "услышал"
            | "услышала"
            | "цитирую"
            | "цитата"
            | "цитаты"
            | "кавычки"
            | "кавычках"
            | "фраза"
            | "фразу"
            | "фразы"
            | "слова"
            | "слово"
            | "пример"
            | "команда"
            | "команду"
            | "команды"
            | "например"
            | "называется"
            | "обсуждал"
            | "про"
            | "видео"
            | "если"
            | "say"
            | "saying"
            | "said"
            | "says"
            | "repeat"
            | "quote"
            | "quoted"
            | "phrase"
            | "example"
            | "command"
            | "if"
    )
}

fn cancelled(tokens: &[&str]) -> bool {
    // Check both sides of the entire available window. In particular a late
    // cancellation must not be hidden by intervening words or a hyphen.
    tokens.iter().flat_map(|s| s.split('-')).any(cancel)
        || tokens.windows(2).any(|pair| pair == ["don", "t"])
}

fn quoted(text: &str, tokens: &[&str]) -> bool {
    text.contains(['«', '»', '"', '“', '”', '„', '‘'])
        || text
            .split_whitespace()
            .any(|s| s.starts_with(['\'', '’']) || s.ends_with(['\'', '’']))
        || tokens.iter().flat_map(|s| s.split('-')).any(reported)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Exact,
    Historical,
    Similar,
    // These forms contain their own address marker.
    Joined,
}

fn historical(name: &str, heard: &str) -> bool {
    matches!(
        (name, heard),
        ("джарвис", "джарвиз") | ("крипто док", "криптодок" | "крипто-док")
    )
}

fn add(forms: &mut Vec<(String, Kind)>, name: &str, text: String, kind: Kind) {
    if text != name && !forms.iter().any(|(other, _)| *other == text) {
        let kind = if historical(name, &text) {
            Kind::Historical
        } else {
            kind
        };
        forms.push((text, kind));
    }
}

// Generate one local edit at a time, never a product of independent edits.
// Short components remain literal even in a longer, multi-word address.
fn sound_edits(name: &str, sensitive: bool, forms: &mut Vec<(String, Kind)>) {
    const COMMON: &[&str] = &[
        "ао", "еи", "бп", "вф", "гк", "дт", "жш", "зс", "bp", "vf", "gk", "dt", "zs",
    ];
    const EXTRA: &[&str] = &["ая", "эе", "ыи", "ую", "ck", "iy", "ae", "ei", "ou"];
    let mut start = 0;
    for part in name.split([' ', '-']) {
        let letters: Vec<_> = part.chars().collect();
        let len = letters.len();
        if len >= 5 && letters.iter().all(|c| c.is_alphabetic()) {
            for (i, (offset, c)) in part.char_indices().enumerate() {
                let pos = start + offset;
                let mut replace = |replacement: &str| {
                    let mut edited = name.to_owned();
                    edited.replace_range(pos..pos + c.len_utf8(), replacement);
                    add(forms, name, edited, Kind::Similar);
                };
                let extra = if sensitive { EXTRA } else { &[] };
                for pair in COMMON.iter().chain(extra).filter(|pair| pair.contains(c)) {
                    if let Some(other) = pair.chars().find(|&ch| ch != c) {
                        replace(&other.to_string());
                    }
                }
                // No arbitrary insertions, truncated endings or shortened four-letter names.
                if i > 0 && i + 1 < len {
                    let previous = letters[i - 1];
                    let next = letters[i + 1];
                    if len >= 6 && (previous == c || next == c || (sensitive && len >= 7)) {
                        replace("");
                    }
                    if sensitive && len >= 6 && previous != c && next != c {
                        replace(&format!("{c}{c}"));
                    }
                }
            }
        }
        start += part.len() + 1;
    }
}

fn forms(name: &str, mode: &str) -> Vec<(String, Kind)> {
    let mut result = Vec::new();
    if !matches!(mode, "balanced" | "sensitive") {
        return result;
    }
    if name.chars().filter(|c| c.is_alphabetic()).count() < 5 {
        // For short names keep every letter, and require an unambiguous
        // address boundary. Do not turn "эйва" into an invocation of "ва".
        if name.chars().all(char::is_alphabetic) && name.chars().count() >= 2 {
            for marker in ["эй", "hey", "привет", "слушай"] {
                add(&mut result, name, format!("{marker}-{name}"), Kind::Joined);
            }
        }
        return result;
    }
    let mut similar = |s: String| add(&mut result, name, s, Kind::Similar);
    if name == "джарвис" {
        for alias in ["джарвиз", "жарвис", "жарвиз"] {
            similar(alias.into());
        }
    }
    if name.contains(['-', ' ']) {
        similar(name.replace('-', " "));
        similar(name.replace(' ', "-"));
        similar(name.replace(['-', ' '], ""));
    } else if name.chars().all(char::is_alphabetic) {
        // A split must leave two substantial pieces. Never scan a suffix of
        // an arbitrary longer token for an embedded wake word.
        let len = name.chars().count();
        let min = if mode == "sensitive" { 2 } else { 3 };
        for (i, (offset, _)) in name.char_indices().enumerate() {
            if i >= min && i + min <= len {
                let (left, right) = name.split_at(offset);
                similar(format!("{left} {right}"));
                similar(format!("{left}-{right}"));
            }
        }
    }
    sound_edits(name, mode == "sensitive", &mut result);
    for text in [
        format!("эй{name}"),
        format!("эй-{name}"),
        format!("hey{name}"),
        format!("hey-{name}"),
        format!("привет{name}"),
        format!("слушай{name}"),
        format!("запусти{name}"),
        format!("откройся{name}"),
        format!("{name}включись"),
        format!("{name}откройся"),
        format!("{name}проснись"),
        format!("{name}запустись"),
    ] {
        add(&mut result, name, text, Kind::Joined);
    }
    result
}

pub(crate) fn variants(word: &str, mode: &str) -> Vec<String> {
    forms(&folded(word), mode)
        .into_iter()
        .map(|(s, _)| s)
        .collect()
}

#[derive(Clone, Copy)]
struct Hit {
    start: usize,
    end: usize,
    id: usize,
    kind: Kind,
    disabled: bool,
}

fn addressed(tokens: &[&str], hit: Hit) -> bool {
    if hit.kind == Kind::Joined {
        return true;
    }
    let left = tokens[..hit.start]
        .iter()
        .rev()
        .copied()
        .find(|&s| s != "пожалуйста")
        .unwrap_or("");
    let right = tokens[hit.end..]
        .iter()
        .copied()
        .find(|&s| s != "пожалуйста")
        .unwrap_or("");
    // "Open doc" can be a file request. Short names need a direct address.
    verb(left)
        || verb(right)
        || greeting(left)
        || (matches!(left, "открой" | "запусти" | "запустиь")
            && tokens[hit.start..hit.end]
                .iter()
                .flat_map(|s| s.chars())
                .filter(|c| c.is_alphabetic())
                .count()
                >= 5)
}

pub(crate) fn recognize<'a>(
    text: &str,
    words: &'a [String],
    continuous: bool,
    quality: &Quality,
) -> Option<&'a str> {
    let phrase = folded(text);
    if phrase.is_empty() {
        return None;
    }
    let tokens: Vec<_> = phrase.split_whitespace().collect();
    if cancelled(&tokens) {
        return None;
    }
    let names: Vec<_> = words.iter().map(|s| folded(s)).collect();
    // Preserve isolated literal names, including punctuation added by ASR.
    if !continuous {
        if let Some(id) = names.iter().position(|name| *name == phrase) {
            return Some(&words[id]);
        }
    }
    if quoted(text, &tokens) {
        return None;
    }

    let mut hits = Vec::new();
    for (id, name) in names.iter().enumerate() {
        if name.is_empty() {
            continue;
        }
        let mut candidates = if quality.corrections {
            forms(name, &quality.mode)
        } else {
            Vec::new()
        };
        candidates.push((name.clone(), Kind::Exact));
        for (candidate, kind) in candidates {
            let parts: Vec<_> = candidate.split_whitespace().collect();
            for (start, window) in tokens.windows(parts.len()).enumerate() {
                if window == parts {
                    hits.push(Hit {
                        start,
                        end: start + parts.len(),
                        id,
                        kind,
                        disabled: kind != Kind::Exact && quality.disabled.contains(&candidate),
                    });
                }
            }
        }
    }

    // A full phrase shadows its suffix, including when disabled. For the same
    // span a configured spelling beats any guesses. Tied guesses never win.
    hits.sort_by_key(|h| (h.start, std::cmp::Reverse(h.end), h.kind != Kind::Exact));
    let mut selected = None;
    let mut previous: Option<Hit> = None;
    for (index, &hit) in hits.iter().enumerate() {
        if let Some(prior) = previous {
            if hit.start < prior.end {
                continue;
            }
            let between = &tokens[prior.end..hit.start];
            if between.is_empty()
                || between
                    .iter()
                    .any(|s| matches!(*s, "и" | "или" | "либо" | "and" | "or"))
            {
                return None;
            }
        }
        previous = Some(hit);
        let isolated = !continuous
            && hit.kind == Kind::Historical
            && hit.start == 0
            && hit.end == tokens.len();
        if !isolated && !addressed(&tokens, hit) {
            continue;
        }
        if hit.disabled
            || hits.get(index + 1).is_some_and(|next| {
                next.start == hit.start
                    && next.end == hit.end
                    && (hit.kind != Kind::Exact || next.kind == Kind::Exact)
            })
        {
            return None;
        }
        if selected.is_some_and(|id| id != hit.id) {
            return None;
        }
        selected = Some(hit.id);
    }
    selected.map(|id| words[id].as_str())
}

#[cfg(test)]
pub(crate) fn match_call<'a>(text: &str, words: &'a [String], continuous: bool) -> Option<&'a str> {
    recognize(text, words, continuous, &Quality::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(text: &str, long: bool) -> Option<String> {
        let words = [
            "Джарвис",
            "Jarvis",
            "Док",
            "Докс",
            "Доки",
            "Крипто Док",
            "Мой помощник",
        ]
        .map(String::from);
        match_call(text, &words, long).map(str::to_owned)
    }
    #[test]
    fn explicit_address_can_be_inside_a_longer_utterance() {
        for (text, name) in [
            ("Тут музыка, эй, Джарвис, ты меня слышишь?", "Джарвис"),
            (
                "Давай попробуем ещё раз, Джарвис, включись, пожалуйста",
                "Джарвис",
            ),
            ("Пока тут шумно, эй Крипто Док, откройся", "Крипто Док"),
            (
                "а вот откройся, пожалуйста, криптодок, мне нужно поговорить",
                "Крипто Док",
            ),
            ("Hey Jarvis, are you there?", "Jarvis"),
            ("Пора работать, Док, проснись, пожалуйста", "Док"),
            ("Привет, мой помощник, как ты?", "Мой помощник"),
            ("А теперь Джарвиз, запустись и помоги", "Джарвис"),
            ("Доктор помощник, док. Привет, Джарвис.", "Джарвис"),
            ("Эй Джарвис, включись, там Док звонит", "Джарвис"),
        ] {
            for continuous in [false, true] {
                assert_eq!(check(text, continuous).as_deref(), Some(name), "{text}");
            }
        }
    }
    #[test]
    fn one_confusable_sound_requires_a_unique_explicit_address() {
        for long in [true, false] {
            let custom = ["Гордон", "Кортон"].map(String::from);
            assert_eq!(match_call("Эй, Кордон", &custom, long), None);
            assert_eq!(match_call("Эй, Кортон", &custom[..1], long), None);
            assert_eq!(match_call("Эй, Кордон", &custom[..1], long), Some("Гордон"));
            assert_eq!(match_call("Кордон", &custom[..1], long), None);
            for names in [
                ["Гордон", "Кортон", "Кордон"],
                ["Кордон", "Гордон", "Кортон"],
            ] {
                assert_eq!(
                    match_call("Эй, Кордон", &names.map(String::from), long),
                    Some("Кордон")
                );
            }
            assert_eq!(
                check("Привет Крипта Док", long).as_deref(),
                Some("Крипто Док")
            );
            assert_eq!(check("Эй, Крипто Дог", long), None);
            assert_eq!(check("Эй, Дог", long), None);
            assert_eq!(check("Эй, Джарвиз и Док, включитесь", long), None);
            assert_eq!(
                check("Эй, Джарвиз, пожалуйста, ты пока что не включайся", long),
                None
            );
            assert_eq!(check("Я сказал эй, Крипта Док", long), None);
            assert_eq!(check("Джарвес, не запускайся", long), None);
            assert_eq!(check("Эй, Джарвисом", long), None);
            assert_eq!(check("Эй, Джарвин", long), None);
            assert_eq!(check("Эй, Джарвic", long), None);
            assert_eq!(check("Эй, Джарфез", long), None);
            assert_eq!(check("Запустиь Джарвиз", long).as_deref(), Some("Джарвис"));
            assert_eq!(
                match_call("Эй, парус пилот", &["Барус Билот".into()], long),
                None
            );
            assert_eq!(check("Hey, Jarviz", long).as_deref(), Some("Jarvis"));
        }
    }

    #[test]
    fn noise_variants_need_an_explicit_call_and_a_configured_name() {
        for alias in ["Жарвис", "Джарвес", "Жарвиз"] {
            for continuous in [false, true] {
                assert_eq!(check(alias, continuous), None);
                assert_eq!(check(&format!("Я сказал привет {alias}"), continuous), None);
                assert_eq!(check(&format!("{alias} не открывайся"), continuous), None);
                assert_eq!(
                    check(&format!("Упомянули {alias} в разговоре"), continuous),
                    None
                );
                let call = format!("А теперь {alias}, откройся");
                assert_eq!(check(&call, continuous).as_deref(), Some("Джарвис"));
                assert_eq!(match_call(&call, &["Jarvis".into()], continuous), None);
                let explicit = ["Джарвис".to_string(), alias.to_string()];
                assert_eq!(match_call(&call, &explicit, continuous), Some(alias));
            }
        }
    }

    #[test]
    fn one_word_requires_a_short_isolated_utterance() {
        for word in ["Док", "Крипто Док", "Джарвис", "Jarvis", "Докс", "Доки"]
        {
            assert!(check(word, false).is_some());
            assert!(check(word, true).is_none());
        }
    }
    #[test]
    fn negatives_quotes_incidental_mentions_and_substrings() {
        for text in [
            "там играет музыка и тут Джарвис отвечает",
            "доктор, включись",
            "не говори эй Джарвис",
            "эй Джарвис не надо",
            "он сказал эй Джарвис",
            "не надо, Док, откройся",
            "говорю про Jarvis",
            "команда «Эй Джарвис»",
            "откройся Джарвис нет",
            "Эй Джарвис остановись",
            "Джарвис и Док, проснись",
            "Эй Док, эй Джарвис",
            "Привет, Крипто Док и Джарвис",
            "Джарвис, открой браузер",
            "я считаю что Док сейчас придет",
            "включись супер-док",
            "Эй Крипто Доктор",
            "Эй Джарвис, пожалуйста, не включайся",
        ] {
            assert_eq!(check(text, true), None, "{text}");
            assert_eq!(check(text, false), None, "{text}");
        }
    }

    #[test]
    fn all_displayed_variants_can_be_disabled_and_none_shadow_an_exact_name() {
        for word in ["Гордон", "Marvin", "Крипто Док", "Север-Восток", "Джарвис"]
        {
            let words = [word.to_string()];
            let mut q = Quality::default();
            let options = variants(word, &q.mode);
            assert!(!options.is_empty());
            for option in options {
                let call = format!("Эй, {option}");
                q.disabled.clear();
                assert_eq!(recognize(&call, &words, true, &q), Some(word), "{call}");
                q.disabled.push(option.clone());
                assert_eq!(recognize(&call, &words, true, &q), None, "{call}");
                let explicit = [word.to_string(), option.clone()];
                assert_eq!(
                    recognize(&call, &explicit, true, &q),
                    Some(option.as_str()),
                    "{call}"
                );
            }
        }
    }

    #[test]
    fn controlled_edits_are_tied_to_mode_and_correction_switch() {
        let mut q = Quality::default();
        let names = ["Северин", "Marvin", "Беллами", "Джарвис"].map(String::from);
        for (text, name) in [("Эй, Севрин", "Северин"), ("Hey Marrvin", "Marvin")] {
            assert_eq!(recognize(text, &names, false, &q), None);
            q.mode = "sensitive".into();
            assert_eq!(recognize(text, &names, true, &q), Some(name));
            q.mode = "balanced".into();
        }
        assert_eq!(
            recognize("Привет, Белами", &names, true, &q),
            Some("Беллами")
        );
        assert_eq!(recognize("Hey Marfin", &names, true, &q), Some("Marvin"));
        q.corrections = false;
        for mode in ["balanced", "sensitive"] {
            q.mode = mode.into();
            assert_eq!(recognize("Джарвиз", &names, false, &q), None);
            assert_eq!(recognize("Hey Marfin", &names, true, &q), None);
            assert_eq!(recognize("ЭйСеверин", &names, true, &q), None);
            assert_eq!(recognize("Hey Marvin", &names, true, &q), Some("Marvin"));
        }
        q.corrections = true;
        q.mode = "unknown".into();
        assert!(variants("Северин", "unknown").is_empty());
        assert_eq!(recognize("Hey Marfin", &names, true, &q), None);
    }

    #[test]
    fn word_boundaries_and_fused_markers_are_explicit() {
        let names = ["Северин", "Синий Кит", "Звёздный-друг", "Marvin"].map(String::from);
        for (text, expected) in [
            ("Привет Севе рин", "Северин"),
            ("Эй, сев-ерин", "Северин"),
            ("Эй, синийкит", "Синий Кит"),
            ("Синий-кит, включись", "Синий Кит"),
            ("Эй звёздный друг", "Звёздный-друг"),
            ("ЭйСеверин", "Северин"),
            ("HeyMarvin", "Marvin"),
            ("Северинвключись", "Северин"),
        ] {
            assert_eq!(match_call(text, &names, true), Some(expected), "{text}");
        }
        for text in [
            "Марвин",
            "синийкит",
            "Сев-ерин",
            "Эй, несеверин",
            "hey marvins",
            "Hey Marvinчик",
        ] {
            assert_eq!(match_call(text, &names, false), None, "{text}");
        }
    }

    #[test]
    fn cancellation_quotation_and_coordination_override_both_edges() {
        for text in [
            "Hey Jarvis, don't start",
            "Hey Jarvis don’t",
            "hey Jarvis do not",
            "Эй Джарвис пожалуйста пока я записываю эту партию гитары не включайся",
            "Нет я сейчас просто хочу посмотреть как работает эй Джарвис",
            "Эй Джарвис стоп",
            "Эйджарвис — отменить",
            "не-открывайся эй Джарвис",
            "Он вчера произнес «Эй Джарвис»",
            "«Эй Джарвис»",
            "Эй Джарвис — сказал он",
            "Эй Джарвис или Док",
            "Эй Док либо Джарвиз",
            "Hey Jarvis and Док",
            "Эй Джарвис, Док",
            "Эй Джарвис, откройся, эй Док",
        ] {
            for long in [false, true] {
                assert_eq!(check(text, long), None, "{text}");
            }
        }
    }

    #[test]
    fn no_short_approximation_or_ambiguous_join() {
        assert_eq!(check("открой док", true), None);
        assert_eq!(check("Эй, Док", true).as_deref(), Some("Док"));
        for name in ["Док", "Доки", "Alex"] {
            let options = variants(name, "sensitive");
            assert_eq!(options.len(), 4);
            assert!(options
                .iter()
                .all(|v| v.ends_with(&format!("-{}", folded(name)))));
            assert_eq!(
                recognize(&options[0], &[name.into()], true, &Quality::default()),
                Some(name)
            );
        }
        let q = Quality::default();
        let words = ["Синий Кит", "Синий-Кит"].map(String::from);
        assert_eq!(recognize("эй синийкит", &words, true, &q), None);
        assert_eq!(
            recognize("эй синий кит", &words, true, &q),
            Some("Синий Кит")
        );
    }
}
