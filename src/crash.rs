//! Crashes and freezes of apps, read from the device's log as they happen.

use crate::i18n::tl;
use std::sync::Arc;
use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashKind {
    Crash,
    /// Android gave up waiting: "App isn't responding".
    Frozen,
    Native,
}

impl CrashKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Crash => tl("Crash"),
            Self::Frozen => tl("Not responding (ANR)"),
            Self::Native => tl("Native crash"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Crash {
    pub at: OffsetDateTime,
    /// Key and name of the device.
    pub source: Arc<str>,
    pub device: Arc<str>,
    pub app: String,
    pub kind: CrashKind,
    /// The exception and its message.
    pub title: String,
    pub text: String,
}

impl Crash {
    /// First line of the stack that belongs to the app itself rather than to a library.
    pub fn place(&self) -> Option<&str> {
        // com.example.shop.dev and com.example.shop share their code.
        let own: String = self.app.split([':', '.']).take(2).collect::<Vec<_>>().join(".");
        let mut frames = self.text.lines().filter_map(|l| l.trim().strip_prefix("at "));
        if own.len() < 4 { None } else { frames.find(|l| l.starts_with(&own)) }
    }
}

/// What one crash looks like before it is known whose it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub app: String,
    pub kind: CrashKind,
    pub title: String,
    pub text: String,
}

#[derive(Default)]
pub struct Reader {
    open: Option<(String, CrashKind, Vec<String>)>,
}

const MAX_LINES: usize = 400;

impl Reader {
    /// Takes a line of `logcat -v epoch` and returns the crash that ended with it.
    pub fn line(&mut self, line: &str) -> Option<Found> {
        // 1735550000.123  4321  4321 E AndroidRuntime: FATAL EXCEPTION: main
        let mut rest = line.trim_start();
        let mut word = || {
            let (w, r) = rest.split_once(char::is_whitespace)?;
            rest = r.trim_start();
            Some(w)
        };
        let (_, pid, _, _) = (word()?, word()?.to_owned(), word()?, word()?);
        let (tag, text) = rest.split_once(':')?;
        let (tag, text) = (tag.trim(), text.strip_prefix(' ').unwrap_or(text));
        let kind = match tag {
            "AndroidRuntime" if text.starts_with("FATAL EXCEPTION") => Some(CrashKind::Crash),
            "ActivityManager" if text.starts_with("ANR in ") => Some(CrashKind::Frozen),
            "DEBUG" if text.starts_with("*** ***") => Some(CrashKind::Native),
            _ => None,
        };
        let id = format!("{tag} {pid}");
        if let Some(kind) = kind {
            let done = self.finish();
            self.open = Some((id, kind, vec![text.to_owned()]));
            return done;
        }
        if let Some((open, kind, lines)) = &mut self.open
            && *open == id
            && lines.len() < MAX_LINES
        {
            if *kind == CrashKind::Frozen && text.starts_with("CPU usage") {
                // The load of every process follows. Nothing matches from here on.
                open.clear();
            } else {
                lines.push(text.to_owned());
            }
        }
        None
    }

    /// The crash read so far, once nothing more is coming.
    pub fn finish(&mut self) -> Option<Found> {
        let (_, kind, lines) = self.open.take()?;
        let after = |prefix: &str| lines.iter().find_map(|l| l.trim().strip_prefix(prefix)).map(str::trim);
        let (app, title) = match kind {
            CrashKind::Crash => {
                let app = after("Process: ").and_then(|l| l.split(',').next()).unwrap_or("");
                let first = lines.iter().skip(1).find(|l| !l.starts_with("Process: ") && !l.trim().is_empty());
                (app, first.map_or(tl("Unknown exception"), String::as_str))
            }
            CrashKind::Frozen => {
                let app = after("ANR in ").and_then(|l| l.split([' ', '(']).next()).unwrap_or("");
                (app, after("Reason: ").unwrap_or(tl("The app stopped responding")))
            }
            CrashKind::Native => {
                let app = lines.iter().find_map(|l| l.split_once(">>> ")?.1.split(" <<<").next()).unwrap_or("");
                (app, lines.iter().find(|l| l.starts_with("signal ")).map_or(tl("Native crash"), String::as_str))
            }
        };
        (!app.is_empty()).then(|| Found { app: app.to_owned(), kind, title: title.trim().to_owned(), text: lines.join("\n") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "--------- beginning of crash
      1735550000.123  4321  4350 E AndroidRuntime: FATAL EXCEPTION: DefaultDispatcher-worker-1
      1735550000.123  4321  4350 E AndroidRuntime: Process: com.example.shop.dev, PID: 4321
      1735550000.123  4321  4350 E AndroidRuntime: java.lang.NullPointerException: price was null: x
      1735550000.123  4321  4350 E AndroidRuntime: \tat kotlin.Result.getOrThrow(Result.kt:1)
      1735550000.123  4321  4350 E AndroidRuntime: \tat com.example.shop.ui.PriceMapper.map(PriceMapper.kt:42)
      1735550001.500   700   720 E ActivityManager: ANR in com.example.shop (com.example.shop/.MainActivity)
      1735550001.500   700   720 E ActivityManager: PID: 4400
      1735550001.500   700   720 E ActivityManager: Reason: Input dispatching timed out
      1735550001.500   700   720 E ActivityManager: CPU usage from 0ms to 5000ms
      1735550001.500   700   720 E ActivityManager:   99% 4400/com.example.shop
      1735550002.000  4500  4500 F DEBUG   : *** *** *** *** ***
      1735550002.000  4500  4500 F DEBUG   : pid: 1, tid: 1, name: main  >>> vn.maps <<<
      1735550002.000  4500  4500 F DEBUG   : signal 11 (SIGSEGV), code 1";

    #[test]
    fn reads_crashes_from_the_log() {
        let mut r = Reader::default();
        let mut found: Vec<Found> = LOG.lines().filter_map(|l| r.line(l)).collect();
        found.extend(r.finish());
        assert_eq!(r.finish(), None);
        let short: Vec<_> = found.iter().map(|f| (f.app.as_str(), f.kind, f.title.as_str())).collect();
        assert_eq!(short, [
            ("com.example.shop.dev", CrashKind::Crash, "java.lang.NullPointerException: price was null: x"),
            ("com.example.shop", CrashKind::Frozen, "Input dispatching timed out"),
            ("vn.maps", CrashKind::Native, "signal 11 (SIGSEGV), code 1"),
        ]);
        assert!(!found[1].text.contains("CPU") && !found[1].text.contains("99%"));
        let f = &found[0];
        let c = Crash { at: OffsetDateTime::UNIX_EPOCH, source: "a".into(), device: "a".into(), app: f.app.clone(), kind: f.kind, title: f.title.clone(), text: f.text.clone() };
        assert_eq!(c.place(), Some("com.example.shop.ui.PriceMapper.map(PriceMapper.kt:42)"));
    }
}
