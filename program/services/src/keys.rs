//! The one key a service signs with, read from a file its operator names.
//!
//! The file is a Solana keypair as `solana-keygen` writes one: a JSON list of 64 numbers. It
//! is made by whoever runs the service and is never made here. Nothing of it is printed: an
//! error names the file and never what is in it.

use std::path::{Path, PathBuf};

use solana_keypair::Keypair;

use crate::Res;

/// A keypair from the bytes of a keypair file.
pub fn parse(bytes: &[u8], named: &str) -> Res<Keypair> {
    let damaged = || format!("{named}: not a keypair file");
    let numbers: Vec<u8> = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if numbers.len() != 64 {
        return Err(damaged());
    }
    Keypair::try_from(numbers.as_slice()).map_err(|_| damaged())
}

/// The variable systemd names a unit's credentials folder in (`LoadCredential=`).
pub const CREDENTIALS_VARIABLE: &str = "CREDENTIALS_DIRECTORY";

/// The keypair in `path`. On Unix the file must be its owner's alone to read: a key anyone
/// on the machine can read is refused. A credential systemd handed this process is taken as
/// it is (see [`load_as`]).
pub fn load(path: &Path) -> Res<Keypair> {
    let credentials = std::env::var_os(CREDENTIALS_VARIABLE).map(PathBuf::from);
    load_as(path, credentials.as_deref())
}

/// Whether `path` is a file directly inside `credentials`, links followed.
fn handed_over(path: &Path, credentials: Option<&Path>) -> bool {
    let (Some(folder), Ok(file)) = (credentials, path.canonicalize()) else {
        return false;
    };
    match (folder.canonicalize(), file.parent()) {
        (Ok(folder), Some(parent)) => folder == parent,
        _ => false,
    }
}

/// [`load`], with the credentials folder given. systemd makes that folder the unit's alone
/// and gives the unit's user its files through an access list, whose mask shows in the
/// group's mode bits. So a file inside it is not judged by its mode, and every other file is.
pub fn load_as(path: &Path, credentials: Option<&Path>) -> Res<Keypair> {
    let named = path.display().to_string();
    #[cfg(unix)]
    if !handed_over(path, credentials) {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|error| format!("{named}: {error}"))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "{named}: others on this machine can read this key (mode {:o}). Make it its \
                 owner's alone: chmod 600",
                mode & 0o777
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = credentials;
    let bytes = std::fs::read(path).map_err(|error| format!("{named}: {error}"))?;
    parse(&bytes, &named)
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_signer::Signer;

    #[test]
    fn a_keypair_file_is_read_and_a_damaged_one_says_nothing_of_itself() {
        // a key made for this test and for nothing else
        let made = Keypair::new();
        let text = serde_json::to_vec(&made.to_bytes().to_vec()).unwrap();
        assert_eq!(parse(&text, "test").unwrap().pubkey(), made.pubkey());
        for bad in [&b"[1,2,3]"[..], b"not json", b"[]", &text[..text.len() - 2]] {
            let error = parse(bad, "house.json").unwrap_err();
            assert_eq!(error, "house.json: not a keypair file");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_key_others_can_read_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("perps-keys-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("throwaway.json");
        let made = Keypair::new();
        std::fs::write(
            &path,
            serde_json::to_vec(&made.to_bytes().to_vec()).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let refused = load(&path).unwrap_err();
        assert!(refused.contains("chmod 600"), "{refused}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(load(&path).unwrap().pubkey(), made.pubkey());
        assert!(load(&folder.join("absent.json")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_credential_systemd_handed_over_is_taken_whatever_its_mode_shows() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("perps-creds-{}", std::process::id()));
        let (handed, beside) = (folder.join("credentials"), folder.join("beside"));
        std::fs::create_dir_all(&handed).unwrap();
        std::fs::create_dir_all(&beside).unwrap();
        let made = Keypair::new();
        let text = serde_json::to_vec(&made.to_bytes().to_vec()).unwrap();
        // as systemd leaves one: read-only, with the access list's mask in the group's bits
        for (dir, name) in [(&handed, "house"), (&beside, "house"), (&handed, "deep")] {
            let path = if name == "deep" {
                std::fs::create_dir_all(dir.join("inner")).unwrap();
                dir.join("inner").join(name)
            } else {
                dir.join(name)
            };
            std::fs::write(&path, &text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o440)).unwrap();
        }
        let credential = handed.join("house");
        assert_eq!(
            load_as(&credential, Some(&handed)).unwrap().pubkey(),
            made.pubkey()
        );
        // reached through a link, it is still the credential
        let link = beside.join("link");
        std::os::unix::fs::symlink(&credential, &link).unwrap();
        assert!(load_as(&link, Some(&handed)).is_ok());
        // the same file is refused with no credentials folder, a file beside the folder is
        // refused, and so is one deeper inside it
        for (path, credentials) in [
            (credential.clone(), None),
            (beside.join("house"), Some(handed.as_path())),
            (handed.join("inner").join("deep"), Some(handed.as_path())),
            (credential.clone(), Some(beside.as_path())),
        ] {
            let refused = load_as(&path, credentials).unwrap_err();
            assert!(refused.contains("chmod 600"), "{refused}");
        }
        assert!(load_as(&handed.join("absent"), Some(&handed)).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
