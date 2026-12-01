/-
  ConformanceMain
  Compiled native executable (`lake exe zkpi-conformance`) that evaluates the EXACT
  kernel-proved Lean 4 functions in `ZKPI.*` on golden cross-language test vectors from:
    - `tests/fixtures/collateral_cases.json` (879 cases across 19 kinds)
    - `tests/fixtures/zkpi/index_cases.json` (44 EMA series + 30 binaries + 20 levels)
    - `tests/fixtures/zkpi/slope_cases.json` (51 entries + 82 splits + 24 contracts)
    - `tests/fixtures/zkpi/fill_cases.json` (1,200 collared fill cases)
    - `tests/fixtures/fills/fill_cases.json` (980 uncollared fill cases)

  Protocol: one tab-separated command per line on stdin, one response line on stdout.
  This keeps the formal proof library (`ZKPI.*`) 100% pure (zero IO) while executing
  the exact proved functions directly against all 3,200+ Rust/Python reference vectors.
-/
import ZKPI

open ZKPI.Arithmetic
open ZKPI.Curve
open ZKPI.CurveExec
open ZKPI.Kpi
open ZKPI.Collateral
open ZKPI.MarkAndFunding
open ZKPI.IndexReplay

private def I64_MIN : Int := -9223372036854775808
private def I64_MAX : Int :=  9223372036854775807
private def I128_MIN : Int := -170141183460469231731687303715884105728
private def I128_MAX : Int :=  170141183460469231731687303715884105727

private def checkI64 (x : Int) : Except String Int :=
  if I64_MIN ≤ x && x ≤ I64_MAX then .ok x else .error "Overflow"

private def checkI128 (x : Int) : Except String Int :=
  if I128_MIN ≤ x && x ≤ I128_MAX then .ok x else .error "Overflow"

private def satAddI64 (a b : Int) : Int :=
  let s := a + b
  if s > I64_MAX then I64_MAX else if s < I64_MIN then I64_MIN else s

private def satSubI64 (a b : Int) : Int :=
  satAddI64 a (-b)

private def parseInt (s : String) : Int :=
  match s.toInt? with
  | some n => n
  | none => 0

private def parseOptInt (s : String) : Option Int :=
  if s == "none" then none else some (parseInt s)

private def parseBool (s : String) : Bool :=
  s == "1" || s == "true"

private def validateTerms (t : Terms) : Except String Unit :=
  if t.pointValue ≤ 0 ||
     t.maintenancePerLot ≤ 0 ||
     t.initialPerLot < t.maintenancePerLot ||
     t.penaltyPerLot < 0 || t.penaltyPerLot ≥ t.initialPerLot ||
     t.minCloseShare < 1 || t.minCloseShare > ZKPI.Collateral.RATIO_ONE ||
     t.minLeft < 0 then
    .error "BadTerms"
  else
    .ok ()

private def fmtFlows (f : Flows) : String :=
  s!"{f.fromTrader}\t{f.toTrader}\t{f.toPool}\t{f.toKeeper}\t{f.toInsurance}\t{f.fromInsurance}\t{f.makerBears}\t{f.unpaid}"

private def fmtPos (p? : Option Position) : String :=
  match p? with
  | none => "none"
  | some p => s!"some\t{p.lots}\t{p.entry}\t{p.margin}\t{p.fundingEntry}"

private def sortInts (xs : List Int) : List Int :=
  xs.toArray.qsort (· < ·) |>.toList

private def listGetD (xs : List Int) (i : Nat) : Int :=
  xs.getD i 0

private def handlePerLot (args : Array String) : Except String String := do
  let multiple := parseInt args[1]!
  let dailyMove := parseInt args[2]!
  let pointValue := parseInt args[3]!
  if multiple < 0 || dailyMove < 0 || pointValue ≤ 0 then throw "BadTerms"
  let prod ← checkI128 (multiple * dailyMove)
  let prod2 ← checkI128 (prod * pointValue)
  let v ← checkI64 (divCeil prod2 (ZKPI.Collateral.RATIO_ONE * ZKPI.Collateral.PRICE_ONE))
  return s!"ok\t{v}"

