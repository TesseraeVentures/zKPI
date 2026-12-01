//! The binaries' arguments: `--name value` pairs and bare `--switches`, and nothing else.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};

#[derive(Debug, Default)]
pub struct Args {
    values: BTreeMap<String, String>,
    switches: Vec<String>,
}

impl Args {
    /// Parses `raw` against the names a command takes: `valued` each take a value, `switches`
    /// take none. A name that is neither, or given twice, is an error.
    pub fn parse(raw: &[String], valued: &[&str], switches: &[&str]) -> Result<Self> {
        let mut args = Args::default();
        let mut rest = raw.iter();
        while let Some(word) = rest.next() {
            let Some(name) = word.strip_prefix("--") else {
                bail!("`{word}` is not an option: options start with --");
            };
            if switches.contains(&name) {
                args.switches.push(name.to_string());
            } else if valued.contains(&name) {
                let value = rest.next().ok_or_else(|| anyhow!("--{name} needs a value"))?;
                if args.values.insert(name.to_string(), value.clone()).is_some() {
                    bail!("--{name} is given twice");
                }
            } else {
                bail!("there is no option --{name}");
            }
        }
        Ok(args)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn need(&self, name: &str) -> Result<&str> {
        self.get(name).ok_or_else(|| anyhow!("--{name} is needed"))
    }

    pub fn path(&self, name: &str) -> Result<PathBuf> {
        Ok(PathBuf::from(self.need(name)?))
    }

    pub fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|switch| switch == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn options_are_named_values_and_switches_and_nothing_else() {
        let args = Args::parse(
            &words("--house key.json --dry-run --listing l.json"),
            &["house", "listing"],
            &["dry-run"],
        )
        .unwrap();
        assert_eq!(args.get("house"), Some("key.json"));
        assert_eq!(args.path("listing").unwrap(), PathBuf::from("l.json"));
        assert!(args.has("dry-run") && !args.has("yes"));
        assert!(args.need("relayer").is_err());
        for bad in [
            "house key.json",
            "--house",
            "--house a --house b",
            "--mainnet",
            "--dry-run extra",
        ] {
            assert!(Args::parse(&words(bad), &["house"], &["dry-run"]).is_err(), "{bad}");
        }
    }
}
