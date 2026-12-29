//! The panels' language. Every text is written in English where it belongs;
//! [`tr`] gives its Mexican Spanish from one catalogue, `assets/es-MX.txt`.
//!
//! A line of the catalogue is `English = Español`. `{}` stands for a value,
//! which is translated by itself. Text without a line stays as it is.

use crate::perf::FrameWarp;
use crate::settings::{Control, Row};
use crate::{KeyHint, Limiter, Notice, PerfView, SettingsView, Vram};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const SPANISH: &str = include_str!("../assets/es-MX.txt");

/// English until [`start`], so the code that makes a text reads its own words.
static ON: AtomicBool = AtomicBool::new(false);

/// `LARP_LANG` as the launcher hands it over: Mexican Spanish unless another
/// language is named. The others have no catalogue and read in English.
pub fn start(language: Option<&str>) {
    let spanish = language.map(str::trim).is_none_or(|l| {
        l.is_empty() || l.get(..2).is_some_and(|two| two.eq_ignore_ascii_case("es"))
    });
    ON.store(spanish, Ordering::Relaxed);
}

struct Pattern {
    /// The words around the values: one more than there are values.
    parts: Vec<&'static str>,
    spanish: &'static str,
}

struct Catalogue {
    exact: HashMap<&'static str, &'static str>,
    /// The most words first, so the closest one is taken.
    patterns: Vec<Pattern>,
}

fn lines() -> impl Iterator<Item = (&'static str, &'static str)> {
    SPANISH.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.trim_end().split_once(" = "))
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let (patterns, exact): (Vec<_>, Vec<_>) = lines().partition(|(english, _)| english.contains("{}"));
        let mut patterns: Vec<_> = patterns.into_iter()
            .map(|(english, spanish)| Pattern { parts: english.split("{}").collect(), spanish })
            .collect();
        patterns.sort_by_key(|p| std::cmp::Reverse(p.parts.iter().map(|s| s.len()).sum::<usize>()));
        Catalogue { exact: exact.into_iter().collect(), patterns }
    })
}

impl Pattern {
    fn values<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (first, others) = self.parts.split_first()?;
        let (last, middle) = others.split_last()?;
        let mut rest = text.strip_prefix(first)?.strip_suffix(last)?;
        let mut values = Vec::with_capacity(others.len());
        for part in middle {
            let (value, after) = rest.split_once(part)?;
            values.push(value);
            rest = after;
        }
        values.push(rest);
        values.iter().all(|v| !v.is_empty()).then_some(values)
    }

    fn fill(&self, values: &[&str]) -> String {
        let mut said = String::new();
        for (i, part) in self.spanish.split("{}").enumerate() {
            if i > 0 {
                said.push_str(&values.get(i - 1).map(|v| spanish(v).unwrap_or_else(|| (*v).into())).unwrap_or_default());
            }
            said.push_str(part);
        }
        said
    }
}

/// The Spanish of `text`; `None` where the catalogue has none.
pub fn spanish(text: &str) -> Option<String> {
    let known = catalogue();
    if let Some(&said) = known.exact.get(text) {
        return Some(said.into());
    }
    if !text.chars().any(char::is_alphabetic) {
        return Some(text.into());
    }
    if let Some(after) = text.strip_prefix(' ') {
        return Some(format!(" {}", spanish(after)?));
    }
    if let Some((pattern, values)) = known.patterns.iter().find_map(|p| Some((p, p.values(text)?))) {
        return Some(pattern.fill(&values));
    }
    // "Upscaling mode: Balanced", "CapsLock, Mouse4" and sentences put together.
    if let Some((label, value)) = text.split_once(": ")
        && let Some(label) = known.exact.get(label)
    {
        return Some(format!("{label}: {}", spanish(value).unwrap_or_else(|| value.into())));
    }
    if text.contains(", ") && text.split(", ").any(|part| known.exact.contains_key(part)) {
        let parts: Vec<_> = text.split(", ").map(|p| known.exact.get(p).copied().unwrap_or(p)).collect();
        return Some(parts.join(", "));
    }
    text.match_indices(". ").find_map(|(i, _)| {
        Some(format!("{} {}", spanish(&text[..=i])?, spanish(&text[i + 2..])?))
    })
}

/// `text` in the panels' language.
pub fn tr(text: &str) -> String {
    if ON.load(Ordering::Relaxed) { spanish(text).unwrap_or_else(|| text.into()) } else { text.into() }
}

