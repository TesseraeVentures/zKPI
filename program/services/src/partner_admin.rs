//! The operator's command for partners, desks and their API keys (`perps-partner`). It writes
//! the two files the relayer reads (`partners.json`, `api-keys.json`) and nothing else. It
//! reaches no chain and no network, and takes no keypair: a sub-account is an address, whose
//! key its holder keeps.
//!
//! One command takes a new partner on: `perps-partner add` writes the partner with its
//! sub-accounts and issues its key. The key is printed once and kept nowhere. Only its hash
//! is written.

use std::path::{Path, PathBuf};

use solana_address::Address;

use crate::cli::{address, Args};
use crate::partners::{
    valid_day, valid_id, Desk, Keys, Kind, KindTerms, Partner, Partners, KEYS_FILE, PARTNERS_FILE,
};
use crate::Res;

pub const USAGE: &str = "\
perps-partner add --dir DIR --id ID --kind KIND [--accounts A,B,..] [--share RATE]
                  [--fee-holiday-until DAY] [--terms FILE]
      Takes a partner on and issues its API key, which is printed once and kept nowhere.
      KIND is introducing_broker, mga, software, vault_curator or rwa_issuer. --accounts are
      its sub-accounts: one trader address for each end client. --share is its share of its
      clients' fees, from 0 to 1. Without it the kind's own is used, from --terms if that is
      given (partner-kinds.example.json has the form). --fee-holiday-until is the day until
      which its clients pay no fee, as 2026-12-31.
perps-partner add-desk --dir DIR --id ID [--accounts A,B,..]
      The same for a desk that trades for itself: a key and addresses, and no share.
perps-partner account --dir DIR --id ID [--add A,B,..] [--remove A,B,..]
      Adds sub-accounts to a partner or a desk, or takes them away.
perps-partner set --dir DIR --id ID [--share RATE] [--fee-holiday-until DAY|none]
      Changes a partner's share or its fee holiday.
perps-partner key --dir DIR --id ID [--replace]
      Issues one more key for a partner or a desk. With --replace every earlier key of
      theirs stops working.
perps-partner revoke --dir DIR --id ID
      Every key of a partner or a desk stops working. Its accounts stay as they are.
perps-partner remove --dir DIR --id ID
      Takes a partner or a desk away, with its keys.
perps-partner list --dir DIR
      Every partner and desk, with how many accounts and keys each has.
  DIR holds partners.json and api-keys.json. The relayer reads them again when they change.
  ID is 1 to 64 lower-case letters, digits and hyphens.";

fn addresses(args: &Args, name: &str) -> Res<Vec<Address>> {
    let Some(text) = args.get(name) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let found = address(part).map_err(|error| format!("`--{name}`: {error}"))?;
        if !out.contains(&found) {
            out.push(found);
        }
    }
    Ok(out)
}

fn share(args: &Args) -> Res<Option<f64>> {
    match args.get("share") {
        None => Ok(None),
        Some(text) => text
            .parse::<f64>()
            .ok()
            .filter(|share| (0.0..=1.0).contains(share))
            .map(Some)
            .ok_or(format!("`--share {text}` is not a number from 0 to 1")),
    }
}

/// The two files of a folder, as they are now.
struct Files {
    partners_path: PathBuf,
    keys_path: PathBuf,
    partners: Partners,
    keys: Keys,
}

impl Files {
    fn load(folder: &Path) -> Res<Self> {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
        let (partners_path, keys_path) = (folder.join(PARTNERS_FILE), folder.join(KEYS_FILE));
        Ok(Files {
            partners: Partners::load(&partners_path)?,
            keys: Keys::load(&keys_path)?,
            partners_path,
            keys_path,
        })
    }

    fn save(&self) -> Res<()> {
        self.partners.save(&self.partners_path)?;
        self.keys.save(&self.keys_path)
    }

    fn taken(&self, id: &str) -> bool {
        self.partners.get(id).is_some() || self.keys.desk(id).is_some()
    }

    fn known(&self, id: &str) -> Res<()> {
        if self.taken(id) {
            Ok(())
        } else {
            Err(format!("there is no partner or desk named {id}"))
        }
    }

