//! A desk's own maker: what a trading desk runs to quote beside the house.
//!
//! The program has had room for makers other than the house since the collateral rules: the
//! platform admits a maker, the maker funds a pool of its own, opens the markets it chooses and
//! publishes a curve in each. A trader meets one maker's curve, and the relayer sends each
//! visitor's order to the maker with the best price for it (`relayer.rs`, `choose`). The house
//! has no privilege over the others.
//!
//! A desk publishes its curves from a file of its own making: the fair value, the half spread
//! and the slope of each market and tenor it quotes, in the market's own unit, and the fill
//! settings of the markets it opens. This is the whole of its interface with the program. A
//! desk's resting bids are its curve: it moves them by publishing again, after a forecast run
//! or whenever its own model says. `perps-desk` (`src/bin/perps-desk.rs`) runs these.
//!
//! The file:
//!
//! ```json
//! {
//!   "settings": {"convex_inventory": 50, "slot_cap": 20, "surge": 0.5, "max_inventory": 200},
//!   "curves": [
//!     {"market": "dallas_tavg", "tenor": "1W", "fair": 20.4, "half_spread": 0.15,
//!      "slope": 0.002, "stale_after_slots": 9000}
//!   ]
//! }
//! ```
//!
//! - `fair`, `half_spread` and `slope` are in the market's unit: degrees, degree days, cubed
//!   metres a second, watts a square metre or millimetres a day. The slope is what one lot of
//!   the maker's inventory moves its price by.
//! - `stale_after_slots`: after this many slots without a new update the curve refuses every
//!   trade that adds to the maker's exposure. Zero is never. A desk that may stop publishing
//!   should set it: 9,000 slots is about an hour.
//! - `settings` are in lots, and `surge` in half spreads: those of `program/core`'s fill rule.
//!   They are read only for a market the maker opens with this file.

use std::collections::BTreeMap;

use maker_log::decimal;
use maker_log::decimal::Price;
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::state::{AttestBounds, MakerMarket, KIND_MARKET};
use whether_program_core::{Settings, LOT_ONE, MAX_CURVE, MAX_PRICE, RATIO_ONE};

use crate::chain::{pack, Chain};
use crate::client::{accounts_of, Id, Program, Snapshot};
use crate::link::{publish_as, Outcome};
use crate::registry::Registry;
use crate::Res;

/// A desk's file: the curves it publishes and the settings of the markets it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Curves {
    pub settings: Option<MakerSettings>,
    pub entries: BTreeMap<Key, maker_state::Entry>,
}

/// A number written in the file as a number or as text, to `places` decimal places, exactly.
fn decimal_of(value: &Value, places: u32, what: &str) -> Res<i64> {
    let text = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        _ => return Err(format!("{what} is not a number")),
    };
    decimal::parse(&text, places).map_err(|error| format!("{what}: {error:?}"))
}

fn whole_of(value: &Value, what: &str) -> Res<u64> {
    match value {
        Value::Null => Ok(0),
        value => value
            .as_u64()
            .ok_or_else(|| format!("{what} is not a whole number of slots")),
    }
}

/// The fill settings of the file, held to the rule's own bounds.
fn settings_of(value: &Value) -> Res<MakerSettings> {
    let lots = |name: &str| decimal_of(&value[name], 3, &format!("settings.{name}"));
    let settings = MakerSettings {
        convex_inventory: lots("convex_inventory")?,
        slot_cap: lots("slot_cap")?,
        surge: decimal_of(&value["surge"], 3, "settings.surge")?,
        max_inventory: lots("max_inventory")?,
    };
    Settings {
        convex_inventory: settings.convex_inventory,
        slot_cap: settings.slot_cap,
        surge: settings.surge,
        max_inventory: settings.max_inventory,
        floor: None,
        cap: None,
    }
    .validate()
    .map_err(|_| {
        "the settings are outside the fill rule's bounds: each size more than nothing and at \
         most 10,000 lots, and the surge from 0 to 1,000"
            .to_string()
    })?;
    debug_assert_eq!(LOT_ONE, 1_000);
    debug_assert_eq!(RATIO_ONE, 1_000);
    Ok(settings)
}

