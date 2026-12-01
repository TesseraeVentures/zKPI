//! `maker tune`: the simulator run over a grid of settings.
//!
//! Each point of the grid is the same synthetic week and the same traders,
//! with some of the house's settings changed: quoting settings, which the
//! price file carries, and the maker's own, which its settings file carries.
//! The traders are held still. Their arrival rate and their taste for distance
//! are fixed for the whole grid, at the base price file's values unless given,
//! so a house that changes what it assumes of them does not change them.
//!
//! Every point is run for each informed lead and each seed asked for, on as
//! many threads as the machine has, and the seeds are averaged. The result is
//! one row a point. Nothing here picks a winner: the columns pull against each
//! other (a wider spread loses less to an early trader and sells less to
//! everyone else), and the flow is assumed, not measured.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use maker_log::serde_json::{self, Map, Value, json};
use maker_reconcile::Settings;
use maker_sim::{QUOTING_KEYS, SimSettings, Synthetic, simulate, synthetic, with_quoting};
use whether_fill::{Quoting, half_spread};

/// The most points a grid may have: a guard against a typo, not a limit of the method.
pub const MOST_POINTS: usize = 2_000;

/// One setting and the values to try for it.
pub type Axis = (String, Vec<f64>);

/// `name=a,b,c;name=d,e` as axes, in the order given.
pub fn parse_grid(text: &str) -> Result<Vec<Axis>, String> {
    let mut axes: Vec<Axis> = Vec::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, values) = part
            .split_once('=')
            .ok_or(format!("`{part}` is not `name=value,value`"))?;
        let name = name.trim();
        if name.is_empty() || axes.iter().any(|(seen, _)| seen == name) {
            return Err(format!("`{part}`: a setting is named once"));
        }
        let values = values
            .split(',')
            .map(|value| {
                value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .ok_or(format!("`{value}` in `{part}` is not a number"))
            })
            .collect::<Result<Vec<f64>, String>>()?;
        axes.push((name.to_string(), values));
    }
    if axes.is_empty() {
        return Err("the grid names no setting".into());
    }
    Ok(axes)
}

/// Every combination of the axes' values, the last axis changing fastest.
pub fn points(axes: &[Axis]) -> Vec<Vec<(String, f64)>> {
    let mut out: Vec<Vec<(String, f64)>> = vec![Vec::new()];
    for (name, values) in axes {
        out = out
            .into_iter()
            .flat_map(|point| {
                values.iter().map(move |value| {
                    let mut next = point.clone();
                    next.push((name.clone(), *value));
                    next
                })
            })
            .collect();
    }
    out
}

/// What is run at every point.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The price file the synthetic capture is made from.
    pub base: Vec<u8>,
    pub start: u64,
    pub days: u64,
    pub tick_secs: u64,
    pub every_secs: u64,
    /// How late the house's price files are (`maker_sim::Synthetic`).
    pub delay_secs: u64,
    /// How long after a forecast is public the feed says so, if it does.
    pub notice_secs: Option<u64>,
    pub leads: Vec<u64>,
    pub seeds: Vec<u64>,
    /// The traders, and everything else a point does not change.
    pub sim: SimSettings,
    /// The maker's settings as its settings file gives them, before a point's changes.
    pub maker: Map<String, Value>,
    pub axes: Vec<Axis>,
}

/// One point at one lead, averaged over the seeds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub lead_secs: u64,
    pub house: f64,
    pub from_uninformed: f64,
    pub from_informed: f64,
    pub uninformed_fills: f64,
    pub informed_fills: f64,
    pub updates_landed: f64,
    pub pauses: f64,
    /// The largest position the house held in any tenor in any seed, in lots.
    pub peak_inventory: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub values: Vec<(String, f64)>,
    /// The half spread with a flat book, in daily moves of fair value.
    pub half_spread_moves: f64,
    pub cells: Vec<Cell>,
}

/// One run that has ended: its point, its lead, and what it found.
type Finished = (usize, usize, Result<Cell, String>);

/// A whole number as one, so a setting that must be whole reads as whole.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && (0.0..9.0e15).contains(&value) {
        json!(value as u64)
    } else {
        json!(value)
    }
}

