//! What Tapline itself did, for finding out why something went wrong on another computer.
//! Requests are never written here.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX: u64 = 1024 * 1024;

fn file(dir: &Path) -> PathBuf {
    dir.join("logs").join("tapline.log")
}

/// Writes to a file and to the terminal. The file starts again when it gets large, and the one before is kept.
struct Both {
    path: PathBuf,
    file: Option<File>,
    size: u64,
}

impl Both {
    fn open(dir: &Path) -> Self {
        let path = file(dir);
        let _ = std::fs::create_dir_all(dir.join("logs"));
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
        let size = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        Self { path, file, size }
    }
}

impl Write for Both {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(data);
        if self.size > MAX {
            self.file = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
            self.file = File::create(&self.path).ok();
            self.size = 0;
        }
        if let Some(f) = &mut self.file {
            let _ = f.write_all(data);
            self.size += data.len() as u64;
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
    }
}

pub fn init(dir: &Path) {
    let start = Instant::now();
    let env = env_logger::Env::default().default_filter_or("warn,tapline=info");
    let _ = env_logger::Builder::from_env(env)
        .target(env_logger::Target::Pipe(Box::new(Both::open(dir))))
        .format(move |out, r| {
            let now = time::OffsetDateTime::now_utc();
            let at = now.replace_nanosecond(0).unwrap_or(now).format(&time::format_description::well_known::Rfc3339).unwrap_or_default();
            writeln!(out, "{at} {:>8.1}s {:5} {}", start.elapsed().as_secs_f32(), r.level(), r.args())
        })
        .try_init();
    log::info!("Tapline {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("{info}\n{}", std::backtrace::Backtrace::force_capture());
        before(info);
    }));
}

/// The end of the log, oldest line first.
pub fn read(dir: &Path) -> String {
    let path = file(dir);
    let mut out = std::fs::read_to_string(path.with_extension("old.log")).unwrap_or_default();
    out += &std::fs::read_to_string(path).unwrap_or_default();
    let from = out.len().saturating_sub(300_000);
    out.split_off(out.ceil_char_boundary(from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_again_when_it_gets_large_and_keeps_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = Both::open(dir.path());
        log.write_all(b"first\n").unwrap();
        log.size = MAX + 1;
        log.write_all("second é\n".as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(file(dir.path())).unwrap(), "second é\n");
        assert_eq!(read(dir.path()), "first\nsecond é\n");
        // The next start adds to the same file.
        Both::open(dir.path()).write_all(b"third\n").unwrap();
        assert!(read(dir.path()).ends_with("second é\nthird\n"));
    }
}