impl Curves {
    pub fn from_json(value: &Value) -> Res<Self> {
        let settings = match &value["settings"] {
            Value::Null => None,
            settings => Some(settings_of(settings)?),
        };
        let list = value["curves"]
            .as_array()
            .ok_or("the file has no `curves` list")?;
        let mut entries = BTreeMap::new();
        for (at, curve) in list.iter().enumerate() {
            let named = |name: &str| -> Res<String> {
                curve[name]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("curve {at} has no `{name}`"))
            };
            let key = Key::new(&named("market")?, &named("tenor")?);
            let what = |name: &str| format!("{} {}: `{name}`", key.market, key.tenor);
            let fair = decimal_of(&curve["fair"], 6, &what("fair"))?;
            let half_spread = decimal_of(&curve["half_spread"], 9, &what("half_spread"))?;
            let slope = match &curve["slope"] {
                Value::Null => 0,
                slope => decimal_of(slope, 9, &what("slope"))?,
            };
            if fair.abs() > MAX_PRICE {
                return Err(format!(
                    "{} is outside what the program prices",
                    what("fair")
                ));
            }
            for (name, value) in [("half_spread", half_spread), ("slope", slope)] {
                if !(0..=MAX_CURVE).contains(&value) {
                    return Err(format!("{} is not from 0 to 10,000", what(name)));
                }
            }
            let entry = maker_state::Entry {
                fair: Price(fair),
                half_spread,
                slope,
                release_slot: 0,
                release_window_slots: 0,
                stale_after_slots: whole_of(
                    &curve["stale_after_slots"],
                    &what("stale_after_slots"),
                )?,
            };
            if entries.insert(key.clone(), entry).is_some() {
                return Err(format!("{} {} is given twice", key.market, key.tenor));
            }
        }
        if entries.is_empty() {
            return Err("the file's `curves` list is empty".into());
        }
        Ok(Curves { settings, entries })
    }

    pub fn read(path: &std::path::Path) -> Res<Self> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json(&value)
    }
}

/// How long the house lets a curve stand without a new update: eight hours of slots, at the
/// four tenths of a second a slot takes. A desk that prices from a file the pricing job
/// writes every six hours keeps quoting between runs, and stops adding exposure if the job
/// stops.
pub const HOUSE_STALE_AFTER_SLOTS: u64 = 72_000;

/// A desk's curves from a price file, by the house's own rule (`maker_pricing::curve`): each
/// row's fair value, and a half spread and slope from its daily move and the file's quoting
/// settings. A desk that prices with a model of its own and quotes this way differs from the
/// house by its model and not by how wide it quotes. The markets it opens take the house's
/// fill settings from the same quoting settings. A row whose curve the program cannot hold
/// is left out, as the house leaves it out.
pub fn curves_from_price_file(bytes: &[u8], path: &str, stale_after_slots: u64) -> Res<Curves> {
    let file = maker_state::PriceFile::parse(bytes, &maker_log::sha256_hex(bytes), path, 0, 0)?;
    let settings = crate::link::maker_settings(&file.quoting)?;
    let mut entries = BTreeMap::new();
    for (key, row) in &file.rows {
        let Some((half_spread, slope)) = maker_pricing::curve(row.quote_move(), &file.quoting)
        else {
            continue;
        };
        if !(0..=MAX_CURVE).contains(&half_spread) || !(0..=MAX_CURVE).contains(&slope) {
            continue;
        }
        entries.insert(
            key.clone(),
            maker_state::Entry {
                fair: row.fair,
                half_spread,
                slope,
                release_slot: 0,
                release_window_slots: 0,
                stale_after_slots,
            },
        );
    }
    if entries.is_empty() {
        return Err(format!("{path}: no row of the price file makes a curve"));
    }
    Ok(Curves {
        settings: Some(settings),
        entries,
    })
}

/// The curves of the markets named, at every tenor the file gives them, and none of the rest.
/// A name the file does not hold is an error: a maker that meant to quote it should know.
pub fn only(curves: Curves, markets: &[&str]) -> Res<Curves> {
    let wanted: Vec<&str> = markets
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if wanted.is_empty() {
        return Err("--markets names no market".into());
    }
    for name in &wanted {
        if !curves.entries.keys().any(|key| key.market == *name) {
            return Err(format!("{name} is not in the file"));
        }
    }
    let entries = curves
        .entries
        .into_iter()
        .filter(|(key, _)| wanted.contains(&key.market.as_str()))
        .collect();
    Ok(Curves {
        settings: curves.settings,
        entries,
    })
}

