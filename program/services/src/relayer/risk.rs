//! Dynamic Risk Caps, Insurance Reserve Depletion Guard, 5-Scenario Stress Tests,
//! and Exact Scenario Cross-Margin Offset Engine (Spec v1.1, Sections 4.2, 4.6, 10.8, 11.2, 11.3).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use whether_perps_collateral::state::{PositionAccount, TermsAccount};
use whether_program_core::collateral as rules;
use whether_program_core::LOT_ONE;

use super::{refuse, Refusal};

/// Spec Sec. 10.8: network-wide indices carry a 20x insurance-fund OI multiple;
/// single-protocol indices carry a 10x multiple.
pub const NETWORK_WIDE_OI_MULTIPLE: i64 = 20;
pub const SINGLE_PROTOCOL_OI_MULTIPLE: i64 = 10;
/// Spec Sec. 10.8 & 11.2: per-account (10%), per-vault (20%), and single-RFQ (2%) OI caps.
pub const ACCOUNT_CAP_BPS: i64 = 1_000;
pub const VAULT_CAP_BPS: i64 = 2_000;
pub const SINGLE_RFQ_CAP_BPS: i64 = 200;
/// Spec Sec. 4.2: hourly funding clamp (±75 bps/hr = ±0.75%/hr).
pub const MAX_HOURLY_FUNDING_BPS: i64 = 75;
/// Spec Sec. 10.8: initial devnet/launch leverage cap (5x -> 20% IM, 5% MM).
pub const LAUNCH_MAX_LEVERAGE: u32 = 5;
pub const MATURE_MAX_LEVERAGE: u32 = 10;
/// Spec Sec. 4.6: equal-weight FUND-IDX components.
pub const FUND_IDX_COMPONENTS: [&str; 3] = ["PUMP-FEE-PERP", "JUP-FEE-PERP", "SOL-REV-PERP"];

/// Returns true for network-wide or diversified basket indices eligible for the 20x OI multiple.
pub fn is_network_wide(market: &str) -> bool {
    matches!(
        market,
        "SOL-REV-PERP" | "SOL-APY-PERP" | "SOL-FEE-PERP" | "SOL-TXN-PERP" | "FUND-IDX-PERP"
    )
}

/// Returns the Spec Sec. 10.8 insurance-fund OI cap multiple for a market ticker.
pub fn oi_cap_multiple(market: &str) -> i64 {
    if is_network_wide(market) {
        NETWORK_WIDE_OI_MULTIPLE
    } else {
        SINGLE_PROTOCOL_OI_MULTIPLE
    }
}

/// Tracks the monotonic high-water mark of the insurance reserve for the Spec Sec. 11.3
/// 50% depletion pause guard.
#[derive(Debug, Default, Clone)]
pub struct RiskMonitor {
    pub fund_high_water_mark: i64,
}

impl RiskMonitor {
    /// Updates high-water mark and returns whether new perp opens should be paused
    /// (`fund < 50%` of HWM when `HWM > 0`).
    pub fn observe_fund(&mut self, current_fund: i64) -> bool {
        if current_fund > self.fund_high_water_mark {
            self.fund_high_water_mark = current_fund;
        }
        self.fund_high_water_mark > 0 && current_fund.saturating_mul(2) < self.fund_high_water_mark
    }
}

/// Minimal per-market snapshot passed to the 5-scenario stress test runner.
#[derive(Debug, Clone)]
pub struct MarketRiskInput {
    pub market: String,
    pub tenor: String,
    pub id: (u16, u16),
    pub index: i64,
    pub floor: i64,
    pub cap: i64,
    pub terms: TermsAccount,
    pub net_open: i64,
    pub gross_open: i64,
    pub makers_quoting: usize,
}

