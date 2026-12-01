//! The inbox: events the Python side wrote, relayed into the maker's log.
//!
//! The model stays in Python. Its pricing step writes a `price.file` event for
//! each price file with `wat/events.py`, into a log of its own, one file per
//! day (`python -m wat publish --log`). A log has one writer, so the maker
//! does not append to that one: it reads it, with the same reader that checks
//! its own log, and writes each event it has not yet seen into its own log as
//! an incoming event. The feed's events (`forecast.run`, `obs.hour`,
//! `record.day`) come the same way.
//!
//! How far it has read is kept in a small cursor file beside the maker's log.

use std::fs;
use std::path::{Path, PathBuf};

use maker_log::{Event, log_files, read_log};

use crate::files::write_public;

/// The event types the inbox carries: what the world tells the maker.
pub const RELAYED: [&str; 4] = ["price.file", "forecast.run", "obs.hour", "record.day"];

/// A place in the inbox: a log file's name and how many of its events are done.
pub type Place = (String, u64);

#[derive(Debug)]
pub struct Inbox {
    folder: PathBuf,
    cursor_path: PathBuf,
    /// The file last read from and how many of its events have been relayed.
    cursor: Option<Place>,
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl Inbox {
    /// `folder` is the Python side's log folder. `cursor_path` is where this
    /// keeps its place.
    pub fn open(folder: &Path, cursor_path: &Path) -> Result<Self, String> {
        let cursor = match fs::read_to_string(cursor_path) {
            Ok(text) => {
                let (name, count) = text
                    .trim()
                    .rsplit_once(' ')
                    .ok_or("the cursor is damaged")?;
                let count = count
                    .parse()
                    .map_err(|_| "the cursor is damaged".to_string())?;
                Some((name.to_string(), count))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{}: {error}", cursor_path.display())),
        };
        Ok(Inbox {
            folder: folder.to_path_buf(),
            cursor_path: cursor_path.to_path_buf(),
            cursor,
        })
    }

    /// Every event not yet relayed, oldest first, each with the place to
    /// record once it is safely in the maker's log.
    pub fn unread(&self) -> Result<Vec<(Event, Place)>, String> {
        if !self.folder.is_dir() {
            return Ok(Vec::new()); // the pricing step has not run yet
        }
        let mut out = Vec::new();
        for path in log_files(&self.folder).map_err(|e| e.to_string())? {
            let name = name_of(&path);
            let skip = match &self.cursor {
                Some((at, _)) if name < *at => continue,
                Some((at, count)) if name == *at => *count,
                _ => 0,
            };
            // A torn last line is left for the next look. A broken line stops the
            // inbox here: what follows it is not to be trusted.
            let events = read_log(&path).map_err(|e| e.to_string())?;
            for event in events.into_iter().skip(skip as usize) {
                let place = (name.clone(), event.seq + 1);
                out.push((event, place));
            }
        }
        Ok(out)
    }

    /// Record that everything up to `place` is in the maker's log.
    pub fn advance(&mut self, place: Place) -> Result<(), String> {
        write_public(
            &self.cursor_path,
            format!("{} {}\n", place.0, place.1).as_bytes(),
        )?;
        self.cursor = Some(place);
        Ok(())
    }
}