/// A point's changes, split into the price file to quote from and the maker's settings.
fn prepare(plan: &Plan, point: &[(String, f64)]) -> Result<(Vec<u8>, Settings, f64), String> {
    let (quoting, maker): (Vec<_>, Vec<_>) = point
        .iter()
        .cloned()
        .partition(|(name, _)| QUOTING_KEYS.contains(&name.as_str()));
    let bytes = with_quoting(&plan.base, &quoting)?;
    let mut object = plan.maker.clone();
    for (name, value) in maker {
        object.insert(name, number(value));
    }
    let settings = Settings::from_json(&Value::Object(object))?;
    let file: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let rule: Quoting = serde_json::from_value(file["quoting"].clone())
        .map_err(|e| format!("the price file's quoting settings: {e}"))?;
    let at_rest = half_spread(1.0, &rule);
    if !at_rest.is_finite() {
        return Err(format!(
            "the quoting rule gives no half spread at {point:?}"
        ));
    }
    Ok((bytes, settings, at_rest))
}

/// The traders pinned: where the plan leaves their rate or their taste to the
/// price file, the base file's own values are written in, so no point's
/// quoting settings can move them.
pub fn pin_traders(base: &[u8], sim: &mut SimSettings) -> Result<(), String> {
    let file: Value = serde_json::from_slice(base).map_err(|e| e.to_string())?;
    let rule: Quoting = serde_json::from_value(file["quoting"].clone())
        .map_err(|e| format!("the price file's quoting settings: {e}"))?;
    sim.uninformed_per_day.get_or_insert(rule.arrival);
    sim.uninformed_decay.get_or_insert(rule.fill_decay);
    Ok(())
}

/// Run the whole grid on `jobs` threads. The rows come back in grid order,
/// and the same plan gives the same rows whatever the number of threads.
pub fn run(plan: &Plan, jobs: usize) -> Result<Vec<Row>, String> {
    let grid = points(&plan.axes);
    if grid.len() > MOST_POINTS {
        return Err(format!(
            "the grid has {} points, more than {MOST_POINTS}",
            grid.len()
        ));
    }
    if plan.leads.is_empty() || plan.seeds.is_empty() {
        return Err("a sweep needs a lead and a seed".into());
    }
    // every point is checked before any is run, so a bad name fails at once
    let prepared = grid
        .iter()
        .map(|point| prepare(plan, point))
        .collect::<Result<Vec<_>, String>>()?;
    let tasks: Vec<(usize, usize, u64)> = (0..grid.len())
        .flat_map(|point| {
            (0..plan.leads.len())
                .flat_map(move |lead| plan.seeds.iter().map(move |seed| (point, lead, *seed)))
        })
        .collect();
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Finished>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, tasks.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((point, lead, seed)) = tasks.get(index).copied() else {
                        break;
                    };
                    let (bytes, settings, _) = &prepared[point];
                    let result = one(plan, bytes, settings, plan.leads[lead], seed);
                    done.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push((point, lead, result));
                }
            });
        }
    });
    let mut cells: Vec<Vec<Vec<Cell>>> = vec![vec![Vec::new(); plan.leads.len()]; grid.len()];
    for (point, lead, result) in done
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
    {
        cells[point][lead].push(result?);
    }
    Ok(grid
        .into_iter()
        .zip(prepared)
        .zip(cells)
        .map(|((values, (_, _, at_rest)), by_lead)| Row {
            values,
            half_spread_moves: at_rest,
            cells: by_lead
                .iter()
                .zip(&plan.leads)
                .map(|(runs, lead)| mean(*lead, runs))
                .collect(),
        })
        .collect())
}

fn one(
    plan: &Plan,
    bytes: &[u8],
    settings: &Settings,
    lead: u64,
    seed: u64,
) -> Result<Cell, String> {
    let (capture, files) = synthetic(
        bytes,
        &Synthetic {
            start: plan.start,
            days: plan.days,
            tick_secs: plan.tick_secs,
            every_secs: plan.every_secs,
            delay_secs: plan.delay_secs,
            notice_secs: plan.notice_secs,
            seed,
        },
    )?;
    let report = simulate(
        &capture,
        files,
        SimSettings {
            seed,
            informed_lead_secs: lead,
            maker: settings.clone(),
            ..plan.sim.clone()
        },
    )?
    .report;
    let sum = |pick: fn(&maker_sim::MarketResult) -> f64| -> f64 {
        report.markets.iter().map(pick).sum()
    };
    Ok(Cell {
        lead_secs: lead,
        house: report.house_profit(),
        from_uninformed: sum(|m| m.from_uninformed),
        from_informed: sum(|m| m.from_informed),
        uninformed_fills: report.uninformed_fills as f64,
        informed_fills: report.informed_fills as f64,
        updates_landed: report.updates_landed as f64,
        pauses: report.pauses as f64,
        peak_inventory: report
            .markets
            .iter()
            .map(|m| m.peak_inventory)
            .max()
            .unwrap_or(0) as f64
            / 1_000.0,
    })
}

