//! The runtime's log: one JSON object per line, with the time since start,
//! who spoke and how loudly. The last lines are also kept in memory so a
//! report can quote them without reading the file back.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn from_abi(level: u32) -> Self {
        match level {
            0 => Self::Debug,
            1 => Self::Info,
            2 => Self::Warn,
            _ => Self::Error,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub ms: f64,
    pub level: Level,
    /// `engine`, `loader`, `gfx`, `audio`… or `guest` for the program itself.
    pub source: String,
    pub message: String,
}

struct Inner {
    file: Option<BufWriter<File>>,
    recent: VecDeque<Record>,
    counts: [u64; 4],
    echo: Option<Level>,
}

pub struct Log {
    started: Instant,
    inner: Mutex<Inner>,
}

const RECENT: usize = 256;
const MAX_MESSAGE: usize = 4096;

impl Log {
    /// A log that writes to `file` when given, and echoes records at or above
    /// `echo` to standard error.
    pub fn new(file: Option<&Path>, echo: Option<Level>) -> std::io::Result<Self> {
        let file = match file {
            Some(path) => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                Some(BufWriter::new(File::create(path)?))
            }
            None => None,
        };
        Ok(Self { started: Instant::now(), inner: Mutex::new(Inner { file, recent: VecDeque::new(), counts: [0; 4], echo }) })
    }

    pub fn write(&self, level: Level, source: &str, message: &str) {
        let mut message: String = message.chars().filter(|c| !c.is_control() || *c == '\t').collect();
        if message.len() > MAX_MESSAGE {
            let mut cut = MAX_MESSAGE;
            while !message.is_char_boundary(cut) {
                cut -= 1;
            }
            message.truncate(cut);
            message.push('…');
        }
        let record = Record { ms: self.started.elapsed().as_secs_f64() * 1e3, level, source: source.to_owned(), message };
        // A poisoned lock still holds a usable log.
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.counts[level as usize] += 1;
        if inner.echo.is_some_and(|least| level >= least) {
            eprintln!("[{:>9.3} ms] {:5} {}: {}", record.ms, format!("{level:?}").to_lowercase(), record.source, record.message);
        }
        if let Some(file) = inner.file.as_mut() {
            if let Ok(line) = serde_json::to_string(&record) {
                let _ = writeln!(file, "{line}");
            }
            if level >= Level::Warn {
                let _ = file.flush();
            }
        }
        if inner.recent.len() == RECENT {
            inner.recent.pop_front();
        }
        inner.recent.push_back(record);
    }

    pub fn debug(&self, source: &str, message: &str) {
        self.write(Level::Debug, source, message);
    }
    pub fn info(&self, source: &str, message: &str) {
        self.write(Level::Info, source, message);
    }
    pub fn warn(&self, source: &str, message: &str) {
        self.write(Level::Warn, source, message);
    }
    pub fn error(&self, source: &str, message: &str) {
        self.write(Level::Error, source, message);
    }

    /// Records by level: debug, info, warn, error.
    pub fn counts(&self) -> [u64; 4] {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).counts
    }

    pub fn recent(&self, least: Level, source: Option<&str>) -> Vec<Record> {
        let inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.recent.iter().filter(|r| r.level >= least && source.is_none_or(|s| r.source == s)).cloned().collect()
    }

    pub fn flush(&self) {
        if let Some(file) = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).file.as_mut() {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_one_json_line_each_and_control_characters_are_dropped() {
        let path = std::env::temp_dir().join(format!("orion-log-test-{}.jsonl", std::process::id()));
        let log = Log::new(Some(&path), None).unwrap();
        log.info("guest", "line one\nforged: {\"level\":\"error\"}");
        log.error("engine", &"x".repeat(MAX_MESSAGE + 50));
        log.flush();
        let text = std::fs::read_to_string(&path).unwrap();
        let records: Vec<Record> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].message, "line oneforged: {\"level\":\"error\"}");
        assert!(records[1].message.ends_with('…') && records[1].message.len() <= MAX_MESSAGE + 4);
        assert_eq!(log.counts(), [0, 1, 0, 1]);
        assert_eq!(log.recent(Level::Error, None).len(), 1);
        assert_eq!(log.recent(Level::Debug, Some("guest")).len(), 1);
        std::fs::remove_file(path).unwrap();
    }
}