/// A file of curves to begin from: every row of the platform's price file at its fair value,
/// with a half spread of `moves` daily moves and no slope. A desk then moves each to its own
/// view. The fair values are the platform's, and a desk that publishes them unchanged quotes
/// the house's own prices wider or narrower.
pub fn curves_from_prices(
    prices: &[u8],
    moves: &str,
    stale_after_slots: u64,
    settings: &Value,
) -> Res<Value> {
    let file: Value = serde_json::from_slice(prices).map_err(|e| format!("the price file: {e}"))?;
    let moves = decimal::parse(moves, 6).map_err(|e| format!("--moves: {e:?}"))?;
    if moves <= 0 {
        return Err("--moves is more than nothing".into());
    }
    let rows = file["rows"]
        .as_array()
        .ok_or("the price file has no `rows`")?;
    let mut curves = Vec::with_capacity(rows.len());
    for row in rows {
        let (Some(market), Some(tenor), Some(fair), Some(daily)) = (
            row["target"].as_str(),
            row["anchor"].as_str(),
            row["fair"].as_f64(),
            row["daily_move"].as_f64(),
        ) else {
            continue;
        };
        let half = daily * moves as f64 / 1e6;
        curves.push(json!({
            "market": market,
            "tenor": tenor,
            "fair": format!("{fair:.6}"),
            "half_spread": format!("{half:.9}"),
            "slope": "0",
            "stale_after_slots": stale_after_slots,
        }));
    }
    if curves.is_empty() {
        return Err("the price file has no row with a fair value and a daily move".into());
    }
    let out = json!({"settings": settings, "curves": curves});
    // what is written can be read back
    Curves::from_json(&out)?;
    Ok(out)
}

/// Publish a desk's curves: open the markets it has not opened, then send every entry under
/// its next sequences. As the house's link does, with the desk's own settings.
///
/// With `for_maker`, `desk` is that maker's quoting key (`set_quoter`): it publishes the curves
/// of markets the maker has opened, and opens none.
pub fn publish(
    chain: &mut dyn Chain,
    program: &Program,
    desk: &Keypair,
    for_maker: Option<&Address>,
    registry: &Registry,
    curves: &Curves,
) -> Res<Outcome> {
    let settings = curves.settings;
    publish_as(
        chain,
        program,
        desk,
        for_maker,
        registry,
        &|| {
            settings
                .ok_or_else(|| "the file opens a market and has no `settings` for it".to_string())
        },
        &curves.entries,
    )
}

/// The markets a maker has opened, by market and tenor.
fn opened(chain: &mut dyn Chain, program: &Program, maker: &Address) -> Res<Vec<MakerMarket>> {
    Ok(accounts_of(chain, program, KIND_MARKET, MakerMarket::LEN)?
        .iter()
        .map(|(_, data)| MakerMarket::load(data))
        .filter(|market| market.maker == maker.to_bytes())
        .collect())
}

/// Pause or resume a desk's markets: those named, or all it has opened. A paused market fills
/// only what reduces the maker's exposure. Returns how many changed.
///
/// With `for_maker`, `desk` is that maker's quoting key.
pub fn set_paused(
    chain: &mut dyn Chain,
    program: &Program,
    desk: &Keypair,
    for_maker: Option<&Address>,
    registry: &Registry,
    which: Option<&[Key]>,
    paused: bool,
) -> Res<usize> {
    let signs = desk.pubkey();
    let who = for_maker.copied().unwrap_or(signs);
    let mine = opened(chain, program, &who)?;
    let wanted: Vec<Id> = match which {
        Some(keys) => keys
            .iter()
            .map(|key| {
                registry
                    .id(key)
                    .ok_or_else(|| format!("{} {} is not listed", key.market, key.tenor))
            })
            .collect::<Res<_>>()?,
        None => mine
            .iter()
            .map(|market| (market.market, market.days))
            .collect(),
    };
    let mut changes = Vec::new();
    for id in wanted {
        let market = mine
            .iter()
            .find(|market| (market.market, market.days) == id)
            .ok_or_else(|| match registry.key(id) {
                Some(key) => format!("this maker has not opened {} {}", key.market, key.tenor),
                None => "this maker has not opened that market".to_string(),
            })?;
        if market.state.paused != paused {
            changes.push(match for_maker {
                Some(_) => program.set_paused_quoted(&signs, &who, id, paused),
                None => program.set_paused(&who, id, paused),
            });
        }
    }
    let count = changes.len();
    for batch in pack(changes, &signs, 1)? {
        chain.send(&batch, desk, &[])?.ok()?;
    }
    Ok(count)
}

