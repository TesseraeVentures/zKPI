//! Reading the keys Ben made. Nothing here makes a key, prints one, or writes one anywhere.
//!
//! A signing key is a file as `solana-keygen` writes it: a JSON list of 64 numbers. The venue's
//! seed is 32 random bytes in hex. Both must be readable by their owner alone, and a file that
//! anyone else on the machine can read is refused.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use solana_keypair::Keypair;
use spr_keypair::{ShieldedKeypair, SigningKey};

/// Whether `path` is a credential systemd handed this service: a private copy that only this
/// unit can read, in the folder `CREDENTIALS_DIRECTORY` names. Its mode bits are systemd's own
/// affair, and can show a group bit where the copy is guarded by an access list.
fn is_credential(path: &Path, credentials: Option<&Path>) -> bool {
    match (path.parent(), credentials) {
        (Some(folder), Some(credentials)) => folder == credentials && !credentials.as_os_str().is_empty(),
        _ => false,
    }
}

/// The file's contents, if only its owner can read it.
fn private(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path).with_context(|| format!("{}", path.display()))?;
    if !metadata.is_file() {
        bail!("{} is not a file", path.display());
    }
    let credentials = std::env::var_os("CREDENTIALS_DIRECTORY").map(std::path::PathBuf::from);
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 && !is_credential(path, credentials.as_deref()) {
        bail!(
            "{} can be read by others on this machine (mode {mode:03o}): run `chmod 600` on it",
            path.display()
        );
    }
    std::fs::read(path).with_context(|| format!("{}", path.display()))
}

/// A signing key from a `solana-keygen` file. The error never repeats the file's contents.
pub fn signing_key(path: &Path) -> Result<Keypair> {
    let bytes = private(path)?;
    let numbers: Vec<u8> = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow!("{} is not a key file: a JSON list of 64 numbers", path.display()))?;
    if numbers.len() != 64 {
        bail!("{} is not a key file: a JSON list of 64 numbers", path.display());
    }
    Keypair::try_from(numbers.as_slice())
        .map_err(|_| anyhow!("{} is not a key file: its two halves do not match", path.display()))
}

/// The venue's own seed: 64 hex characters, with or without a line end.
pub fn seed(path: &Path) -> Result<[u8; 32]> {
    let bytes = private(path)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| anyhow!("{} is not a seed: 64 hex characters", path.display()))?
        .trim();
    hex::decode(text)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| anyhow!("{} is not a seed: 64 hex characters", path.display()))
}

/// What the venue's seed gives.
pub struct VenueKeys {
    /// The venue's keys in the pool: position notes and settlement notes are encrypted to its
    /// viewing key.
    pub pool: ShieldedKeypair,
    /// The key the venue marks its quotes with.
    pub quotes: [u8; 32],
    seed: [u8; 32],
}

fn derived(seed: &[u8; 32], purpose: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"whether-perps-ring venue 1 ");
    hasher.update(purpose.as_bytes());
    hasher.update(seed);
    hasher.finalize().into()
}

