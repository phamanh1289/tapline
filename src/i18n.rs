//! The words on the screen, in English or Vietnamese.
//!
//! The English text is the key: `tl("Clear")` returns it in the chosen language, and
//! `tr!("{} requests", n)` fills in values. A test finds texts without a translation.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

mod vi;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    #[default]
    En,
    Vi,
}

impl Lang {
    pub const ALL: [(Self, &'static str); 2] = [(Self::En, "English"), (Self::Vi, "Tiếng Việt")];
}

static VIETNAMESE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static ENGLISH_ONLY: Cell<bool> = const { Cell::new(false) };
}

pub fn set(lang: Lang) {
    VIETNAMESE.store(lang == Lang::Vi, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if VIETNAMESE.load(Ordering::Relaxed) && !ENGLISH_ONLY.get() { Lang::Vi } else { Lang::En }
}

/// Runs `f` in English whatever the setting, for programs that read the result.
pub async fn in_english<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    std::future::poll_fn(|cx| {
        let before = ENGLISH_ONLY.replace(true);
        let out = f.as_mut().poll(cx);
        ENGLISH_ONLY.set(before);
        out
    })
    .await
}

fn table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    TABLE.get_or_init(|| vi::TEXTS.iter().copied().collect())
}

/// For the few stored texts that the code itself compares, such as "Cancelled".
pub fn shown(text: &str) -> &str {
    if lang() == Lang::Vi { table().get(text).copied().unwrap_or(text) } else { text }
}

pub fn tl(text: &'static str) -> &'static str {
    match lang() {
        Lang::En => text,
        Lang::Vi => table().get(text).copied().unwrap_or(text),
    }
}

/// The Vietnamese text for the name of a button. Buttons with an icon are stored as "{}  Name".
fn named(name: &str) -> Option<&'static str> {
    let table = table();
    table.get(name).copied().or_else(|| table.get(format!("{{}}  {name}").as_str())?.strip_prefix("{}  "))
}

/// The name of a button as it is on screen.
pub fn name(english: &str) -> &str {
    if lang() == Lang::Vi { named(english).unwrap_or(english) } else { english }
}

#[cfg(test)]
pub fn is_name(english: &str) -> bool {
    named(english).is_some()
}

/// "en-US" or "vi", for web pages.
pub fn code() -> &'static str {
    if lang() == Lang::Vi { "vi" } else { "en" }
}

/// Marks a text in a constant. It is translated where it is shown, with `tl` or `labels`.
pub const fn tk(text: &'static str) -> &'static str {
    text
}

/// The choices of a list in the chosen language.
pub fn labels<T: Copy>(all: &[(T, &'static str)]) -> Vec<(T, &'static str)> {
    all.iter().map(|(v, text)| (*v, tl(text))).collect()
}

/// "1 request", "3 requests". Vietnamese has no plural form.
pub fn count(n: usize, word: &'static str) -> String {
    match lang() {
        Lang::En if n != 1 => format!("{n} {word}{}", if word.ends_with('h') { "es" } else { "s" }),
        _ => format!("{n} {}", tl(word)),
    }
}

/// "2 of 5" for a position in a list.
pub fn of(n: impl Display, all: impl Display) -> String {
    match lang() {
        Lang::En => format!("{n} of {all}"),
        Lang::Vi => format!("{n}/{all}"),
    }
}

/// Lower case without Vietnamese marks, so that "cai dat" finds "Cài đặt".
pub fn plain(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(|c| match c {
        'à'..='å' | 'ă' | 'ạ'..='ặ' => 'a',
        'è'..='ë' | 'ẹ'..='ệ' => 'e',
        'ì'..='ï' | 'ĩ' | 'ỉ' | 'ị' => 'i',
        'ò'..='ö' | 'ơ' | 'ọ'..='ợ' => 'o',
        'ù'..='ü' | 'ũ' | 'ư' | 'ụ'..='ự' => 'u',
        'ý' | 'ỳ'..='ỹ' => 'y',
        'đ' => 'd',
        c => c,
    }).collect()
}

/// Puts values into `{}` in order, or into `{0}`, `{1}` where a language needs another order.
pub fn fill(text: &'static str, values: &[&dyn Display]) -> String {
    use std::fmt::Write;
    let mut rest = tl(text);
    let (mut out, mut next) = (String::with_capacity(rest.len() + 16), 0);
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        let Some(end) = tail.find('}').filter(|_| tail.starts_with('{')) else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
            continue;
        };
        let at = tail[1..end].parse().unwrap_or_else(|_| {
            next += 1;
            next - 1
        });
        if let Some(v) = values.get(at) {
            let _ = write!(out, "{v}");
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// `format!` in the chosen language.
macro_rules! tr {
    ($text:literal $(, $value:expr)* $(,)?) => {
        $crate::i18n::fill($text, &[$(&$value as &dyn std::fmt::Display),*])
    };
}
pub(crate) use tr;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sources(dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|x| x == "rs") && !path.ends_with("i18n.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                out.push(text.split("#[cfg(test)]").next().unwrap().to_owned());
            }
        }
    }

    /// The string literal at the start of `s`, unescaped as Rust reads it.
    fn literal(s: &str) -> Option<String> {
        let mut chars = s.trim_start().strip_prefix('"')?.chars().peekable();
        let mut out = String::new();
        loop {
            match chars.next()? {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    '\n' => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
    }

    fn holes(s: &str) -> usize {
        let s = s.replace("{{", "").replace("}}", "");
        s.matches('{').count()
    }

    #[test]
    fn every_text_has_a_vietnamese_translation() {
        let mut files = vec![];
        sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut used = std::collections::BTreeSet::new();
        for f in &files {
            for start in ["tl(", "tk(", "tr!("] {
                for (i, _) in f.match_indices(start) {
                    if !f[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                        used.extend(literal(&f[i + start.len()..]));
                    }
                }
            }
            for (i, _) in f.match_indices("count(") {
                let call = f[i..].lines().next().unwrap();
                if let Some((_, word)) = call.split_once(", \"") && !f[..i].ends_with('.') {
                    used.extend(literal(&format!("\"{word}")));
                }
            }
        }
        assert!(used.len() > 500, "only {} texts found", used.len());
        let missing: Vec<_> = used.iter().filter(|u| !table().contains_key(u.as_str())).collect();
        if let Ok(path) = std::env::var("TAPLINE_MISSING") {
            std::fs::write(path, serde_json::to_string_pretty(&missing).unwrap()).unwrap();
        }
        assert!(missing.is_empty(), "no translation for {missing:#?}");
        let old: Vec<_> = table().keys().filter(|k| !used.contains(**k)).collect();
        assert!(old.is_empty(), "not used any more: {old:#?}");
        assert_eq!(vi::TEXTS.len(), table().len(), "a text is translated twice");
        for (en, vi) in vi::TEXTS {
            assert_eq!(holes(en), holes(vi), "{en}");
        }
    }

    #[test]
    fn values_go_where_the_language_wants_them() {
        assert_eq!(fill("{1} of {0}: {{x}}", &[&2, &"a"]), "a of 2: {x}");
        assert_eq!(tr!("{} and {}", 1, "b"), "1 and b");
        assert_eq!(plain("Cài đặt, ĐƯỜNG dẫn, Mỹ, kiểu"), "cai dat, duong dan, my, kieu");
        assert_eq!((count(1, "request"), count(2, "crash")), ("1 request".into(), "2 crashes".into()));
    }
}