private def handleMark (args : Array String) : Except String String := do
  let reference := parseInt args[1]!
  let prev? := parseOptInt args[2]!
  let maxMove := parseInt args[3]!
  let count := (parseInt args[4]!).toNat
  if maxMove < 0 then throw "BadTerms"
  let mut all : List Int := [reference]
  for i in [:count] do
    all := parseInt args[5 + i]! :: all
  let sorted := sortInts all
  let n := sorted.length
  let mid := n / 2
  let median ←
    if n % 2 == 1 then
      checkI64 (listGetD sorted mid)
    else
      checkI64 (divFloor (listGetD sorted (mid - 1) + listGetD sorted mid) 2)
  let res :=
    match prev? with
    | none => median
    | some last =>
      let hi := satAddI64 last maxMove
      let lo := satSubI64 last maxMove
      if hi == last + maxMove && lo == last - maxMove then
        clampMark median (some last) maxMove
      else
        max lo (min hi median)
  return s!"ok\t{res}"

private def handleMarkOverRoll (args : Array String) : Except String String := do
  let prev? := parseOptInt args[1]!
  let roll := parseInt args[2]!
  match prev? with
  | none => return "ok\tnone"
  | some p =>
    let s := satAddI64 p roll
    let out :=
      if s == p + roll then
        (markOverRoll (some p) roll).getD 0
      else
        min (max s (-ZKPI.MarkAndFunding.MAX_PRICE)) ZKPI.MarkAndFunding.MAX_PRICE
    return s!"ok\t{out}"

private def mkPos (args : Array String) (off : Nat) : Position :=
  { lots := parseInt args[off]!
    entry := parseInt args[off + 1]!
    margin := parseInt args[off + 2]!
    fundingEntry := parseInt args[off + 3]! }

private def mkTerms (args : Array String) (off : Nat) : Terms :=
  { pointValue := parseInt args[off]!
    initialPerLot := parseInt args[off + 1]!
    maintenancePerLot := parseInt args[off + 2]!
    penaltyPerLot := parseInt args[off + 3]!
    minCloseShare := parseInt args[off + 4]!
    minLeft := parseInt args[off + 5]! }

private def checkPnlWide (lots entry fundingEntry price fundingNow pointValue : Int) : Except String Int := do
  let moved := (price - entry) - (fundingNow - fundingEntry)
  let p1 ← checkI128 (lots * moved)
  let _ ← checkI128 (p1 * pointValue)
  return pnl lots entry fundingEntry price fundingNow pointValue

private def checkReq (perLot lots : Int) : Except String Int := do
  let _ ← checkI128 (perLot * iabs lots)
  checkI64 (requirement perLot lots)

private def handleEquity (args : Array String) : Except String String := do
  let p := mkPos args 1
  let markVal := parseInt args[5]!
  let fundingNow := parseInt args[6]!
  let t := mkTerms args 7
  let _ ← checkPnlWide p.lots p.entry p.fundingEntry markVal fundingNow t.pointValue
  let eqVal := equity p markVal fundingNow t
  let eq64 ← checkI64 eqVal
  let req ← checkReq t.maintenancePerLot p.lots
  let liq := decide (eqVal < req)
  return s!"ok\t{eq64}\t{if liq then 1 else 0}"

private def handleIncrease (args : Array String) : Except String String := do
  let hasPos := parseBool args[1]!
  let p := mkPos args 2
  let lots := parseInt args[6]!
  let price := parseInt args[7]!
  let markVal := parseInt args[8]!
  let fundingNow := parseInt args[9]!
  let t := mkTerms args 10
  validateTerms t
  if lots == 0 then throw "BadSize"
  if hasPos && ((p.lots > 0) != (lots > 0)) then throw "BadSize"
  let posted ← checkReq t.initialPerLot lots
  if !hasPos then
    let (opened, flows) := openPos lots price fundingNow t
    let _ ← checkI64 opened.lots
    let _ ← checkI64 opened.margin
    let _ ← checkI64 flows.fromTrader
    return s!"ok\t{fmtPos (some opened)}\t{fmtFlows flows}"
  else
    let _ ← checkPnlWide p.lots p.entry p.fundingEntry markVal fundingNow t.pointValue
    let eqVal := equity p markVal fundingNow t
    let maint ← checkReq t.maintenancePerLot p.lots
    if eqVal < maint then throw "Undercollateralised"
    let funding ← checkPnlWide p.lots p.entry p.fundingEntry p.entry fundingNow t.pointValue
    if p.margin + funding < 0 then throw "Undercollateralised"
    let _ ← checkI128 (iabs p.lots * p.entry)
    let _ ← checkI128 (iabs lots * price)
    let (added, flows) := addToPos p lots price fundingNow t
    let _ ← checkI64 added.lots
    let _ ← checkI64 added.entry
    let _ ← checkI64 added.margin
    let _ ← checkI64 flows.toPool
    let _ ← checkI64 posted
    return s!"ok\t{fmtPos (some added)}\t{fmtFlows flows}"