/// A maker names the key that may publish its curves and pause its markets and do nothing
/// else, or with `None` takes it away. Signed by the maker's own key, which pays about 0.0014
/// SOL for the quoter's account the first time.
pub fn set_quoter(
    chain: &mut dyn Chain,
    program: &Program,
    maker: &Keypair,
    quoter: Option<&Address>,
) -> Res<()> {
    chain
        .send(&[program.set_quoter(&maker.pubkey(), quoter)], maker, &[])?
        .ok()?;
    Ok(())
}

/// A field element written in decimal, as `zktee` writes the builds' root and the attester's
/// key, as the 32 big-endian bytes the program keeps.
pub fn field_of(decimal: &str) -> Res<[u8; 32]> {
    let digits = decimal.trim();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{decimal:?} is not a whole number"));
    }
    let mut out = [0u8; 32];
    for digit in digits.bytes() {
        // out = out * 10 + digit, from the last byte up
        let mut carry = u32::from(digit - b'0');
        for byte in out.iter_mut().rev() {
            let next = u32::from(*byte) * 10 + carry;
            *byte = (next & 0xff) as u8;
            carry = next >> 8;
        }
        if carry != 0 {
            return Err(format!("{decimal:?} is more than 32 bytes"));
        }
    }
    Ok(out)
}

/// The platform's attestation settings from what `zktee` wrote: the approved builds' file
/// (its `Root`) and the attester's public key (`X`, `Y`), with the caps and the longest epoch.
pub fn attestation_settings(
    builds: &Value,
    attester: &Value,
    caps: &AttestBounds,
    most_epoch_slots: u64,
    required: bool,
) -> Res<whether_perps_collateral::state::AttestSettings> {
    let text = |file: &Value, name: &str| -> Res<String> {
        file[name]
            .as_str()
            .map(str::to_string)
            .ok_or(format!("the file has no `{name}`"))
    };
    Ok(whether_perps_collateral::state::AttestSettings {
        bump: 0,
        required,
        caps: *caps,
        most_epoch_slots,
        builds_root: field_of(&text(builds, "Root")?)?,
        attester_x: field_of(&text(attester, "X")?)?,
        attester_y: field_of(&text(attester, "Y")?)?,
    })
}

/// Three whole numbers apart by commas, as the bounds and the caps are given.
pub fn bounds_of(text: &str) -> Res<AttestBounds> {
    let parts: Vec<u64> = text
        .split(',')
        .map(|part| part.trim().parse::<u64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{text:?} is not three whole numbers apart by commas"))?;
    let [most_jump, least_spread, most_stale] = parts[..] else {
        return Err(format!(
            "{text:?} is not three whole numbers apart by commas"
        ));
    };
    Ok(AttestBounds {
        most_jump,
        least_spread,
        most_stale,
    })
}

/// An epoch proof as `whether-perps-attest-prove` writes it: `a`, `b` and `c` in hex.
pub fn proof_of(file: &Value) -> Res<([u8; 32], [u8; 64], [u8; 32])> {
    fn bytes<const N: usize>(file: &Value, name: &str) -> Res<[u8; N]> {
        let text = file[name]
            .as_str()
            .ok_or(format!("the proof has no `{name}`"))?;
        if text.len() != 2 * N {
            return Err(format!("the proof's `{name}` is not {N} bytes"));
        }
        let mut out = [0u8; N];
        for (at, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * at..2 * at + 2], 16)
                .map_err(|_| format!("the proof's `{name}` is not hex"))?;
        }
        Ok(out)
    }
    Ok((bytes(file, "a")?, bytes(file, "b")?, bytes(file, "c")?))
}

/// Registers an attested quoting key for `maker` with its epoch proof (docs/zk_tee.md). The
/// bounds and the expiry are the ones the enclave bound the key to: the proof holds only for
/// them.
pub fn register_attested(
    chain: &mut dyn Chain,
    program: &Program,
    maker: &Keypair,
    quoter: &Address,
    bounds: &AttestBounds,
    expires_slot: u64,
    proof: &Value,
) -> Res<()> {
    let (a, b, c) = proof_of(proof)?;
    chain
        .send(
            &[program.register_attested_quoter(
                &maker.pubkey(),
                quoter,
                bounds,
                expires_slot,
                (&a, &b, &c),
            )],
            maker,
            &[],
        )?
        .ok()?;
    Ok(())
}

