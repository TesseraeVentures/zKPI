//! `maker margins`: the simulator with the collateral rules over a grid of their numbers.
//!
//! Each point of the grid is the same capture and the same seeds, with some of the numbers
//! of `docs/collateral_and_makers_spec.md`, section 8, changed: the margins, the penalty, the
//! mark's limit, the taker fee, or what is assumed of traders. A point is run once for each
//! seed, on as many threads as the machine has, and the seeds are averaged. The result is one
//! row a point: how often a position is liquidated, how often the margin runs out, what that
//! costs the insurance fund and the house, what the fee brings in, and what the house's pool
//! had to hold.
//!
//! Nothing here picks the numbers. The flow is assumed, not measured, and a trader in it
//! never adds margin to a losing position, so liquidations are as frequent as that flow can
//! make them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use maker_log::Event;
use maker_log::serde_json::{Value, json};
use maker_run::files::DiskFiles;
use maker_sim::collateral::{CollateralReport, CollateralSettings};
use maker_sim::{Report, SimSettings, Synthetic, simulate, synthetic};

use crate::tune::{Axis, MOST_POINTS, points};

/// What every point is run over.
#[derive(Debug, Clone)]
pub enum Capture {
    /// A session's log as it was written, and the folder its price files are read from.
    Logged {
        events: Vec<Event>,
        inbox: std::path::PathBuf,
    },
    /// A capture made from one price file, anew for each seed.
    Made { base: Vec<u8>, plan: Synthetic },
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub capture: Capture,
    /// The collateral numbers before a point's changes.
    pub base: CollateralSettings,
    pub axes: Vec<Axis>,
    pub seeds: Vec<u64>,
    /// The traders, and everything else a point does not change.
    pub sim: SimSettings,
}

/// One point, averaged over the seeds. Money is in lots times one daily move at listing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub values: Vec<(String, f64)>,
    pub opened: f64,
    /// Of the positions opened, the share liquidated at least once, and the share of closes
    /// that found the margin gone.
    pub liquidated: f64,
    pub margin_gone: f64,
    /// Of the positions liquidated, the share closed whole in the end.
    pub whole: f64,
    /// What positions that still owed cost the insurance fund and the house together, and the
    /// worst UTC day of it in any seed.
    pub cost: f64,
    pub worst_day: f64,
    pub penalties_fund: f64,
    pub fees: f64,
    /// The most the house's pool had to hold in any seed.
    pub peak_required: f64,
    pub house: f64,
    pub uninformed: f64,
    pub uninformed_fills: f64,
    /// Every seed's books added up.
    pub balanced: bool,
    /// Each seed's whole collateral report.
    pub runs: Vec<Value>,
}

/// One run that has ended: its point, its seed, and what it found.
type Finished = (usize, u64, Result<Report, String>);

/// The settings of one point: the base, with the point's values over it.
fn settings_at(plan: &Plan, point: &[(String, f64)]) -> Result<CollateralSettings, String> {
    let mut settings = plan.base.clone();
    for (name, value) in point {
        settings.set(name, *value)?;
    }
    settings.validate()?;
    Ok(settings)
}

fn one(plan: &Plan, collateral: &CollateralSettings, seed: u64) -> Result<Report, String> {
    let settings = SimSettings {
        seed,
        collateral: Some(collateral.clone()),
        ..plan.sim.clone()
    };
    let outcome = match &plan.capture {
        Capture::Logged { events, inbox } => simulate(
            events,
            DiskFiles {
                root: inbox.clone(),
            },
            settings,
        )?,
        Capture::Made { base, plan } => {
            let (capture, files) = synthetic(
                base,
                &Synthetic {
                    seed,
                    ..plan.clone()
                },
            )?;
            simulate(&capture, files, settings)?
        }
    };
    Ok(outcome.report)
}