private def checkFlowsI64 (f : Flows) : Except String Unit := do
  let _ ← checkI64 f.fromTrader
  let _ ← checkI64 f.toTrader
  let _ ← checkI64 f.toPool
  let _ ← checkI64 f.toKeeper
  let _ ← checkI64 f.toInsurance
  let _ ← checkI64 f.fromInsurance
  let _ ← checkI64 f.makerBears
  let _ ← checkI64 f.unpaid
  return ()

private def handleDecrease (args : Array String) : Except String String := do
  let p := mkPos args 1
  let closed := parseInt args[5]!
  let price := parseInt args[6]!
  let fundingNow := parseInt args[7]!
  let fund := parseInt args[8]!
  let t := mkTerms args 9
  validateTerms t
  let size := iabs p.lots
  if closed ≤ 0 || closed > size || fund < 0 then throw "BadSize"
  let sign : Int := if p.lots > 0 then 1 else -1
  let gained ← checkPnlWide (sign * closed) p.entry p.fundingEntry price fundingNow t.pointValue
  let funding ← checkPnlWide (sign * (size - closed)) p.entry p.fundingEntry p.entry fundingNow t.pointValue
  let (restMargin, flows) := decreaseFlows p.margin closed size gained funding fund
  checkFlowsI64 flows
  let after? : Option Position ←
    if closed == size then pure none
    else
      let m ← checkI64 restMargin
      pure (some { lots := sign * (size - closed), entry := p.entry, margin := m, fundingEntry := fundingNow })
  return s!"ok\t{fmtPos after?}\t{fmtFlows flows}"

private def handleRemoveMargin (args : Array String) : Except String String := do
  let p := mkPos args 1
  let removed := parseInt args[5]!
  let markVal := parseInt args[6]!
  let fundingNow := parseInt args[7]!
  let t := mkTerms args 8
  validateTerms t
  if removed ≤ 0 then throw "BadSize"
  let needed ← checkReq t.initialPerLot p.lots
  let _ ← checkPnlWide p.lots p.entry p.fundingEntry markVal fundingNow t.pointValue
  let eqVal := equity p markVal fundingNow t
  if p.margin - removed < needed || eqVal - removed < needed then
    throw "Undercollateralised"
  let (after, flows) := removeMarginPos p removed
  let _ ← checkI64 after.margin
  checkFlowsI64 flows
  return s!"ok\t{fmtPos (some after)}\t{fmtFlows flows}"

private def handleLiquidate (args : Array String) : Except String String := do
  let p := mkPos args 1
  let markVal := parseInt args[5]!
  let exitPrice := parseInt args[6]!
  let fundingNow := parseInt args[7]!
  let fund := parseInt args[8]!
  let t := mkTerms args 9
  if fund < 0 then throw "BadSize"
  validateTerms t
  let _ ← checkPnlWide p.lots p.entry p.fundingEntry markVal fundingNow t.pointValue
  let _ ← checkReq t.maintenancePerLot p.lots
  match trySizeToClose p markVal fundingNow t with
  | none => throw "Healthy"
  | some closed =>
    let closed64 ← checkI64 closed
    let size := iabs p.lots
    let sign : Int := if p.lots > 0 then 1 else -1
    let gained ← checkPnlWide (sign * closed64) p.entry p.fundingEntry exitPrice fundingNow t.pointValue
    let funding ← checkPnlWide (sign * (size - closed64)) p.entry p.fundingEntry p.entry fundingNow t.pointValue
    let penReq ← checkReq t.penaltyPerLot closed64
    let (restMargin, flows) := liquidateFlows p.margin closed64 size gained funding penReq fund
    checkFlowsI64 flows
    let after? : Option Position ←
      if closed64 == size then pure none
      else
        let m ← checkI64 restMargin
        pure (some { lots := sign * (size - closed64), entry := p.entry, margin := m, fundingEntry := fundingNow })
    return s!"ok\t{fmtPos after?}\t{fmtFlows flows}\t{closed64}"