/// What an enclave needs to attest its next key for `maker`: the nonce the proof must carry,
/// and the platform's caps and longest epoch, which its bounds and expiry must keep within.
pub fn attestation_terms(chain: &mut dyn Chain, program: &Program, maker: &Address) -> Res<Value> {
    let all = Snapshot::whole(chain, program)?;
    let settings = all
        .attestation
        .ok_or("the platform has not set its attestation settings")?;
    let nonce = all
        .attested
        .iter()
        .find(|(owner, _)| owner == &maker.to_bytes())
        .map_or(0, |(_, attested)| attested.nonce);
    let hex = |bytes: &[u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok(json!({
        "maker": maker.to_string(), "nonce": nonce,
        "caps": settings.caps.as_array(), "most_epoch_slots": settings.most_epoch_slots,
        "required": settings.required, "builds_root": hex(&settings.builds_root),
        "attester_x": hex(&settings.attester_x), "attester_y": hex(&settings.attester_y),
    }))
}

/// What the chain holds of a maker: its admission, its pool, its sequence and totals, and
/// each market it has opened with its curve, its inventory and its traders' open lots.
pub fn status(
    chain: &mut dyn Chain,
    program: &Program,
    maker: &Address,
    registry: &Registry,
) -> Res<Value> {
    let all = Snapshot::whole(chain, program)?;
    let pool = match chain.account(&program.pool(maker))? {
        Some(held) => crate::client::token_balance(&held.data)?,
        None => 0,
    };
    Ok(status_in(&all, pool, maker, registry))
}

/// The desk pays `amount` of the mint, in raw units, from its own token account into its
/// pool, signed by its maker key (`perps-desk fund-pool`).
pub fn fund_pool(chain: &mut dyn Chain, program: &Program, key: &Keypair, amount: i64) -> Res<u64> {
    let config = Snapshot::config_of(chain, program)?.ok_or("the program is not initialized")?;
    let (mint, token_program) = (
        Address::new_from_array(config.mint),
        Address::new_from_array(config.token_program),
    );
    let me = key.pubkey();
    let from = crate::relayer::token_account(&me, &mint, &token_program);
    let landed = chain
        .send(
            &[program.fund_pool(&me, &me, &from, &token_program, amount)],
            key,
            &[],
        )?
        .ok()?;
    Ok(landed.slot)
}

/// A desk's request to quote on the test, signed with its maker key, as the relayer's
/// `POST makers/apply` takes it (`docs/makers_guide.md`). `at` is the time of signing, in
/// seconds since 1970: the relayer takes it for ten minutes.
pub fn application(key: &Keypair, name: &str, quoter: Option<&Address>, at: u64) -> Value {
    let maker = key.pubkey().to_string();
    let quoter = quoter.map(|q| q.to_string());
    let text = crate::relayer::application_message(&maker, name, quoter.as_deref(), at);
    let signature = key.sign_message(text.as_bytes());
    json!({"maker": maker, "name": name, "quoter": quoter, "at": at,
           "signature": bs58::encode(signature.as_ref()).into_string()})
}

/// What a reading of the chain holds of a maker, with what its pool holds: the answer of
/// [`status`], and of the relayer's `GET maker`.
pub fn status_in(all: &Snapshot, pool: i64, maker: &Address, registry: &Registry) -> Value {
    let Some(account) = all.maker_of(maker) else {
        return json!({"maker": maker.to_string(), "admitted": false,
                      "reason": "the platform has not admitted this key as a maker"});
    };
    let price = |value: i64| Price(value).to_string();
    let curve = |value: i64| decimal::format(value, 9);
    let lots = |value: i64| decimal::format(value, 3);
    let mut markets: Vec<(String, u16, Value)> = all
        .markets
        .iter()
        .map(|(_, market)| market)
        .filter(|market| market.maker == maker.to_bytes())
        .map(|market| {
            let id = (market.market, market.days);
            let (name, tenor) = registry.key(id).map_or(
                (format!("#{}", market.market), format!("{}d", market.days)),
                |key| (key.market, key.tenor),
            );
            let state = &market.state;
            (
                name.clone(),
                market.days,
                json!({
                    "market": name, "tenor": tenor,
                    "fair": price(state.fair), "half_spread": curve(state.half_spread),
                    "slope": curve(state.slope), "sequence": state.sequence,
                    "updated_slot": state.updated_slot,
                    "stale_after_slots": state.stale_after_slots,
                    "paused": state.paused,
                    "inventory": lots(state.inventory),
                    "traders_net": lots(market.net_lots),
                }),
            )
        })
        .collect();
    markets.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    json!({
        "maker": maker.to_string(),
        "admitted": account.admitted,
        "barred": account.barred,
        "pool": pool,
        "sequence": account.sequence,
        "required": account.required_total,
        // the key that may publish and pause for it, if it has named one
        "quoter": all
            .quoters
            .iter()
            .find(|entry| entry.maker == maker.to_bytes() && entry.quoter != [0u8; 32])
            .map(|entry| Address::new_from_array(entry.quoter).to_string()),
        // its attestation, where the key now named is attested (docs/zk_tee.md)
        "attested": all
            .attested
            .iter()
            .find(|(owner, attested)| owner == &maker.to_bytes() && attested.live)
            .map(|(_, attested)| json!({
                "expires_slot": attested.expires_slot,
                "bounds": attested.bounds.as_array(),
                "nonce": attested.nonce,
            })),
        "markets": markets.into_iter().map(|(_, _, row)| row).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decimal_field_element_is_its_32_big_endian_bytes() {
        let mut want = [0u8; 32];
        want[30..].copy_from_slice(&[1, 2]);
        assert_eq!(field_of("258").unwrap(), want);
        assert_eq!(field_of("0").unwrap(), [0u8; 32]);
        // BN254's scalar field less one, the largest a field element is
        let largest = field_of(
            "21888242871839275222246405745257275088548364400416034343698204186575808495616",
        )
        .unwrap();
        assert_eq!(largest[0], 0x30);
        assert_eq!(largest[31], 0x00);
        assert!(field_of("12a").is_err() && field_of("").is_err());
        assert!(field_of(&"9".repeat(80)).is_err());
    }

    #[test]
    fn bounds_and_a_proof_are_read_as_the_tools_write_them() {
        let bounds = bounds_of("1500, 600,54000").unwrap();
        assert_eq!(bounds.as_array(), [1500, 600, 54000]);
        assert!(bounds_of("1,2").is_err() && bounds_of("1,2,x").is_err());
        let proof = json!({"a": "11".repeat(32), "b": "22".repeat(64), "c": "33".repeat(32)});
        let (a, b, c) = proof_of(&proof).unwrap();
        assert_eq!((a[0], b[63], c[31]), (0x11, 0x22, 0x33));
        assert!(proof_of(&json!({"a": "11", "b": "22", "c": "33"})).is_err());
    }

    #[test]
    fn the_instructions_the_desk_and_the_platform_send_are_the_ones_the_program_reads() {
        use whether_perps_collateral::instruction::Instruction;
        let program = Program {
            id: Address::new_from_array([3; 32]),
        };
        let (maker, quoter) = (
            Address::new_from_array([4; 32]),
            Address::new_from_array([5; 32]),
        );
        let bounds = bounds_of("1500,600,54000").unwrap();
        let sent = program.register_attested_quoter(
            &maker,
            &quoter,
            &bounds,
            1_000_000,
            (&[1; 32], &[2; 64], &[3; 32]),
        );
        match Instruction::parse(&sent.data).unwrap() {
            Instruction::RegisterAttestedQuoter {
                quoter: named,
                bounds: read,
                expires_slot,
                proof,
            } => {
                assert_eq!(named, quoter.to_bytes());
                assert_eq!((read, expires_slot), (bounds, 1_000_000));
                assert_eq!((proof.a, proof.b, proof.c), ([1; 32], [2; 64], [3; 32]));
            }
            _ => panic!("another instruction"),
        }
        assert_eq!(sent.accounts[3].pubkey, program.attestation());
        let settings = attestation_settings(
            &json!({"Root": "7"}),
            &json!({"X": "8", "Y": "9"}),
            &bounds_of("2000,500,72000").unwrap(),
            2_000_000,
            true,
        )
        .unwrap();
        match Instruction::parse(&program.set_attestation(&maker, &settings).data).unwrap() {
            Instruction::SetAttestation { settings: read } => assert_eq!(read, settings),
            _ => panic!("another instruction"),
        }
        // the plain quoting key names the settings too, so the program can see if it is allowed
        assert_eq!(
            program.set_quoter(&maker, Some(&quoter)).accounts[4].pubkey,
            program.attestation()
        );
    }

    fn file() -> Value {
        json!({
            "settings": {"convex_inventory": 50, "slot_cap": 20, "surge": 0.5,
                         "max_inventory": 200},
            "curves": [
                {"market": "dallas_tavg", "tenor": "1W", "fair": 20.4, "half_spread": "0.15",
                 "slope": 0.002, "stale_after_slots": 9000},
                {"market": "phoenix_tavg", "tenor": "1M", "fair": "-1.25", "half_spread": 0.1},
            ]
        })
    }

    #[test]
    fn a_desks_file_is_read_exactly_in_the_programs_scales() {
        let curves = Curves::from_json(&file()).unwrap();
        assert_eq!(
            curves.settings,
            Some(MakerSettings {
                convex_inventory: 50_000,
                slot_cap: 20_000,
                surge: 500,
                max_inventory: 200_000,
            })
        );
        let week = &curves.entries[&Key::new("dallas_tavg", "1W")];
        assert_eq!(
            (
                week.fair,
                week.half_spread,
                week.slope,
                week.stale_after_slots
            ),
            (Price(20_400_000), 150_000_000, 2_000_000, 9_000)
        );
        let month = &curves.entries[&Key::new("phoenix_tavg", "1M")];
        assert_eq!(
            (month.fair, month.slope, month.stale_after_slots),
            (Price(-1_250_000), 0, 0)
        );
    }

    #[test]
    fn a_file_the_program_would_refuse_is_refused_before_anything_is_sent() {
        let refused = |change: &dyn Fn(&mut Value)| {
            let mut file = file();
            change(&mut file);
            Curves::from_json(&file).expect_err("refused")
        };
        assert!(refused(&|f| f["curves"][0]["half_spread"] = json!(-0.1)).contains("half_spread"));
        assert!(refused(&|f| f["curves"][0]["slope"] = json!(20_000)).contains("slope"));
        assert!(refused(&|f| f["curves"][0]["fair"] = json!(2_000_000)).contains("fair"));
        assert!(refused(&|f| {
            f["curves"][1]["market"] = json!("dallas_tavg");
            f["curves"][1]["tenor"] = json!("1W");
        })
        .contains("twice"));
        assert!(refused(&|f| f["curves"] = json!([])).contains("empty"));
        assert!(refused(&|f| f["settings"]["slot_cap"] = json!(0)).contains("bounds"));
        assert!(refused(&|f| f["curves"][0]["fair"] = json!("21.1234567")).contains("fair"));
        // without settings a file still reads: they are needed only to open a market
        let mut bare = file();
        bare.as_object_mut().unwrap().remove("settings");
        assert_eq!(Curves::from_json(&bare).unwrap().settings, None);
    }

    #[test]
    fn a_price_file_gives_the_curves_the_house_would_publish_from_it() {
        use maker_state::testing::{price_file, row};
        let bytes = price_file(
            "2026-11-26",
            vec![
                row("dallas_tavg", "1W", 7, 20.5, 0.8, -0.25),
                row("ercot_west_wind3", "1M", 30, 371.25, 21.5, 3.5),
            ],
        );
        let curves = curves_from_price_file(&bytes, "climate.json", 9_000).unwrap();
        let file = maker_state::PriceFile::parse(
            &bytes,
            &maker_log::sha256_hex(&bytes),
            "climate.json",
            0,
            0,
        )
        .unwrap();
        assert_eq!(curves.entries.len(), 2);
        for (key, entry) in &curves.entries {
            let row = &file.rows[key];
            assert_eq!(entry.fair, row.fair);
            assert_eq!(
                Some((entry.half_spread, entry.slope)),
                maker_pricing::curve(row.quote_move(), &file.quoting)
            );
            assert_eq!(entry.stale_after_slots, 9_000);
        }
        // the markets it opens take the house's settings
        assert_eq!(
            curves.settings,
            Some(crate::link::maker_settings(&file.quoting).unwrap())
        );
        assert!(curves_from_price_file(b"{}", "empty.json", 9_000).is_err());
    }

    #[test]
    fn a_maker_may_quote_some_markets_of_its_file_and_not_the_rest() {
        let curves = Curves::from_json(&file()).unwrap();
        let some = only(curves.clone(), &["phoenix_tavg"]).unwrap();
        assert_eq!(
            some.entries
                .keys()
                .map(|key| key.market.as_str())
                .collect::<Vec<_>>(),
            ["phoenix_tavg"]
        );
        assert_eq!(some.settings, curves.settings);
        assert!(only(curves.clone(), &["nowhere"])
            .unwrap_err()
            .contains("nowhere"));
        assert!(only(curves, &[" ", ""]).is_err());
    }

    #[test]
    fn a_first_file_takes_the_platforms_fair_values_and_widens_them_by_daily_moves() {
        let prices = json!({"rows": [
            {"target": "dallas_tavg", "anchor": "1W", "fair": 20.5, "daily_move": 0.8},
            {"target": "dallas_tavg", "anchor": "1M", "fair": 21.0, "daily_move": null},
        ]});
        let settings = json!({"convex_inventory": 50, "slot_cap": 20, "surge": 0.5,
                              "max_inventory": 200});
        let made =
            curves_from_prices(prices.to_string().as_bytes(), "0.25", 9_000, &settings).unwrap();
        let curves = Curves::from_json(&made).unwrap();
        // a row with no daily move is left out
        assert_eq!(curves.entries.len(), 1);
        let week = &curves.entries[&Key::new("dallas_tavg", "1W")];
        assert_eq!(
            (week.fair, week.half_spread, week.stale_after_slots),
            (Price(20_500_000), 200_000_000, 9_000)
        );
        assert!(curves_from_prices(prices.to_string().as_bytes(), "0", 0, &settings).is_err());
    }
}

/// What `sync_tags` changed: the traders it tagged and those whose tag it cleared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tagging {
    pub tagged: Vec<Address>,
    pub cleared: Vec<Address>,
}

/// The traders a maker has tagged on chain now (`whether_perps_collateral::limits`).
pub fn tagged_on_chain(
    chain: &mut dyn Chain,
    program: &Program,
    maker: &Address,
) -> Res<std::collections::BTreeSet<[u8; 32]>> {
    use whether_perps_collateral::limits::Tag;
    use whether_perps_collateral::state::KIND_TAG;

    Ok(accounts_of(chain, program, KIND_TAG, Tag::LEN)?
        .iter()
        .map(|(_, data)| Tag::load(data))
        .filter(|tag| tag.tagged && tag.maker == maker.to_bytes())
        .map(|tag| tag.trader)
        .collect())
}

/// Brings a maker's tags on chain to `wanted`: tags the traders in it that are not tagged, and
/// clears the tag of those tagged and no longer in it. Signed by the maker's own key, which
/// pays about 0.0014 SOL for a tag's account the first time a trader is tagged. For the house,
/// `wanted` is its flow adapter's toxic list (`flow/toxic.json`).
pub fn sync_tags(
    chain: &mut dyn Chain,
    program: &Program,
    maker: &Keypair,
    wanted: &std::collections::BTreeSet<[u8; 32]>,
) -> Res<Tagging> {
    let key = maker.pubkey();
    let held = tagged_on_chain(chain, program, &key)?;
    let tagged: Vec<Address> = wanted
        .difference(&held)
        .map(|bytes| Address::new_from_array(*bytes))
        .collect();
    let cleared: Vec<Address> = held
        .difference(wanted)
        .map(|bytes| Address::new_from_array(*bytes))
        .collect();
    let changes: Vec<_> = tagged
        .iter()
        .map(|trader| program.set_tagged(&key, trader, true))
        .chain(
            cleared
                .iter()
                .map(|trader| program.set_tagged(&key, trader, false)),
        )
        .collect();
    for batch in pack(changes, &key, 1)? {
        chain.send(&batch, maker, &[])?.ok()?;
    }
    Ok(Tagging { tagged, cleared })
}

/// Sets a maker's limits in each market it has opened, or in those named: the most lots one
/// trader may hold, in thousandths, and the most it may lose in a market in a UTC day, in the
/// mint's smallest unit; zero is none. Signed by the maker's own key, which pays about 0.0015
/// SOL for each market's limits account the first time. Returns how many markets it set.
pub fn set_limits(
    chain: &mut dyn Chain,
    program: &Program,
    maker: &Keypair,
    registry: &Registry,
    which: Option<&[Key]>,
    max_position: i64,
    daily_loss_limit: i64,
) -> Res<usize> {
    if max_position < 0 || daily_loss_limit < 0 {
        return Err("a limit is zero, for none, or more".into());
    }
    let key = maker.pubkey();
    let mine = opened(chain, program, &key)?;
    let wanted: Vec<Id> = match which {
        Some(keys) => keys
            .iter()
            .map(|wanted| {
                let id = registry
                    .id(wanted)
                    .ok_or_else(|| format!("{} {} is not listed", wanted.market, wanted.tenor))?;
                if !mine.iter().any(|market| (market.market, market.days) == id) {
                    return Err(format!(
                        "this maker has not opened {} {}",
                        wanted.market, wanted.tenor
                    ));
                }
                Ok(id)
            })
            .collect::<Res<_>>()?,
        None => mine
            .iter()
            .map(|market| (market.market, market.days))
            .collect(),
    };
    let changes: Vec<_> = wanted
        .iter()
        .map(|id| program.set_limits(&key, *id, max_position, daily_loss_limit))
        .collect();
    let count = changes.len();
    for batch in pack(changes, &key, 1)? {
        chain.send(&batch, maker, &[])?.ok()?;
    }
    Ok(count)
}