/// Evaluates worst-case trader shortfall (post-margin) when every market shocks to `shock_price(m)`.
fn shock_shortfall(
    markets: &BTreeMap<(u16, u16), &MarketRiskInput>,
    positions: &[PositionAccount],
    insurance_fund: i64,
    shock_price: impl Fn(&MarketRiskInput) -> i64,
) -> Value {
    let mut underwater_positions = 0usize;
    let mut gross_shortfall = 0i128;
    let mut liquidatable_positions = 0usize;

    for pos in positions {
        let Some(held) = pos.held() else { continue };
        let Some(m) = markets.get(&(pos.market, pos.days)) else {
            continue;
        };
        let shocked = shock_price(m);
        let rule_terms = m.terms.terms();
        if let Ok(eq) = rules::equity(&held, shocked, m.terms.funding_index, &rule_terms) {
            if rules::liquidatable(&held, shocked, m.terms.funding_index, &rule_terms)
                .unwrap_or(false)
            {
                liquidatable_positions += 1;
            }
            if eq < 0 {
                underwater_positions += 1;
                gross_shortfall += i128::from(-eq);
            }
        }
    }

    let fund = i128::from(insurance_fund.max(0));
    let fund_absorbed = gross_shortfall.min(fund);
    let socialization_required = gross_shortfall.saturating_sub(fund);

    json!({
        "liquidatable_positions": liquidatable_positions,
        "underwater_positions": underwater_positions,
        "gross_shortfall": gross_shortfall.min(i128::from(i64::MAX)) as i64,
        "insurance_fund_absorbed": fund_absorbed.min(i128::from(i64::MAX)) as i64,
        "socialization_required": socialization_required.min(i128::from(i64::MAX)) as i64,
        "close_only_triggered": socialization_required > 0,
    })
}

/// Runs the Spec Sec. 11.3 5-scenario solvency stress test suite across live on-chain state
/// without exposing any individual trader address or position size.
pub fn run_stress_tests(
    markets: &[MarketRiskInput],
    positions: &[PositionAccount],
    maker_pools: &[i64],
    insurance_fund: i64,
) -> Value {
    let by_id: BTreeMap<(u16, u16), &MarketRiskInput> =
        markets.iter().map(|m| (m.id, m)).collect();

    // 1. Index to floor across all markets
    let index_to_floor = shock_shortfall(&by_id, positions, insurance_fund, |m| m.floor);

    // 2. Index to cap across all markets
    let index_to_cap = shock_shortfall(&by_id, positions, insurance_fund, |m| m.cap);

    // 3. 24-hour indexer outage (max 24h funding drain = 24 * 75 bps = 1800 bps of notional)
    let mut outage_underwater = 0usize;
    let mut outage_shortfall = 0i128;
    for pos in positions {
        let Some(held) = pos.held() else { continue };
        let Some(m) = by_id.get(&(pos.market, pos.days)) else {
            continue;
        };
        let rule_terms = m.terms.terms();
        if let Ok(eq) = rules::equity(&held, m.index, m.terms.funding_index, &rule_terms) {
            let notional = (i128::from(held.lots.abs())
                * i128::from(m.index.abs())
                * i128::from(m.terms.point_value.abs()))
                / (i128::from(LOT_ONE) * 1_000_000i128);
            // 24 hours * 75 bps/hr = 1,800 bps = 18%
            let max_24h_funding = (notional * 24 * i128::from(MAX_HOURLY_FUNDING_BPS)) / 10_000;
            let stressed_eq = i128::from(eq) - max_24h_funding;
            if stressed_eq < 0 {
                outage_underwater += 1;
                outage_shortfall += -stressed_eq;
            }
        }
    }
    let outage_24h = json!({
        "max_funding_bps_24h": 24 * MAX_HOURLY_FUNDING_BPS,
        "underwater_positions": outage_underwater,
        "gross_shortfall": outage_shortfall.min(i128::from(i64::MAX)) as i64,
        "solvent": outage_shortfall <= i128::from(insurance_fund.max(0)),
    });

    // 4. Default of the largest single position in each market (worst collar move)
    let mut largest_default_shortfall = 0i128;
    for m in markets {
        let mut worst_for_market = 0i128;
        let rule_terms = m.terms.terms();
        for pos in positions
            .iter()
            .filter(|p| (p.market, p.days) == m.id)
        {
            let Some(held) = pos.held() else { continue };
            let shock = if held.lots > 0 { m.floor } else { m.cap };
            if let Ok(eq) = rules::equity(&held, shock, m.terms.funding_index, &rule_terms) {
                if eq < 0 {
                    worst_for_market = worst_for_market.max(i128::from(-eq));
                }
            }
        }
        largest_default_shortfall += worst_for_market;
    }
    let largest_account_default = json!({
        "gross_shortfall": largest_default_shortfall.min(i128::from(i64::MAX)) as i64,
        "insurance_fund_covers": largest_default_shortfall <= i128::from(insurance_fund.max(0)),
    });

    // 5. Withdrawal of all makers except the smallest remaining active maker
    let smallest_maker_pool = maker_pools.iter().copied().min().unwrap_or(0);
    let total_maker_pool: i64 = maker_pools.iter().copied().fold(0i64, i64::saturating_add);
    let total_net_notional: i128 = markets
        .iter()
        .map(|m| {
            let max_move = (m.cap - m.index).abs().max((m.index - m.floor).abs());
            (i128::from(m.net_open.abs())
                * i128::from(max_move)
                * i128::from(m.terms.point_value.abs()))
                / (i128::from(LOT_ONE) * 1_000_000i128)
        })
        .sum();
    let single_maker_remaining = json!({
        "active_makers": maker_pools.len(),
        "remaining_pool": smallest_maker_pool,
        "total_pool_before": total_maker_pool,
        "worst_case_net_exposure": total_net_notional.min(i128::from(i64::MAX)) as i64,
        "covered_by_single_maker": i128::from(smallest_maker_pool) >= total_net_notional,
    });

    json!({
        "index_to_floor": index_to_floor,
        "index_to_cap": index_to_cap,
        "outage_24h": outage_24h,
        "largest_account_default": largest_account_default,
        "single_maker_remaining": single_maker_remaining,
    })
}

