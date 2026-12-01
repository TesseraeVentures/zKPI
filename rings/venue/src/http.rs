//! The ring service over HTTP: what a request asks for, what it is answered with, and the
//! wallet's own files. The calls themselves are in [`crate::accounts::http`].

use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

/// A request the venue turns down, as the page is told: a status, a code it can act on, and a
/// message it can show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Refusal {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Refusal::new(400, "bad_request", message)
    }

    pub fn json(&self) -> Value {
        json!({"error": self.code, "message": self.message})
    }
}

/// An answer: a status and a JSON body.
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl From<Refusal> for Reply {
    fn from(refusal: Refusal) -> Self {
        Reply {
            status: refusal.status,
            body: refusal.json(),
        }
    }
}

/// The most a request's body may be: a trade's request is a few kilobytes.
pub const MAX_BODY: usize = 256 * 1024;

/// What a request asks for, once the prefix is off and the query is apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub query: Vec<(String, String)>,
}

fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = text.get(at + 1..at + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 3;
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

impl Target {
    /// A request's target under `prefix`: none if it is not under it, or does not parse.
    pub fn parse(target: &str, prefix: &str) -> Option<Self> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let path = path.strip_prefix(prefix)?;
        if !path.starts_with('/') {
            return None;
        }
        let mut pairs = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            pairs.push((percent_decoded(name)?, percent_decoded(value)?));
        }
        Some(Target {
            path: percent_decoded(path)?,
            query: pairs,
        })
    }
}

/// A file to send as it is.
pub struct StaticFile {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

/// A file of the wallet's, by the path after `wallet/`: only a plain name directly in `folder`,
/// and only a kind the wallet is made of.
pub fn wallet_file(folder: &Path, name: &str) -> Option<StaticFile> {
    let mut parts = Path::new(name).components();
    let (Some(Component::Normal(file)), None) = (parts.next(), parts.next()) else {
        return None;
    };
    let file = file.to_str()?;
    if file.starts_with('.') {
        return None;
    }
    let content_type = match Path::new(file).extension()?.to_str()? {
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        _ => return None,
    };
    let path: PathBuf = folder.join(file);
    Some(StaticFile {
        bytes: std::fs::read(path).ok()?,
        content_type,
    })
}

/// What a request is answered with.
pub enum Answer {
    Json(Reply),
    File(StaticFile),
}

pub(crate) fn refused(refusal: Refusal) -> Answer {
    Answer::Json(refusal.into())
}

pub(crate) fn json_body(body: &[u8]) -> Result<Value, Refusal> {
    serde_json::from_slice::<Value>(body)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| Refusal::bad("The body is a JSON object."))
}

/// The body of an answer that could not be made at all.
pub fn failure(message: &str) -> Value {
    json!({"error": "unavailable", "message": message})
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_target_is_a_path_under_the_prefix_and_its_query() {
        let target = Target::parse(
            "/devnet/api/quote?market=dallas_tavg&tenor=1W&side=buy&lots=3.000&close=1",
            "/devnet",
        )
        .unwrap();
        assert_eq!(target.path, "/api/quote");
        assert_eq!(target.query.len(), 5);
        assert_eq!(target.query[0], ("market".to_string(), "dallas_tavg".to_string()));
        assert_eq!(target.query[4], ("close".to_string(), "1".to_string()));
        // no prefix at all, as the service is reached directly
        assert_eq!(Target::parse("/api/health", "").unwrap().path, "/api/health");
        assert_eq!(
            Target::parse("/api/ring/receipt?id=ab%20cd", "").unwrap().query[0].1,
            "ab cd"
        );
        // not under the prefix, or a prefix that only starts the same
        assert!(Target::parse("/api/quote", "/devnet").is_none());
        assert!(Target::parse("/devnetwork/api/quote", "/devnet").is_none());
        // escapes that do not parse
        assert!(Target::parse("/api/quote?market=%zz", "").is_none());
        assert!(Target::parse("/api/quote?market=%4", "").is_none());
    }

    #[test]
    fn only_the_wallets_own_files_are_served_and_only_from_its_folder() {
        let folder = std::env::temp_dir().join(format!("whether-wallet-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("inner")).unwrap();
        fs::write(folder.join("ring-wallet.js"), b"export {}").unwrap();
        fs::write(folder.join("ring_wallet_bg.wasm"), b"\0asm").unwrap();
        fs::write(folder.join("notes.txt"), b"not the wallet's").unwrap();
        fs::write(folder.join(".hidden.js"), b"hidden").unwrap();
        fs::write(folder.join("inner/deep.js"), b"deep").unwrap();
        fs::write(folder.parent().unwrap().join("outside.js"), b"outside").unwrap();

        let script = wallet_file(&folder, "ring-wallet.js").unwrap();
        assert_eq!(
            (script.bytes.as_slice(), script.content_type),
            (&b"export {}"[..], "text/javascript; charset=utf-8")
        );
        assert_eq!(
            wallet_file(&folder, "ring_wallet_bg.wasm").unwrap().content_type,
            "application/wasm"
        );
        for refused in [
            "notes.txt",
            ".hidden.js",
            "inner/deep.js",
            "../outside.js",
            "/etc/passwd",
            "missing.js",
            "",
            "ring-wallet",
        ] {
            assert!(wallet_file(&folder, refused).is_none(), "{refused}");
        }
    }

    #[test]
    fn a_refusal_is_answered_with_its_status_and_a_code_the_page_can_act_on() {
        let reply: Reply = Refusal::new(409, "moved", "The price moved.").into();
        assert_eq!(reply.status, 409);
        assert_eq!(reply.body, json!({"error": "moved", "message": "The price moved."}));
        assert_eq!(Refusal::bad("No.").status, 400);
    }

    #[test]
    fn a_body_is_a_json_object_or_it_is_refused() {
        assert!(json_body(b"{\"address\": \"x\"}").is_ok());
        for bad in [&b""[..], b"[]", b"\"text\"", b"{not json"] {
            assert_eq!(json_body(bad).unwrap_err().code, "bad_request");
        }
    }
}