fn row(values: Vec<(String, f64)>, mut runs: Vec<(u64, Report)>) -> Result<Row, String> {
    // in seed order, so the sums do not depend on which thread finished first
    runs.sort_by_key(|(seed, _)| *seed);
    let reports: Vec<(&Report, &CollateralReport)> = runs
        .iter()
        .map(|(_, report)| {
            report
                .collateral
                .as_ref()
                .map(|collateral| (report, collateral))
                .ok_or("a run came back without its collateral report".to_string())
        })
        .collect::<Result<_, _>>()?;
    let n = reports.len().max(1) as f64;
    let mean = |pick: &dyn Fn(&CollateralReport) -> f64| {
        reports.iter().map(|(_, c)| pick(c)).sum::<f64>() / n
    };
    let moves = |c: &CollateralReport, raw: i64| raw as f64 / c.settings.move_value as f64;
    let share = |part: u64, of: u64| {
        if of == 0 {
            0.0
        } else {
            part as f64 / of as f64
        }
    };
    Ok(Row {
        values,
        opened: mean(&|c| c.opened as f64),
        liquidated: mean(&|c| share(c.positions_liquidated, c.opened)),
        margin_gone: mean(&|c| share(c.margin_gone, c.opened)),
        whole: mean(&|c| share(c.whole, c.positions_liquidated)),
        cost: mean(&|c| moves(c, c.fund_paid + c.maker_bore)),
        worst_day: reports
            .iter()
            .map(|(_, c)| moves(c, c.worst_day))
            .fold(0.0, f64::max),
        penalties_fund: mean(&|c| moves(c, c.penalties_fund)),
        fees: mean(&|c| moves(c, c.fees)),
        peak_required: reports
            .iter()
            .map(|(_, c)| moves(c, c.peak_required))
            .fold(0.0, f64::max),
        house: mean(&|c| moves(c, c.house())),
        uninformed: mean(&|c| moves(c, c.uninformed_net)),
        uninformed_fills: reports
            .iter()
            .map(|(report, _)| report.uninformed_fills as f64)
            .sum::<f64>()
            / n,
        balanced: reports.iter().all(|(_, c)| c.balanced),
        runs: runs
            .iter()
            .zip(&reports)
            .map(|((seed, _), (_, c))| {
                let mut run = c.to_json();
                run["seed"] = json!(seed);
                run
            })
            .collect(),
    })
}

/// Run the whole grid on `jobs` threads. The rows come back in grid order, and the same plan
/// gives the same rows whatever the number of threads.
pub fn run(plan: &Plan, jobs: usize) -> Result<Vec<Row>, String> {
    let grid = points(&plan.axes);
    if grid.len() > MOST_POINTS {
        return Err(format!(
            "the grid has {} points, more than {MOST_POINTS}",
            grid.len()
        ));
    }
    if plan.seeds.is_empty() {
        return Err("a sweep needs a seed".into());
    }
    // every point is checked before any is run, so a bad name fails at once
    let prepared = grid
        .iter()
        .map(|point| settings_at(plan, point))
        .collect::<Result<Vec<_>, String>>()?;
    let tasks: Vec<(usize, u64)> = (0..grid.len())
        .flat_map(|point| plan.seeds.iter().map(move |seed| (point, *seed)))
        .collect();
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Finished>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, tasks.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((point, seed)) = tasks.get(index).copied() else {
                        break;
                    };
                    let result = one(plan, &prepared[point], seed);
                    done.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push((point, seed, result));
                }
            });
        }
    });
    let mut runs: Vec<Vec<(u64, Report)>> = vec![Vec::new(); grid.len()];
    for (point, seed, result) in done
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
    {
        runs[point].push((seed, result?));
    }
    grid.into_iter()
        .zip(runs)
        .map(|(values, runs)| row(values, runs))
        .collect()
}

