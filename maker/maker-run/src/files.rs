//! Files on disk: the ones events name, and the ones the page reads.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use maker_state::Files;

/// Reads a file an event names, under one folder and nowhere else.
#[derive(Debug, Clone)]
pub struct DiskFiles {
    pub root: PathBuf,
}

/// A path as an event or a request gave it, made safe to join onto a folder:
/// relative, with no step up and no hidden name.
pub fn safe_relative(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) if !name.to_string_lossy().starts_with('.') => out.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

impl Files for DiskFiles {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let relative = safe_relative(path).ok_or(format!("{path}: not a path under the log"))?;
        fs::read(self.root.join(relative)).map_err(|error| format!("{path}: {error}"))
    }
}

/// Write beside the final name, make it readable by the web server, rename.
/// A reader never sees half a file.
pub fn write_public(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path.file_name().ok_or("no file name")?.to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let mut file = fs::File::create(&temporary).map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_data().map_err(failed)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o644)).map_err(failed)?;
    fs::rename(&temporary, path).map_err(failed)
}