private def handleCover (args : Array String) : Except String String := do
  let inventory := parseInt args[1]!
  let netLots := parseInt args[2]!
  let basisTotal := parseInt args[3]!
  let markVal := parseInt args[4]!
  let t := mkTerms args 5
  validateTerms t
  let nm ← checkI128 (netLots * markVal)
  let aheadVal ← checkI128 (nm - basisTotal)
  let prod ← checkI128 (aheadVal * t.pointValue)
  let owedVal ← checkI64 (max 0 (divCeil prod ZKPI.Collateral.VALUE_ONE))
  let initReq ← checkReq t.initialPerLot inventory
  let maintReq ← checkReq t.maintenancePerLot inventory
  let reqTotal ← checkI64 (initReq + owedVal)
  let floorTotal ← checkI64 (maintReq + owedVal)
  return s!"ok\t{owedVal}\t{reqTotal}\t{floorTotal}"

private def handleReduce (args : Array String) : Except String String := do
  let p := mkPos args 1
  let markVal := parseInt args[5]!
  let fundingNow := parseInt args[6]!
  let pool := parseInt args[7]!
  let fund := parseInt args[8]!
  let owedTotal := parseInt args[9]!
  let t := mkTerms args 10
  validateTerms t
  if pool < 0 || fund < 0 then throw "BadSize"
  let gained ← checkPnlWide p.lots p.entry p.fundingEntry markVal fundingNow t.pointValue
  if gained ≤ 0 then throw "NotWinner"
  let flows := reduceFlows p.margin gained pool fund owedTotal
  checkFlowsI64 flows
  return s!"ok\t{fmtFlows flows}"

private def handleFunding (args : Array String) : Except String String := do
  let index := parseInt args[1]!
  let lastDay := (parseInt args[2]!).toNat
  let day := (parseInt args[3]!).toNat
  let roll := parseInt args[4]!
  let netLots := parseInt args[5]!
  let scale := parseInt args[6]!
  let cap := parseInt args[7]!
  if day ≤ lastDay then throw "NotDue"
  if scale ≤ 0 || cap < 0 then throw "BadTerms"
  let sk ← checkI64 (skew netLots scale cap)
  let rate ← checkI64 (roll + sk)
  let _ ← checkI64 (index + rate)
  match applyFunding index lastDay day roll netLots scale cap with
  | none => throw "NotDue"
  | some (idx', d') => return s!"ok\t{sk}\t{idx'}\t{d'}"

private def handleRevenueShare (args : Array String) : Except String String := do
  let rev := parseInt args[1]!
  let fund := parseInt args[2]!
  let target := parseInt args[3]!
  let share := parseInt args[4]!
  let shareAbove := parseInt args[5]!
  if rev < 0 || fund < 0 || target < 0 ||
     share < 0 || share > ZKPI.Collateral.RATIO_ONE ||
     shareAbove < 0 || shareAbove > ZKPI.Collateral.RATIO_ONE then
    throw "BadTerms"
  let v ← checkI64 (revenueShare rev fund target share shareAbove)
  return s!"ok\t{v}"

private def handleAhead (args : Array String) : Except String String := do
  let hasPos := parseBool args[1]!
  if !hasPos then return "ok\t0"
  let p := mkPos args 2
  let markVal := parseInt args[6]!
  let fundingNow := parseInt args[7]!
  let pointValue := parseInt args[8]!
  let moved := (markVal - p.entry) - (fundingNow - p.fundingEntry)
  let p1 ← checkI128 (p.lots * moved)
  let _ ← checkI128 (p1 * pointValue)
  return s!"ok\t{aheadOf p.lots p.entry p.fundingEntry markVal fundingNow pointValue}"

private def handleAheadMoved (args : Array String) : Except String String := do
  let netLots := parseInt args[1]!
  let mb := parseInt args[2]!
  let ma := parseInt args[3]!
  let fb := parseInt args[4]!
  let fa := parseInt args[5]!
  let pv := parseInt args[6]!
  let moved := (ma - mb) - (fa - fb)
  let p1 ← checkI128 (netLots * moved)
  let _ ← checkI128 (p1 * pv)
  return s!"ok\t{aheadMoved netLots mb ma fb fa pv}"