    /// Whose an address already is, if anyone's but `id`'s.
    fn holder(&self, account: &Address, id: &str) -> Option<&str> {
        self.partners
            .partners
            .iter()
            .map(|partner| (&partner.id, &partner.accounts))
            .chain(
                self.keys
                    .desks
                    .iter()
                    .map(|desk| (&desk.id, &desk.accounts)),
            )
            .find(|(holder, accounts)| *holder != id && accounts.contains(account))
            .map(|(holder, _)| holder.as_str())
    }

    fn free(&self, accounts: &[Address], id: &str) -> Res<()> {
        for account in accounts {
            if let Some(holder) = self.holder(account, id) {
                return Err(format!("{account} is already an account of {holder}"));
            }
        }
        Ok(())
    }

    fn accounts_mut(&mut self, id: &str) -> Option<&mut Vec<Address>> {
        if let Some(partner) = self.partners.get_mut(id) {
            return Some(&mut partner.accounts);
        }
        self.keys
            .desks
            .iter_mut()
            .find(|desk| desk.id == id)
            .map(|desk| &mut desk.accounts)
    }
}

fn key_lines(key: String) -> [String; 2] {
    [
        "its API key, shown this once and kept nowhere. Only its hash is written:".to_string(),
        key,
    ]
}

/// Carry out one command, and return what to print. `now` is the time in seconds, which a
/// key is stamped with.
pub fn run(raw: &[String], now: u64) -> Res<Vec<String>> {
    let Some((command, rest)) = raw.split_first().filter(|(first, _)| *first != "--help") else {
        return Ok(vec![USAGE.to_string()]);
    };
    let args = Args::parse(
        rest,
        &[
            "dir",
            "id",
            "kind",
            "accounts",
            "share",
            "fee-holiday-until",
            "terms",
            "add",
            "remove",
        ],
        &["replace"],
    )?;
    let mut files = Files::load(&args.path("dir")?)?;
    if command == "list" {
        let keys_of = |id: &str| {
            files
                .keys
                .keys
                .iter()
                .filter(|key| key.account == id)
                .count()
        };
        let mut lines: Vec<String> = files
            .partners
            .partners
            .iter()
            .map(|partner| {
                format!(
                    "{}  {}  share {}  fee holiday until {}  {} account(s)  {} key(s)",
                    partner.id,
                    partner.kind.name(),
                    partner.share,
                    partner.fee_holiday_until.as_deref().unwrap_or("none"),
                    partner.accounts.len(),
                    keys_of(&partner.id)
                )
            })
            .collect();
        lines.extend(files.keys.desks.iter().map(|desk| {
            format!(
                "{}  desk  {} account(s)  {} key(s)",
                desk.id,
                desk.accounts.len(),
                keys_of(&desk.id)
            )
        }));
        if lines.is_empty() {
            lines.push("no partner and no desk yet".into());
        }
        return Ok(lines);
    }

    let id = args.need("id")?.to_string();
    valid_id(&id)?;
    let mut said = Vec::new();
    match command.as_str() {
        "add" => {
            if files.taken(&id) {
                return Err(format!("{id} is taken already"));
            }
            let kind = Kind::parse(args.need("kind")?)?;
            let terms = match args.get("terms") {
                Some(path) => KindTerms::load(Path::new(path))?,
                None => KindTerms::default(),
            };
            let share = share(&args)?.unwrap_or(terms.share[&kind]);
            let fee_holiday_until = match args.get("fee-holiday-until") {
                Some(day) => {
                    valid_day(day)?;
                    Some(day.to_string())
                }
                None => None,
            };
            let accounts = addresses(&args, "accounts")?;
            files.free(&accounts, &id)?;
            said.push(format!(
                "added the partner {id}: {}, share {share}, {} account(s)",
                kind.name(),
                accounts.len()
            ));
            files.partners.partners.push(Partner {
                id: id.clone(),
                kind,
                share,
                fee_holiday_until,
                accounts,
            });
            said.extend(key_lines(files.keys.issue(&id, now)?));
        }
        "add-desk" => {
            if files.taken(&id) {
                return Err(format!("{id} is taken already"));
            }
            let accounts = addresses(&args, "accounts")?;
            files.free(&accounts, &id)?;
            said.push(format!(
                "added the desk {id}: {} account(s)",
                accounts.len()
            ));
            files.keys.desks.push(Desk {
                id: id.clone(),
                accounts,
            });
            said.extend(key_lines(files.keys.issue(&id, now)?));
        }
        "account" => {
            files.known(&id)?;
            let (add, remove) = (addresses(&args, "add")?, addresses(&args, "remove")?);
            if add.is_empty() && remove.is_empty() {
                return Err("name the accounts with `--add` or `--remove`".into());
            }
            files.free(&add, &id)?;
            let accounts = files.accounts_mut(&id).expect("known above");
            accounts.retain(|account| !remove.contains(account));
            for account in add {
                if !accounts.contains(&account) {
                    accounts.push(account);
                }
            }
            said.push(format!("{id} has {} account(s) now", accounts.len()));
        }
        "set" => {
            let new_share = share(&args)?;
            let partner = files
                .partners
                .get_mut(&id)
                .ok_or(format!("there is no partner named {id}"))?;
            if let Some(share) = new_share {
                partner.share = share;
            }
            match args.get("fee-holiday-until") {
                Some("none") => partner.fee_holiday_until = None,
                Some(day) => {
                    valid_day(day)?;
                    partner.fee_holiday_until = Some(day.to_string());
                }
                None if new_share.is_none() => {
                    return Err("name what to change: `--share` or `--fee-holiday-until`".into())
                }
                None => {}
            }
            said.push(format!(
                "{id}: share {}, fee holiday until {}",
                partner.share,
                partner.fee_holiday_until.as_deref().unwrap_or("none")
            ));
        }
        "key" => {
            files.known(&id)?;
            if args.has("replace") {
                let gone = files.keys.revoke(&id);
                said.push(format!("{gone} earlier key(s) of {id} no longer work"));
            }
            said.extend(key_lines(files.keys.issue(&id, now)?));
        }
        "revoke" => {
            files.known(&id)?;
            let gone = files.keys.revoke(&id);
            said.push(format!("{gone} key(s) of {id} no longer work"));
        }
        "remove" => {
            files.known(&id)?;
            files.partners.partners.retain(|partner| partner.id != id);
            files.keys.desks.retain(|desk| desk.id != id);
            let gone = files.keys.revoke(&id);
            said.push(format!("removed {id} and its {gone} key(s)"));
        }
        other => return Err(format!("`{other}` is not a command of perps-partner")),
    }
    files.save()?;
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::partners::hash_of;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    fn key(n: u8) -> String {
        Address::new_from_array([n; 32]).to_string()
    }

    #[test]
    fn one_command_takes_a_partner_on_and_issues_its_key() {
        let folder =
            std::env::temp_dir().join(format!("perps-partner-admin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let dir = folder.to_str().unwrap();
        let run_in = |command: &str| run(&words(&command.replace("DIR", dir)), 1_795_000_000);

        let said = run_in(&format!(
            "add --dir DIR --id example-mga --kind mga --accounts {},{},{}",
            key(1),
            key(2),
            key(3)
        ))
        .unwrap();
        assert_eq!(
            said[0],
            "added the partner example-mga: mga, share 0.3, 3 account(s)"
        );
        let issued = said.last().unwrap().clone();
        assert!(issued.starts_with("wk_"), "{said:?}");

        // the registry is the shape the ledger reads, and the key is nowhere on disk
        let registry = std::fs::read_to_string(folder.join(PARTNERS_FILE)).unwrap();
        let partners = Partners::load(&folder.join(PARTNERS_FILE)).unwrap();
        assert_eq!(partners.partners.len(), 1);
        assert_eq!(partners.partners[0].share, 0.3);
        assert_eq!(partners.partners[0].accounts.len(), 3);
        let kept = std::fs::read_to_string(folder.join(KEYS_FILE)).unwrap();
        assert!(!kept.contains(&issued) && !registry.contains(&issued));
        assert!(kept.contains(&hash_of(&issued)));
        assert_eq!(
            Keys::load(&folder.join(KEYS_FILE))
                .unwrap()
                .account_of(&issued),
            Some("example-mga")
        );

        // what it will not do
        for (command, says) in [
            ("add --dir DIR --id example-mga --kind mga", "taken already"),
            ("add --dir DIR --id Bad_Name --kind mga", "is not a name"),
            ("add --dir DIR --id b --kind bank", "not a kind of partner"),
            ("add --dir DIR --id b --kind mga --share 2", "from 0 to 1"),
            (
                "add --dir DIR --id b --kind mga --accounts nobody",
                "is not an address",
            ),
            (
                "add --dir DIR --id b --kind mga --fee-holiday-until soon",
                "is not a day",
            ),
            ("key --dir DIR --id nobody", "no partner or desk"),
            ("set --dir DIR --id example-mga", "name what to change"),
            ("account --dir DIR --id example-mga", "name the accounts"),
            ("sell --dir DIR --id example-mga", "not a command"),
            (
                "add --dir /no/such/folder --id b --kind mga",
                "is not a folder",
            ),
        ] {
            let refused = run_in(command).expect_err(command);
            assert!(refused.contains(says), "{command}: {refused}");
        }
        // an end client is one partner's
        let taken = run_in(&format!(
            "add --dir DIR --id other --kind software --accounts {}",
            key(2)
        ))
        .unwrap_err();
        assert!(
            taken.contains("already an account of example-mga"),
            "{taken}"
        );
        assert_eq!(
            Partners::load(&folder.join(PARTNERS_FILE)).unwrap(),
            partners
        );

        // a share of its own, a fee holiday, a desk, and accounts that come and go
        let said = run_in(&format!(
            "add --dir DIR --id example-broker --kind introducing_broker --share 0.4 \
             --fee-holiday-until 2026-12-31 --accounts {}",
            key(4)
        ))
        .unwrap();
        assert!(said[0].contains("share 0.4"), "{said:?}");
        let desk = run_in(&format!(
            "add-desk --dir DIR --id a-desk --accounts {}",
            key(9)
        ))
        .unwrap()
        .last()
        .unwrap()
        .clone();
        run_in(&format!(
            "account --dir DIR --id example-mga --add {},{} --remove {}",
            key(5),
            key(1),
            key(2)
        ))
        .unwrap();
        run_in("set --dir DIR --id example-broker --share 0.2 --fee-holiday-until none").unwrap();
        let now = Partners::load(&folder.join(PARTNERS_FILE)).unwrap();
        let mga: Vec<String> = now
            .get("example-mga")
            .unwrap()
            .accounts
            .iter()
            .map(Address::to_string)
            .collect();
        assert_eq!(mga, [key(1), key(3), key(5)]);
        let broker = now.get("example-broker").unwrap();
        assert_eq!(
            (broker.share, broker.fee_holiday_until.clone()),
            (0.2, None)
        );
        let listed = run_in("list --dir DIR").unwrap();
        assert_eq!(listed.len(), 3);
        assert!(
            listed[0].starts_with("example-mga  mga  share 0.3"),
            "{listed:?}"
        );
        assert!(
            listed[2].starts_with("a-desk  desk  1 account(s)  1 key(s)"),
            "{listed:?}"
        );

        // a second key, a replaced one, and keys taken back
        let second = run_in("key --dir DIR --id example-mga")
            .unwrap()
            .last()
            .unwrap()
            .clone();
        let keys = Keys::load(&folder.join(KEYS_FILE)).unwrap();
        assert_eq!(keys.account_of(&issued), Some("example-mga"));
        assert_eq!(keys.account_of(&second), Some("example-mga"));
        let third = run_in("key --dir DIR --id example-mga --replace")
            .unwrap()
            .last()
            .unwrap()
            .clone();
        let keys = Keys::load(&folder.join(KEYS_FILE)).unwrap();
        assert_eq!(keys.account_of(&issued), None);
        assert_eq!(keys.account_of(&second), None);
        assert_eq!(keys.account_of(&third), Some("example-mga"));
        assert_eq!(keys.account_of(&desk), Some("a-desk"));
        run_in("revoke --dir DIR --id a-desk").unwrap();
        run_in("remove --dir DIR --id example-mga").unwrap();
        let keys = Keys::load(&folder.join(KEYS_FILE)).unwrap();
        assert_eq!(keys.account_of(&desk), None);
        assert_eq!(keys.account_of(&third), None);
        assert!(Partners::load(&folder.join(PARTNERS_FILE))
            .unwrap()
            .get("example-mga")
            .is_none());
        assert!(run(&words("--help"), 0).unwrap()[0].contains("perps-partner add"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