fn plain(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

pub fn markdown(plan: &Plan, rows: &[Row]) -> String {
    let over = match &plan.capture {
        Capture::Logged { events, .. } => format!("a captured log of {} events", events.len()),
        Capture::Made { plan, .. } => format!(
            "a synthetic capture of {} days made from one price file, anew for each seed",
            plan.days
        ),
    };
    let base = plan.base.clone();
    let k = |thousandths: i64| thousandths as f64 / 1_000.0;
    let mut lines = vec![
        "# The collateral numbers over a grid".to_string(),
        String::new(),
        format!(
            "The simulator with the collateral rules over {over}, {} seed(s) a point, averaged. \
             Where a point does not change them: initial margin {} daily moves a lot, maintenance \
             {}, penalty {}, the mark moves at most {} in one update, taker fee {}, a trader posts \
             {} times the initial margin and holds {} days on average, funding {}. Informed \
             traders are {} seconds ahead. Money is in lots times one daily move at listing. The \
             flow is assumed, and a trader in it never adds margin to a losing position.",
            plan.seeds.len(),
            k(base.k_init),
            k(base.k_maint),
            k(base.penalty),
            k(base.mark_max_move),
            k(base.fee),
            base.cushion,
            base.hold_days,
            if base.funding_with_roll && base.mark_with_roll {
                "with the roll, and the mark moves by that roll before its limit"
            } else if base.funding_with_roll {
                "with the roll"
            } else {
                "at the first tick of each UTC day"
            },
            plan.sim.informed_lead_secs,
        ),
        String::new(),
    ];
    let names: Vec<&str> = plan.axes.iter().map(|(name, _)| name.as_str()).collect();
    let mut head: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    head.extend(
        [
            "Opened",
            "Liquidated",
            "Of those, closed whole",
            "Margin gone",
            "Cost to the fund and the house",
            "Its worst day",
            "Penalties to the fund",
            "Fees",
            "Most the pool had to hold",
            "House",
            "Uninformed traders",
            "Their fills",
        ]
        .map(str::to_string),
    );
    lines.push(format!("| {} |", head.join(" | ")));
    lines.push(format!("|{}", " --- |".repeat(head.len())));
    for row in rows {
        let mut cells: Vec<String> = row.values.iter().map(|(_, value)| plain(*value)).collect();
        cells.extend([
            format!("{:.0}", row.opened),
            format!("{:.2}%", row.liquidated * 100.0),
            format!("{:.0}%", row.whole * 100.0),
            format!("{:.3}%", row.margin_gone * 100.0),
            format!("{:.2}", row.cost),
            format!("{:.2}", row.worst_day),
            format!("{:.2}", row.penalties_fund),
            format!("{:.2}", row.fees),
            format!("{:.0}", row.peak_required),
            format!("{:+.2}", row.house),
            format!("{:+.2}", row.uninformed),
            format!("{:.0}", row.uninformed_fills),
        ]);
        lines.push(format!("| {} |", cells.join(" | ")));
    }
    lines.push(String::new());
    lines.push(
        if rows.iter().all(|row| row.balanced) {
            "Every unit of money is accounted for in every run."
        } else {
            "THE BALANCES DO NOT ADD UP in at least one run: these rows are not to be used."
        }
        .to_string(),
    );
    lines.join("\n") + "\n"
}

pub fn to_json(plan: &Plan, rows: &[Row]) -> Value {
    let rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let values: maker_log::serde_json::Map<String, Value> = row
                .values
                .iter()
                .map(|(name, value)| (name.clone(), json!(value)))
                .collect();
            json!({
                "values": values, "opened": row.opened, "liquidated_share": row.liquidated,
                "closed_whole_share": row.whole, "margin_gone_share": row.margin_gone,
                "cost": row.cost, "worst_day": row.worst_day,
                "penalties_fund": row.penalties_fund, "fees": row.fees,
                "peak_required": row.peak_required, "house": row.house,
                "uninformed": row.uninformed, "uninformed_fills": row.uninformed_fills,
                "balanced": row.balanced, "runs": row.runs,
            })
        })
        .collect();
    json!({
        "simulated": true,
        "unit": "lots times one daily move at listing",
        "seeds": plan.seeds,
        "informed_lead_secs": plan.sim.informed_lead_secs,
        "rows": rows,
    })
}