private def handlePoolValue (args : Array String) : Except String String := do
  let pool := parseInt args[1]!
  let aheadTotal := parseInt args[2]!
  let b ← checkI64 (poolValue pool aheadTotal true)
  let s ← checkI64 (poolValue pool aheadTotal false)
  return s!"ok\t{b}\t{s}"

private def handleVaultOpen (args : Array String) : Except String String := do
  let pool := parseInt args[1]!
  let aheadTotal := parseInt args[2]!
  let v ← checkI64 (poolValue pool aheadTotal false)
  if v ≤ 0 then throw "VaultEmpty"
  return s!"ok\t{v}"

private def handleVaultDeposit (args : Array String) : Except String String := do
  let deposit := parseInt args[1]!
  let pool := parseInt args[2]!
  let aheadTotal := parseInt args[3]!
  let totalShares := parseInt args[4]!
  let tierHeld := parseInt args[5]!
  let tierCap := parseInt args[6]!
  if deposit ≤ 0 || totalShares < 0 || tierHeld < 0 then throw "BadSize"
  if tierHeld + deposit > tierCap then throw "TierFull"
  let value ← checkI64 (poolValue pool aheadTotal true)
  if totalShares == 0 then
    if value < 0 then throw "VaultEmpty"
    return s!"ok\t{deposit}"
  if value ≤ 0 then throw "VaultEmpty"
  let prod ← checkI128 (deposit * totalShares)
  let shares ← checkI64 (divFloor prod value)
  if shares == 0 then throw "TooSmall"
  return s!"ok\t{shares}"

private def handleVaultWithdraw (args : Array String) : Except String String := do
  let shares := parseInt args[1]!
  let heldShares := parseInt args[2]!
  let cost := parseInt args[3]!
  let pool := parseInt args[4]!
  let aheadTotal := parseInt args[5]!
  let totalShares := parseInt args[6]!
  let depositorShare := parseInt args[7]!
  let required := parseInt args[8]!
  if shares ≤ 0 || shares > heldShares || heldShares > totalShares ||
     cost < 0 || pool < 0 || required < 0 then throw "BadSize"
  if depositorShare < 0 || depositorShare > ZKPI.Collateral.RATIO_ONE then throw "BadTerms"
  let value ← checkI64 (poolValue pool aheadTotal false)
  if value ≤ 0 then throw "VaultEmpty"
  let w := makerWithdraw shares heldShares cost pool value totalShares depositorShare
  let paid ← checkI64 w.paid
  if paid == 0 then throw "TooSmall"
  if !(paid > 0 && paid ≤ pool && pool - paid ≥ required) then throw "PoolShort"
  let costOut ← checkI64 w.costOut
  let toDep ← checkI64 w.toDepositor
  let toTr ← checkI64 w.toTreasury
  return s!"ok\t{paid}\t{costOut}\t{toDep}\t{toTr}"

private def handleVaultLock (args : Array String) : Except String String := do
  let unlock := parseInt args[1]!
  let now := parseInt args[2]!
  let lockup := parseInt args[3]!
  let admitted := parseBool args[4]!
  if lockup < 0 then throw "BadTerms"
  let _ ← checkI64 (now + lockup)
  let u := unlockAfter unlock now lockup
  let lk := isLocked unlock now admitted
  return s!"ok\t{u}\t{if lk then 1 else 0}"

private def handleEmaStep (args : Array String) : Except String String := do
  let avg? := parseOptInt args[1]!
  let obs := parseInt args[2]!
  let steps := parseInt args[3]!
  let fl := parseInt args[4]!
  let cp := parseInt args[5]!
  let avg' := emaStep avg? obs steps
  let idx' := hold fl cp avg'
  return s!"ok\t{avg'}\t{idx'}"

private def handleKpiOutcome (args : Array String) : Except String String := do
  let levelCount := (parseInt args[1]!).toNat
  let l0 := parseInt args[2]!
  let l1 := parseInt args[3]!
  let obsCount := (parseInt args[4]!).toNat
  let mut obs : List Int := []
  for i in [:obsCount] do
    obs := obs ++ [parseInt args[5 + i]!]
  let total := collectSum obs
  let out := contractOutcome total l0 l1 levelCount
  return s!"ok\t{total}\t{out}"