/// The mean over seeds, in a fixed order so the sum does not depend on which
/// thread finished first. The peak is the largest of them.
fn mean(lead: u64, runs: &[Cell]) -> Cell {
    let mut runs: Vec<&Cell> = runs.iter().collect();
    runs.sort_by(|a, b| a.house.total_cmp(&b.house));
    let n = runs.len().max(1) as f64;
    let average = |pick: fn(&Cell) -> f64| runs.iter().map(|cell| pick(cell)).sum::<f64>() / n;
    Cell {
        lead_secs: lead,
        house: average(|c| c.house),
        from_uninformed: average(|c| c.from_uninformed),
        from_informed: average(|c| c.from_informed),
        uninformed_fills: average(|c| c.uninformed_fills),
        informed_fills: average(|c| c.informed_fills),
        updates_landed: average(|c| c.updates_landed),
        pauses: average(|c| c.pauses),
        peak_inventory: runs.iter().map(|c| c.peak_inventory).fold(0.0, f64::max),
    }
}

fn plain(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

pub fn markdown(plan: &Plan, rows: &[Row]) -> String {
    let traders = format!(
        "{} arrivals a day for each market, tenor and side at fair value, falling off at {} per \
         daily move of distance",
        plain(plan.sim.uninformed_per_day.unwrap_or(f64::NAN)),
        plain(plan.sim.uninformed_decay.unwrap_or(f64::NAN)),
    );
    let mut late = match plan.delay_secs {
        0 => String::new(),
        delay => format!(" The house's price files arrive {delay} seconds late."),
    };
    if let Some(notice) = plan.notice_secs {
        late.push_str(&format!(
            " The feed says a forecast is out {notice} seconds after it is."
        ));
    }
    let mut text = format!(
        "# Settings sweep in the simulator\n\n{} point(s), each a synthetic capture of {} day(s) \
         with a price file every {} seconds, averaged over {} seed(s).{late} The traders are the \
         same at every point: {traders}. Informed traders trade {:.0}% of markets and tenors at \
         each release, up to {} lot(s) a tick, {}. Profit is the house's, in lots times one daily \
         move of fair value.\n\n",
        rows.len(),
        plan.days,
        plan.every_secs,
        plan.seeds.len(),
        plan.sim.informed_share * 100.0,
        plain(plan.sim.informed_clip as f64 / 1_000.0),
        if plan.sim.informed_min_edge > 0.0 {
            format!(
                "and only at a price that beats the new fair value by {} half spread(s)",
                plain(plan.sim.informed_min_edge)
            )
        } else {
            "at any price that beats the new fair value".to_string()
        },
    );
    let last = plan.leads.len() - 1;
    let mut head: Vec<String> = plan.axes.iter().map(|(name, _)| name.clone()).collect();
    head.push("Half spread at rest, daily moves".into());
    head.push("Uninformed fills".into());
    head.extend(
        plan.leads
            .iter()
            .map(|lead| format!("House profit, lead {lead} s")),
    );
    head.push(format!("From informed, lead {} s", plan.leads[last]));
    head.push("Updates landed".into());
    head.push("Largest inventory, lots".into());
    text.push_str(&format!("| {} |\n", head.join(" | ")));
    text.push_str(&format!("|{}\n", " --- |".repeat(head.len())));
    for row in rows {
        let mut line: Vec<String> = row.values.iter().map(|(_, value)| plain(*value)).collect();
        line.push(format!("{:.3}", row.half_spread_moves));
        line.push(format!("{:.0}", row.cells[0].uninformed_fills));
        line.extend(row.cells.iter().map(|cell| format!("{:+.2}", cell.house)));
        line.push(format!("{:+.2}", row.cells[last].from_informed));
        line.push(format!("{:.0}", row.cells[last].updates_landed));
        line.push(format!(
            "{:.0}",
            row.cells
                .iter()
                .map(|c| c.peak_inventory)
                .fold(0.0, f64::max)
        ));
        text.push_str(&format!("| {} |\n", line.join(" | ")));
    }
    text.push_str("\n## The point that leaves the house best off, by lead\n\n");
    for (index, lead) in plan.leads.iter().enumerate() {
        if let Some(best) = rows
            .iter()
            .max_by(|a, b| a.cells[index].house.total_cmp(&b.cells[index].house))
        {
            let named: Vec<String> = best
                .values
                .iter()
                .map(|(name, value)| format!("{name} {}", plain(*value)))
                .collect();
            text.push_str(&format!(
                "- Lead {lead} s: {} ({:+.2}).\n",
                named.join(", "),
                best.cells[index].house
            ));
        }
    }
    text.push_str(
        "\nRead it as how the settings pull against each other, not as a forecast of profit. The \
         capture is synthetic: one real price file, then a random step every few hours sized by \
         each market's own daily move. The uninformed flow is the quoting rule's own assumption \
         and the informed traders' lead is a setting. Neither is measured, because there is no \
         real flow yet.\n",
    );
    text
}

pub fn to_json(plan: &Plan, rows: &[Row]) -> Value {
    let round = |value: f64| (value * 1e6).round() / 1e6;
    let rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let values: Map<String, Value> = row
                .values
                .iter()
                .map(|(name, value)| (name.clone(), json!(value)))
                .collect();
            let cells: Vec<Value> = row
                .cells
                .iter()
                .map(|c| {
                    json!({"lead_secs": c.lead_secs, "house_profit": round(c.house),
                           "from_uninformed": round(c.from_uninformed),
                           "from_informed": round(c.from_informed),
                           "uninformed_fills": round(c.uninformed_fills),
                           "informed_fills": round(c.informed_fills),
                           "updates_landed": round(c.updates_landed), "pauses": round(c.pauses),
                           "peak_inventory": round(c.peak_inventory)})
                })
                .collect();
            json!({"settings": values, "half_spread_moves": round(row.half_spread_moves),
                   "leads": cells})
        })
        .collect();
    json!({
        "simulated": true, "synthetic": true,
        "unit": "lots times one daily move of fair value",
        "days": plan.days, "tick_secs": plan.tick_secs, "every_secs": plan.every_secs,
        "file_delay_secs": plan.delay_secs, "notice_secs": plan.notice_secs,
        "leads": plan.leads, "seeds": plan.seeds,
        "traders": {"uninformed_per_day": plan.sim.uninformed_per_day,
                    "uninformed_decay": plan.sim.uninformed_decay,
                    "informed_share": plan.sim.informed_share,
                    "informed_clip": plan.sim.informed_clip as f64 / 1_000.0,
                    "informed_min_edge": plan.sim.informed_min_edge},
        "axes": plan.axes.iter().map(|(name, values)| json!({"name": name, "values": values}))
            .collect::<Vec<Value>>(),
        "rows": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_is_read_in_the_order_given() {
        let axes = parse_grid(" surge=3, 4.5 ; guard_secs=0,900 ;").unwrap();
        assert_eq!(
            axes,
            vec![
                ("surge".to_string(), vec![3.0, 4.5]),
                ("guard_secs".to_string(), vec![0.0, 900.0])
            ]
        );
        let grid = points(&axes);
        assert_eq!(grid.len(), 4);
        assert_eq!(
            grid[1],
            vec![
                ("surge".to_string(), 3.0),
                ("guard_secs".to_string(), 900.0)
            ]
        );
        assert_eq!(grid[2][0], ("surge".to_string(), 4.5));
        for bad in [
            "",
            ";",
            "surge",
            "=1",
            "surge=",
            "surge=1,x",
            "a=1;a=2",
            "a=inf",
        ] {
            assert!(parse_grid(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_whole_number_stays_whole_for_a_setting_that_must_be() {
        assert_eq!(number(900.0), json!(900));
        assert_eq!(number(2.5), json!(2.5));
        assert_eq!(number(-1.0), json!(-1.0));
        assert_eq!(plain(900.0), "900");
        assert_eq!(plain(0.25), "0.25");
    }

    #[test]
    fn the_mean_over_seeds_does_not_depend_on_their_order() {
        let cell = |house: f64, peak: f64| Cell {
            house,
            peak_inventory: peak,
            uninformed_fills: 10.0,
            ..Cell::default()
        };
        let runs = [cell(0.1, 2.0), cell(0.2, 5.0), cell(0.3, 3.0)];
        let back = [runs[2].clone(), runs[0].clone(), runs[1].clone()];
        let got = mean(300, &runs);
        assert_eq!(got, mean(300, &back));
        assert_eq!((got.lead_secs, got.peak_inventory), (300, 5.0));
        assert!((got.house - 0.2).abs() < 1e-12);
        assert_eq!(got.uninformed_fills, 10.0);
    }
}