/// [`tr`] for a fixed text.
pub fn word(text: &'static str) -> &'static str {
    if ON.load(Ordering::Relaxed) { catalogue().exact.get(text).copied().unwrap_or(text) } else { text }
}

fn turn(text: &mut String) {
    if let Some(said) = spanish(text) {
        *text = said;
    }
}

fn turn_limiter(limiter: &mut Limiter) {
    turn(&mut limiter.headline);
    limiter.figure.iter_mut().chain(&mut limiter.tip).for_each(turn);
}

fn turn_hints(hints: &mut [KeyHint]) {
    for hint in hints {
        hint.keys.iter_mut().for_each(turn);
        turn(&mut hint.action);
    }
}

fn turn_vram(vram: &mut Vram) {
    vram.pools.iter_mut().for_each(|pool| turn(&mut pool.name));
}

impl SettingsView {
    /// The view in the panels' language. Before it is laid out: longer words
    /// move what lies under the pointer.
    pub fn translated(self) -> Self {
        if ON.load(Ordering::Relaxed) { self.in_spanish() } else { self }
    }

    /// The view in Mexican Spanish, whatever the panels' language.
    pub fn in_spanish(mut self) -> Self {
        self.tabs.iter_mut().for_each(turn);
        self.limiter.iter_mut().for_each(turn_limiter);
        self.vram.iter_mut().for_each(turn_vram);
        for row in &mut self.rows {
            match row {
                Row::Heading { title, note, .. } => {
                    turn(title);
                    note.iter_mut().for_each(turn);
                }
                Row::Setting(setting) => {
                    turn(&mut setting.label);
                    setting.tag.iter_mut().for_each(|tag| turn(&mut tag.text));
                    match &mut setting.control {
                        Control::Stepper { value: text, .. } | Control::Slider { value: text, .. }
                        | Control::Key { text, .. } | Control::Button(text) | Control::Fixed(text) => turn(text),
                        Control::Switch(_) | Control::Pad { .. } => {}
                    }
                }
            }
        }
        turn(&mut self.info.title);
        self.info.notice.iter_mut().for_each(turn);
        turn(&mut self.info.about);
        for (label, value) in &mut self.info.facts {
            turn(label);
            turn(value);
        }
        self.status.iter_mut().for_each(|status| turn(&mut status.text));
        turn_hints(&mut self.hints);
        self
    }
}

impl Notice {
    /// The notice in the panels' language.
    pub fn translated(mut self) -> Self {
        if !ON.load(Ordering::Relaxed) {
            return self;
        }
        match &mut self {
            Self::Warning { headline, detail, keys, .. } => {
                turn(headline);
                turn(detail);
                turn_hints(keys);
            }
            Self::Limiter(limiter) => turn_limiter(limiter),
            Self::Progress { headline, detail, warning, .. } => {
                turn(headline);
                detail.iter_mut().chain(warning).for_each(turn);
            }
        }
        self
    }
}

impl PerfView {
    /// The view in the panels' language.
    pub fn translated(mut self) -> Self {
        if !ON.load(Ordering::Relaxed) {
            return self;
        }
        self.limiter.iter_mut().for_each(turn_limiter);
        if let Some(full) = &mut self.full {
            full.vram.iter_mut().for_each(turn_vram);
            if let Some(FrameWarp::Note { text, .. }) = &mut full.frame_warp {
                turn(text);
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_is_whole() {
        let mut seen = HashMap::new();
        for line in SPANISH.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (english, spanish) = line.split_once(" = ").unwrap_or_else(|| panic!("no translation: {line}"));
            assert!(!spanish.trim().is_empty() && !spanish.contains(" = "), "{line}");
            assert_eq!(english.matches("{}").count(), spanish.matches("{}").count(), "values differ: {line}");
            assert_eq!(seen.insert(english, spanish), None, "twice: {english}");
            for c in spanish.chars() {
                assert!(crate::text::has_glyph(c), "the fonts have no {c:?}: {line}");
            }
        }
        assert!(seen.len() > 800);
    }

    #[test]
    fn values_sentences_and_lists_are_put_in_spanish() {
        for (english, expected) in [
            ("Upscaling mode: Balanced", "Modo de reescalado: Equilibrado"),
            ("Upscaling mode: Balanced, from the next start", "Modo de reescalado: Equilibrado, desde el próximo inicio"),
            ("This run: Off", "En esta sesión: Desactivado"),
            ("CapsLock, Mouse4", "Bloq Mayús, Mouse4"),
            ("VRAM nearly full, 7.1 of 7.2 GB", "VRAM casi llena, 7.1 de 7.2 GB"),
            ("Auto (FSR)", "Automático (FSR)"),
            ("FSR needs an NVIDIA RTX GPU. To use frame generation now, pick FSR.",
             "FSR necesita una GPU NVIDIA RTX. Para usar la generación de fotogramas ahora, elige FSR."),
            ("Runs at 2x. FSR supports up to 2x.", "Funciona a 2x. FSR admite hasta 2x."),
            ("How strong the blur is. The environment variable LARP_X fixes this value.",
             "Qué tan fuerte es el desenfoque. La variable de entorno LARP_X fija este valor."),
            ("1920×1080", "1920\u{d7}1080"),
        ] {
            assert_eq!(spanish(english).as_deref(), Some(expected), "{english}");
        }
        assert_eq!(spanish("Something nobody wrote"), None);
    }
}