private def handleKpiLevel (args : Array String) : Except String String := do
  let epochs := (parseInt args[1]!).toNat
  let count := (parseInt args[2]!).toNat
  let mut obs : Array Int := #[]
  for i in [:count] do
    obs := obs.push (parseInt args[3 + i]!)
  let numSums := count - epochs + 1
  let mut sums : List Int := []
  for start in [:numSums] do
    let mut slice : List Int := []
    for j in [:epochs] do
      slice := slice ++ [obs[start + j]!]
    sums := sums ++ [collectSum slice]
  let sorted := sortInts sums
  let mid := numSums / 2
  let med :=
    if numSums % 2 == 1 then
      listGetD sorted mid
    else
      divFloor (listGetD sorted (mid - 1) + listGetD sorted mid) 2
  return s!"ok\t{med}"

private def handleEnterAs (args : Array String) : Except String String := do
  let kind := if parseInt args[1]! == 1 then Kind.slope else Kind.levels
  let units := parseInt args[2]!
  let price := parseInt args[3]!
  let feeBps := parseInt args[4]!
  let e := enterAs kind units price feeBps
  return s!"ok\t{e.taker}\t{e.maker}\t{e.fee}"

private def handleSlopeSplit (args : Array String) : Except String String := do
  let units := parseInt args[1]!
  let value := parseInt args[2]!
  let low := parseInt args[3]!
  let high := parseInt args[4]!
  let s := slopeSplit units value low high
  return s!"ok\t{s.high}\t{s.low}"

private def handleQuoteFill (args : Array String) : Except String String := do
  let fl? := parseOptInt args[5]!
  let cp? := parseOptInt args[6]!
  let fair := parseInt args[7]!
  -- Collar check for markets with a cap (`Settings::holds`)
  match cp? with
  | some cp =>
    if fair > cp then return "ok\tnone"
    match fl? with
    | some fl => if fair < fl then return "ok\tnone"
    | none => pure ()
  | none => pure ()
  let m : MarketParams := {
    convexInventory := parseInt args[1]!
    slotCap := parseInt args[2]!
    surge := parseInt args[3]!
    maxInventory := parseInt args[4]!
    floor? := fl?
    cap? := cp?
    fair := fair
    halfSpread := parseInt args[8]!
    slope := parseInt args[9]!
    inventory := parseInt args[10]!
    slotFlow := 0
    slotExposure := 0
    paused := false
  }
  let isBuy := parseBool args[11]!
  let lots := parseInt args[12]!
  match quoteFill m isBuy lots none 1 1 false with
  | none => return "ok\tnone"
  | some res => return s!"ok\tsome\t{res.lots}\t{res.refused}\t{res.price}"

private def dispatch (line : String) : String :=
  let args := (line.splitOn "\t").toArray
  if args.size == 0 then ""
  else
    let res : Except String String :=
      match args[0]! with
      | "per_lot" => handlePerLot args
      | "mark" => handleMark args
      | "mark_over_roll" => handleMarkOverRoll args
      | "equity" => handleEquity args
      | "increase" => handleIncrease args
      | "decrease" => handleDecrease args
      | "remove_margin" => handleRemoveMargin args
      | "liquidate" => handleLiquidate args
      | "cover" => handleCover args
      | "reduce" => handleReduce args
      | "funding" => handleFunding args
      | "revenue_share" => handleRevenueShare args
      | "ahead" => handleAhead args
      | "ahead_moved" => handleAheadMoved args
      | "pool_value" => handlePoolValue args
      | "vault_open" => handleVaultOpen args
      | "vault_deposit" => handleVaultDeposit args
      | "vault_withdraw" => handleVaultWithdraw args
      | "vault_lock" => handleVaultLock args
      | "ema_step" => handleEmaStep args
      | "kpi_outcome" => handleKpiOutcome args
      | "kpi_level" => handleKpiLevel args
      | "enter_as" => handleEnterAs args
      | "slope_split" => handleSlopeSplit args
      | "quote_fill" => handleQuoteFill args
      | other => .error s!"UnknownCmd:{other}"
    match res with
    | .ok s => s
    | .error e => s!"err\t{e}"

partial def loop (stdin : IO.FS.Stream) (stdout : IO.FS.Stream) : IO Unit := do
  let line ← stdin.getLine
  if line.isEmpty then
    return
  let trimmed := line.trimAscii.toString
  if !trimmed.isEmpty then
    stdout.putStrLn (dispatch trimmed)
    stdout.flush
  loop stdin stdout

def main : IO Unit := do
  let stdin ← IO.getStdin
  let stdout ← IO.getStdout
  loop stdin stdout