impl VenueKeys {
    pub fn from_seed(seed: [u8; 32]) -> Result<Self> {
        let pool = ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(&derived(&seed, "pool keys")))
            .map_err(|error| anyhow!("the venue's seed gives no pool keys: {error:?}"))?;
        Ok(VenueKeys {
            pool,
            quotes: derived(&seed, "quote marks"),
            seed,
        })
    }

    /// The blinding of the `index`th note made for `purpose`, such as a faucet grant: a field
    /// element, the same every time, so a lost record can be made again.
    pub fn blinding(&self, purpose: &str, index: u64) -> [u8; 32] {
        let mut blinding = derived(&self.seed, &format!("{purpose} {index}"));
        blinding[0] = 0;
        blinding
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use solana_signer::Signer;

    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("whether-venue-keys-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn write(path: &Path, bytes: &[u8], mode: u32) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_key_file_is_read_only_if_its_owner_alone_can() {
        let folder = folder("signing");
        // A throwaway key for this test alone, as solana-keygen would write it.
        let throwaway = Keypair::new();
        let file = serde_json::to_vec(&throwaway.to_bytes().to_vec()).unwrap();
        let path = folder.join("key.json");
        write(&path, &file, 0o600);
        assert_eq!(signing_key(&path).unwrap().pubkey(), throwaway.pubkey());

        for mode in [0o640, 0o604, 0o644, 0o660] {
            write(&path, &file, mode);
            let error = signing_key(&path).unwrap_err().to_string();
            assert!(error.contains("chmod 600"), "{mode:o}: {error}");
        }
        assert!(signing_key(&folder.join("missing.json")).is_err());
        assert!(signing_key(&folder).is_err());
    }

    #[test]
    fn a_credential_systemd_handed_over_is_taken_as_private() {
        let credentials = Path::new("/run/credentials/whether-weather-devnet-link.service");
        assert!(is_credential(&credentials.join("house"), Some(credentials)));
        // not a file somewhere else, not one in a folder below it, and not with no folder named
        assert!(!is_credential(
            Path::new("/etc/whether-weather/devnet/house.json"),
            Some(credentials)
        ));
        assert!(!is_credential(&credentials.join("inner/house"), Some(credentials)));
        assert!(!is_credential(&credentials.join("house"), None));
        assert!(!is_credential(Path::new("house"), Some(Path::new(""))));
    }

    #[test]
    fn a_file_that_is_not_a_key_is_refused_without_repeating_it() {
        let folder = folder("not-a-key");
        let path = folder.join("key.json");
        let throwaway = Keypair::new().to_bytes();
        let mut mismatched = throwaway.to_vec();
        mismatched[40] ^= 0xff;
        let cases: Vec<Vec<u8>> = vec![
            b"not json".to_vec(),
            b"[1, 2, 3]".to_vec(),
            serde_json::to_vec(&vec![7u8; 63]).unwrap(),
            serde_json::to_vec(&mismatched).unwrap(),
        ];
        for bytes in cases {
            write(&path, &bytes, 0o600);
            let error = format!("{:#}", signing_key(&path).unwrap_err());
            assert!(error.contains("is not a key file"), "{error}");
            assert!(!error.contains("7, 7") && !error.contains("not json"), "{error}");
        }
    }

    #[test]
    fn the_venues_seed_gives_the_same_keys_every_time_and_a_purpose_each() {
        let folder = folder("seed");
        let path = folder.join("venue.seed");
        write(&path, format!("{}\n", hex::encode([5u8; 32])).as_bytes(), 0o600);
        let seed_bytes = seed(&path).unwrap();
        assert_eq!(seed_bytes, [5u8; 32]);
        write(&path, b"too short", 0o600);
        assert!(seed(&path).is_err());
        write(&path, hex::encode([5u8; 32]).as_bytes(), 0o644);
        assert!(seed(&path).unwrap_err().to_string().contains("chmod 600"));

        let keys = VenueKeys::from_seed(seed_bytes).unwrap();
        let again = VenueKeys::from_seed(seed_bytes).unwrap();
        assert_eq!(
            keys.pool.viewing_pubkey().as_bytes(),
            again.pool.viewing_pubkey().as_bytes()
        );
        assert_eq!(keys.quotes, again.quotes);
        assert_ne!(keys.quotes, seed_bytes);
        let other = VenueKeys::from_seed([6u8; 32]).unwrap();
        assert_ne!(
            keys.pool.viewing_pubkey().as_bytes(),
            other.pool.viewing_pubkey().as_bytes()
        );

        assert_eq!(keys.blinding("faucet", 3), again.blinding("faucet", 3));
        assert_ne!(keys.blinding("faucet", 3), keys.blinding("faucet", 4));
        assert_ne!(keys.blinding("faucet", 3), keys.blinding("settlement", 3));
        assert_eq!(keys.blinding("faucet", 0)[0], 0);
    }
}