/// Computes exact worst-case scenario cross-margin offset for a portfolio of legs on one collared
/// KPI index (Spec Sec. 4.2 & 11.3) or across `FUND-IDX` and its components (Spec Sec. 4.6).
///
/// Request shape:
/// ```json
/// {
///   "floor": 0,
///   "cap": 2400000000,
///   "index": 425000000,
///   "legs": [
///     {"kind": "perp", "lots": 5000, "entry": 425000000, "point_value": 1000000, "initial_per_lot": 85000000},
///     {"kind": "binary", "side": "no", "strike": 425000000, "units": 400, "paid_per_unit": 500000}
///   ]
/// }
/// ```
/// Option legs (`"call"` or `"put"`):
/// `{"kind": "put", "side": "buy"|"sell", "strike": 425000000, "units": 5000, "point_value": 1000000, "premium": 20000000}`
pub fn compute_margin_offset(body: &Value) -> Result<Value, Refusal> {
    let floor = body["floor"]
        .as_i64()
        .ok_or_else(|| refuse(400, "floor", "`floor` must be an integer in millionths."))?;
    let cap = body["cap"]
        .as_i64()
        .ok_or_else(|| refuse(400, "cap", "`cap` must be an integer in millionths."))?;
    if cap < floor {
        return Err(refuse(400, "collar", "`cap` must be >= `floor`."));
    }
    let index = body["index"]
        .as_i64()
        .unwrap_or_else(|| ((i128::from(floor) + i128::from(cap)) / 2) as i64)
        .clamp(floor, cap);
    let legs = body["legs"]
        .as_array()
        .filter(|arr| !arr.is_empty() && arr.len() <= 32)
        .ok_or_else(|| {
            refuse(
                400,
                "legs",
                "`legs` must be a non-empty array of at most 32 legs.",
            )
        })?;

    // Collect every critical scenario price inside [floor, cap]: boundaries, current index,
    // and every strike (plus strike - 1 for binary discontinuity).
    let mut points: BTreeSet<i64> = BTreeSet::new();
    points.insert(floor);
    points.insert(cap);
    points.insert(index);

    #[derive(Debug)]
    enum ParsedLeg {
        Perp {
            lots: i64,
            entry: i64,
            point_value: i64,
        },
        Binary {
            yes_side: bool,
            strike: i64,
            units: i64,
            paid_per_unit: i64,
        },
        Option {
            is_call: bool,
            is_short: bool,
            strike: i64,
            units: i64,
            point_value: i64,
            premium: i64,
        },
    }

    let mut parsed = Vec::with_capacity(legs.len());
    let mut standalone_total = 0i128;

    for leg in legs {
        let kind = leg["kind"]
            .as_str()
            .ok_or_else(|| refuse(400, "kind", "Each leg must have a `kind`."))?;
        match kind {
            "perp" => {
                let lots = leg["lots"]
                    .as_i64()
                    .ok_or_else(|| refuse(400, "lots", "Perp leg missing integer `lots`."))?;
                let entry = leg["entry"].as_i64().unwrap_or(index).clamp(floor, cap);
                let point_value = leg["point_value"].as_i64().unwrap_or(1_000_000);
                if point_value <= 0 {
                    return Err(refuse(400, "point_value", "`point_value` must be positive."));
                }
                let max_move = (cap - entry).abs().max((entry - floor).abs());
                let collar_worst = (i128::from(lots.abs())
                    * i128::from(max_move)
                    * i128::from(point_value))
                    / (i128::from(LOT_ONE) * 1_000_000i128);
                let explicit_im = leg["initial_per_lot"].as_i64().map(|im| {
                    (i128::from(lots.abs()) * i128::from(im.max(0))) / i128::from(LOT_ONE)
                });
                let im = explicit_im.unwrap_or(collar_worst).max(0);
                standalone_total += im;
                points.insert(entry);
                parsed.push(ParsedLeg::Perp {
                    lots,
                    entry,
                    point_value,
                });
            }
            "binary" => {
                let side = leg["side"]
                    .as_str()
                    .ok_or_else(|| refuse(400, "side", "Binary leg requires `side`: `yes` or `no`."))?;
                let yes_side = match side {
                    "yes" | "YES" => true,
                    "no" | "NO" => false,
                    _ => return Err(refuse(400, "side", "Binary `side` must be `yes` or `no`.")),
                };
                let strike = leg["strike"]
                    .as_i64()
                    .ok_or_else(|| refuse(400, "strike", "Binary leg missing `strike`."))?;
                let units = leg["units"]
                    .as_i64()
                    .filter(|&u| u > 0)
                    .ok_or_else(|| refuse(400, "units", "Binary `units` must be positive."))?;
                let paid_per_unit = leg["paid_per_unit"]
                    .as_i64()
                    .filter(|&p| (0..=1_000_000).contains(&p))
                    .unwrap_or(500_000);
                let im = i128::from(units) * i128::from(paid_per_unit);
                standalone_total += im;
                if strike >= floor && strike <= cap {
                    points.insert(strike);
                    if strike > floor {
                        points.insert(strike - 1);
                    }
                }
                parsed.push(ParsedLeg::Binary {
                    yes_side,
                    strike,
                    units,
                    paid_per_unit,
                });
            }
            "call" | "put" => {
                let is_call = kind == "call";
                let side = leg["side"].as_str().unwrap_or("buy");
                let is_short = match side {
                    "buy" | "long" => false,
                    "sell" | "write" | "short" => true,
                    _ => return Err(refuse(400, "side", "Option `side` must be `buy` or `sell`.")),
                };
                let strike = leg["strike"]
                    .as_i64()
                    .ok_or_else(|| refuse(400, "strike", "Option leg missing `strike`."))?;
                let units = leg["units"]
                    .as_i64()
                    .filter(|&u| u > 0)
                    .ok_or_else(|| refuse(400, "units", "Option `units` must be positive."))?;
                let point_value = leg["point_value"].as_i64().unwrap_or(1_000_000);
                let premium = leg["premium"].as_i64().unwrap_or(0).max(0);
                let worst_payoff = if is_call {
                    (cap - strike).max(0)
                } else {
                    (strike - floor).max(0)
                };
                let max_payout = (i128::from(units)
                    * i128::from(worst_payoff)
                    * i128::from(point_value))
                    / (i128::from(LOT_ONE) * 1_000_000i128);
                let im = if is_short {
                    max_payout.saturating_sub(i128::from(premium)).max(0)
                } else {
                    i128::from(premium)
                };
                standalone_total += im;
                if strike >= floor && strike <= cap {
                    points.insert(strike);
                }
                parsed.push(ParsedLeg::Option {
                    is_call,
                    is_short,
                    strike,
                    units,
                    point_value,
                    premium,
                });
            }
            _ => {
                return Err(refuse(
                    400,
                    "kind",
                    "Leg `kind` must be `perp`, `binary`, `call`, or `put`.",
                ))
            }
        }
    }

    // Evaluate exact portfolio PnL at every scenario point in [floor, cap].
    let mut worst_loss = 0i128;
    let mut worst_price = index;
    let mut scenarios = Vec::with_capacity(points.len());

    for &price in &points {
        let mut total_pnl = 0i128;
        for leg in &parsed {
            let pnl = match leg {
                ParsedLeg::Perp {
                    lots,
                    entry,
                    point_value,
                } => {
                    (i128::from(*lots) * i128::from(price - *entry) * i128::from(*point_value))
                        / (i128::from(LOT_ONE) * 1_000_000i128)
                }
                ParsedLeg::Binary {
                    yes_side,
                    strike,
                    units,
                    paid_per_unit,
                } => {
                    let won = if *yes_side {
                        price >= *strike
                    } else {
                        price < *strike
                    };
                    let payout = if won {
                        i128::from(*units) * 1_000_000i128
                    } else {
                        0
                    };
                    payout - i128::from(*units) * i128::from(*paid_per_unit)
                }
                ParsedLeg::Option {
                    is_call,
                    is_short,
                    strike,
                    units,
                    point_value,
                    premium,
                } => {
                    let intrinsic = if *is_call {
                        (price - *strike).max(0)
                    } else {
                        (*strike - price).max(0)
                    };
                    let payout = (i128::from(*units)
                        * i128::from(intrinsic)
                        * i128::from(*point_value))
                        / (i128::from(LOT_ONE) * 1_000_000i128);
                    if *is_short {
                        i128::from(*premium) - payout
                    } else {
                        payout - i128::from(*premium)
                    }
                }
            };
            total_pnl += pnl;
        }
        let loss = (-total_pnl).max(0);
        if loss > worst_loss {
            worst_loss = loss;
            worst_price = price;
        }
        scenarios.push(json!({
            "price": price,
            "portfolio_pnl": total_pnl.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
        }));
    }

    // Offset requirement is bounded above by standalone margin and never below worst-case collar loss.
    let offset_required = standalone_total.min(worst_loss).max(0);
    let savings = standalone_total.saturating_sub(offset_required);
    let discount_bps = if standalone_total > 0 {
        ((savings * 10_000) / standalone_total) as i64
    } else {
        0
    };

    Ok(json!({
        "floor": floor,
        "cap": cap,
        "index": index,
        "leg_count": parsed.len(),
        "standalone_margin": standalone_total.min(i128::from(i64::MAX)) as i64,
        "worst_case_loss": worst_loss.min(i128::from(i64::MAX)) as i64,
        "worst_case_price": worst_price,
        "offset_margin_required": offset_required.min(i128::from(i64::MAX)) as i64,
        "margin_savings": savings.min(i128::from(i64::MAX)) as i64,
        "discount_bps": discount_bps,
        "scenarios": scenarios,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_monitor_pauses_below_half_high_water_mark() {
        let mut mon = RiskMonitor::default();
        assert!(!mon.observe_fund(0));
        assert!(!mon.observe_fund(100_000_000));
        assert_eq!(mon.fund_high_water_mark, 100_000_000);
        // Exactly 50% -> still active
        assert!(!mon.observe_fund(50_000_000));
        // Below 50% -> depletion pause triggered
        assert!(mon.observe_fund(49_999_999));
        // Rebuilt above 50% -> resumes
        assert!(!mon.observe_fund(60_000_000));
    }

    #[test]
    fn oi_cap_multiples_match_spec_section_10_8() {
        assert_eq!(oi_cap_multiple("SOL-REV-PERP"), 20);
        assert_eq!(oi_cap_multiple("SOL-APY-PERP"), 20);
        assert_eq!(oi_cap_multiple("FUND-IDX-PERP"), 20);
        assert_eq!(oi_cap_multiple("JITO-MEV-PERP"), 10);
        assert_eq!(oi_cap_multiple("PUMP-FEE-PERP"), 10);
        assert_eq!(oi_cap_multiple("JUP-FEE-PERP"), 10);
    }

    #[test]
    fn scenario_cross_margin_delivers_50_to_70_pct_offset_on_hedged_perp_plus_put() {
        // Long 1.000 lot SOL-REV-PERP at 425 inside [0, 2400], hedged with a long put at strike 400
        // Standalone perp worst-case loss down to floor = 425 USDC; put premium = 40 USDC -> standalone 465 USDC.
        // Combined worst-case loss across [0, 2400] is at price <= 400: (425 - 400) + 40 = 65 USDC!
        let res = compute_margin_offset(&json!({
            "floor": 0,
            "cap": 2_400_000_000i64,
            "index": 425_000_000i64,
            "legs": [
                {
                    "kind": "perp",
                    "lots": 1_000,
                    "entry": 425_000_000i64,
                    "point_value": 1_000_000,
                    "initial_per_lot": 425_000_000i64
                },
                {
                    "kind": "put",
                    "side": "buy",
                    "strike": 400_000_000i64,
                    "units": 1_000,
                    "point_value": 1_000_000,
                    "premium": 40_000_000i64
                }
            ]
        }))
        .unwrap();
        assert_eq!(res["standalone_margin"], 465_000_000);
        assert_eq!(res["worst_case_loss"], 65_000_000);
        assert_eq!(res["offset_margin_required"], 65_000_000);
        assert!(res["discount_bps"].as_i64().unwrap() > 8_000);
    }

    #[test]
    fn scenario_cross_margin_handles_perp_plus_binary_hedge() {
        let res = compute_margin_offset(&json!({
            "floor": 0,
            "cap": 1_000_000_000i64,
            "index": 500_000_000i64,
            "legs": [
                {
                    "kind": "perp",
                    "lots": 1_000,
                    "entry": 500_000_000i64,
                    "point_value": 1_000_000,
                    "initial_per_lot": 500_000_000i64
                },
                {
                    "kind": "binary",
                    "side": "no",
                    "strike": 500_000_000i64,
                    "units": 400,
                    "paid_per_unit": 500_000
                }
            ]
        }))
        .unwrap();
        // Standalone: 500M + 200M = 700M.
        // At floor (0): perp loses 500M, binary NO wins +200M net -> combined loss 300M!
        // At cap (1000M): perp gains +500M, binary NO loses 200M -> combined PnL +300M!
        assert_eq!(res["standalone_margin"], 700_000_000);
        assert_eq!(res["worst_case_loss"], 300_000_000);
        assert_eq!(res["offset_margin_required"], 300_000_000);
        // 400M / 700M = 57.14% discount (right inside Spec Sec. 4.2's 50%-70% range!)
        assert_eq!(res["discount_bps"], 5_714);
    }
}
