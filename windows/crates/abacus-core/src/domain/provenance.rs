use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::domain::budget::BudgetStatus;
use crate::domain::change_plan::LedgerSnapshot;
use crate::domain::funds::{
    compute_all_lot_remainings, BudgetId, FundLot, LotId, LotMovement, LotMovementKind,
    OperationId, Pool, PoolId,
};
use crate::domain::money::Money;
use crate::domain::settlement::SettlementDirection;
use crate::errors::{codes, CoreError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RecoveryScope {
    TransferOperation {
        operation_id: OperationId,
    },
    RootLots {
        root_lot_ids: Vec<LotId>,
    },
    BudgetSettlement {
        budget_id: BudgetId,
        lifecycle_generation: u32,
    },
    PoolLotsOutflows {
        root_lot_ids: Vec<LotId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryRequest {
    pub target_pool_id: PoolId,
    pub scope: RecoveryScope,
    pub requested_amount: Option<Money>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SameOriginRecoveryLeg {
    pub lot_id: LotId,
    pub pool_id: PoolId,
    pub hop_depth: u32,
    pub available_amount: Money,
    pub planned_amount: Money,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivingPoolShortfall {
    pub pool_id: PoolId,
    pub consumed_amount: Money,
    pub deficit_absorbed_amount: Money,
    pub total_shortfall: Money,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementCandidateLot {
    pub lot_id: LotId,
    pub pool_id: PoolId,
    pub origin_operation_id: OperationId,
    pub created_order: i64,
    pub created_at: i64,
    pub available_amount: Money,
    pub is_from_shortfall_pool: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementSelection {
    pub lot_id: LotId,
    pub amount: Money,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceTraceNode {
    pub lot_id: LotId,
    pub parent_lot_id: Option<LotId>,
    pub pool_id: PoolId,
    pub hop_depth: u32,
    pub initial_amount: Money,
    pub remaining_amount: Money,
    pub net_consumed_amount: Money,
    pub transferred_out_amount: Money,
    pub returned_to_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAnalysis {
    pub target_pool_id: PoolId,
    pub original_outflow: Money,
    pub already_returned_to_target: Money,
    pub outstanding_outflow: Money,
    pub requested_amount: Money,
    pub same_origin_available_total: Money,
    pub same_origin_planned_total: Money,
    pub shortfall_amount: Money,
    pub same_origin_legs: Vec<SameOriginRecoveryLeg>,
    pub receiving_shortfalls: Vec<ReceivingPoolShortfall>,
    pub replacement_candidates: Vec<ReplacementCandidateLot>,
    pub max_replacement_available: Money,
    pub max_recoverable_amount: Money,
    pub is_feasible: bool,
    pub requires_replacement_selection: bool,
    pub trace_nodes: Vec<ProvenanceTraceNode>,
}

/// Validates that `parent_lot_id` and `source_movement_id` form strict DAGs with
/// monotonic lot provenance ordering (`parent.created_order < child.created_order`
/// and `parent.created_at <= child.created_at`).
pub fn validate_provenance_dag(
    lots: &[FundLot],
    movements: &[LotMovement],
) -> Result<(), CoreError> {
    let mut lot_by_id: HashMap<&str, &FundLot> = HashMap::with_capacity(lots.len());
    for lot in lots {
        lot_by_id.insert(lot.id.as_str(), lot);
    }

    for lot in lots {
        if let Some(parent_id) = lot.parent_lot_id.as_deref() {
            if parent_id == lot.id {
                return Err(CoreError::invariant(
                    codes::PROVENANCE_CYCLE,
                    format!("fund_lot '{}' has self-referencing parent_lot_id", lot.id),
                ));
            }
            let parent = lot_by_id.get(parent_id).ok_or_else(|| {
                CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "fund_lot '{}' references missing parent_lot_id '{parent_id}'",
                        lot.id
                    ),
                )
            })?;
            if parent.created_order >= lot.created_order || parent.created_at > lot.created_at {
                return Err(CoreError::invariant(
                    codes::PROVENANCE_CYCLE,
                    format!(
                        "fund_lot '{}' (order={}, at={}) breaks monotonic order after parent '{}' (order={}, at={})",
                        lot.id,
                        lot.created_order,
                        lot.created_at,
                        parent.id,
                        parent.created_order,
                        parent.created_at
                    ),
                ));
            }
        }
    }

    // Three-color cycle detection on lot parent chains (0=unvisited, 1=visiting, 2=done).
    let mut lot_state: HashMap<&str, u8> = HashMap::with_capacity(lots.len());
    for lot in lots {
        if lot_state.get(lot.id.as_str()).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut path: Vec<&str> = Vec::new();
        let mut curr = lot.id.as_str();
        loop {
            match lot_state.get(curr).copied().unwrap_or(0) {
                2 => break,
                1 => {
                    return Err(CoreError::invariant(
                        codes::PROVENANCE_CYCLE,
                        format!("cycle detected in fund_lot parent chain at '{curr}'"),
                    ));
                }
                _ => {
                    lot_state.insert(curr, 1);
                    path.push(curr);
                    match lot_by_id.get(curr).and_then(|l| l.parent_lot_id.as_deref()) {
                        Some(parent_id) => curr = parent_id,
                        None => break,
                    }
                }
            }
        }
        for id in path {
            lot_state.insert(id, 2);
        }
    }

    // Check movement source_movement_id existence and acyclicity.
    let mut mv_by_id: HashMap<&str, &LotMovement> = HashMap::with_capacity(movements.len());
    for mv in movements {
        mv_by_id.insert(mv.id.as_str(), mv);
    }
    for mv in movements {
        if let Some(src_id) = mv.source_movement_id.as_deref() {
            if src_id == mv.id {
                return Err(CoreError::invariant(
                    codes::PROVENANCE_CYCLE,
                    format!(
                        "lot_movement '{}' has self-referencing source_movement_id",
                        mv.id
                    ),
                ));
            }
            if !mv_by_id.contains_key(src_id) {
                return Err(CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!(
                        "lot_movement '{}' references missing source_movement_id '{src_id}'",
                        mv.id
                    ),
                ));
            }
        }
    }

    let mut mv_state: HashMap<&str, u8> = HashMap::with_capacity(movements.len());
    for mv in movements {
        if mv_state.get(mv.id.as_str()).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut path: Vec<&str> = Vec::new();
        let mut curr = mv.id.as_str();
        loop {
            match mv_state.get(curr).copied().unwrap_or(0) {
                2 => break,
                1 => {
                    return Err(CoreError::invariant(
                        codes::PROVENANCE_CYCLE,
                        format!(
                            "cycle detected in lot_movement source_movement_id chain at '{curr}'"
                        ),
                    ));
                }
                _ => {
                    mv_state.insert(curr, 1);
                    path.push(curr);
                    match mv_by_id
                        .get(curr)
                        .and_then(|m| m.source_movement_id.as_deref())
                    {
                        Some(src_id) => curr = src_id,
                        None => break,
                    }
                }
            }
        }
        for id in path {
            mv_state.insert(id, 2);
        }
    }

    Ok(())
}

/// Pure provenance resolver performing cycle-safe multi-hop BFS over `fund_lots` and `lot_movements`.
pub struct ProvenanceResolver;

impl ProvenanceResolver {
    pub fn analyze_recovery(
        snapshot: &LedgerSnapshot,
        request: &RecoveryRequest,
    ) -> Result<RecoveryAnalysis, CoreError> {
        let pool_by_id: HashMap<&str, &Pool> =
            snapshot.pools.iter().map(|p| (p.id.as_str(), p)).collect();
        let deleted_budget_ids: HashSet<&str> = snapshot
            .budgets
            .iter()
            .filter(|b| b.status == BudgetStatus::Deleted)
            .map(|b| b.id.as_str())
            .collect();

        let is_pool_deleted = |pool_id: &str| -> bool {
            pool_by_id
                .get(pool_id)
                .and_then(|p| p.budget_id.as_deref())
                .is_some_and(|bid| deleted_budget_ids.contains(bid))
        };

        let target_pool = pool_by_id
            .get(request.target_pool_id.as_str())
            .ok_or_else(|| {
                CoreError::validation(
                    codes::POOL_NOT_FOUND,
                    format!("target pool '{}' not found", request.target_pool_id),
                )
            })?;
        if is_pool_deleted(&target_pool.id) {
            return Err(CoreError::validation(
                codes::BUDGET_DELETED,
                format!(
                    "target pool '{}' belongs to a deleted budget",
                    target_pool.id
                ),
            ));
        }

        validate_provenance_dag(&snapshot.fund_lots, &snapshot.lot_movements)?;

        let lot_by_id: HashMap<&str, &FundLot> = snapshot
            .fund_lots
            .iter()
            .map(|l| (l.id.as_str(), l))
            .collect();
        let lot_remainings =
            compute_all_lot_remainings(&snapshot.fund_lots, &snapshot.lot_movements)?;

        // Single-pass movement indexes
        let mut net_consumed_by_lot: HashMap<&str, Money> = HashMap::new();
        let mut transferred_out_amount_by_lot: HashMap<&str, Money> = HashMap::new();
        let mut transfer_out_mvs_by_lot: HashMap<&str, Vec<&LotMovement>> = HashMap::new();
        let mut dest_mvs_by_source_mv: HashMap<&str, Vec<&LotMovement>> = HashMap::new();

        for mv in &snapshot.lot_movements {
            if let Some(lot_id) = mv.lot_id.as_deref() {
                match mv.kind {
                    LotMovementKind::Consume => {
                        let entry = net_consumed_by_lot.entry(lot_id).or_insert(Money::ZERO);
                        *entry = entry.checked_add(mv.amount)?;
                    }
                    LotMovementKind::Release => {
                        let entry = net_consumed_by_lot.entry(lot_id).or_insert(Money::ZERO);
                        *entry = entry.checked_sub(mv.amount)?;
                    }
                    LotMovementKind::TransferOut => {
                        let entry = transferred_out_amount_by_lot
                            .entry(lot_id)
                            .or_insert(Money::ZERO);
                        *entry = entry.checked_add(mv.amount)?;
                        transfer_out_mvs_by_lot.entry(lot_id).or_default().push(mv);
                    }
                    _ => {}
                }
            }
            if matches!(
                mv.kind,
                LotMovementKind::TransferIn | LotMovementKind::Compensate
            ) {
                if let Some(src_id) = mv.source_movement_id.as_deref() {
                    dest_mvs_by_source_mv.entry(src_id).or_default().push(mv);
                }
            }
        }

        let mut queue: VecDeque<(&str, Option<&str>, u32)> = VecDeque::new();
        let mut visited_lots: HashSet<&str> = HashSet::new();
        let mut counted_return_movement_ids: HashSet<&str> = HashSet::new();
        let mut original_outflow = Money::ZERO;
        let mut already_returned_to_target = Money::ZERO;
        let mut consumed_by_pool: BTreeMap<String, Money> = BTreeMap::new();
        let mut deficit_absorbed_by_pool: BTreeMap<String, Money> = BTreeMap::new();

        match &request.scope {
            RecoveryScope::TransferOperation { operation_id } => {
                let starting_outs: Vec<&LotMovement> = snapshot
                    .lot_movements
                    .iter()
                    .filter(|mv| {
                        mv.operation_id == *operation_id
                            && mv.pool_id == request.target_pool_id
                            && mv.kind == LotMovementKind::TransferOut
                    })
                    .collect();
                if starting_outs.is_empty() {
                    return Err(CoreError::validation(
                        codes::OPERATION_NOT_FOUND,
                        format!(
                            "no transferOut movement found for operation '{operation_id}' from pool '{}'",
                            request.target_pool_id
                        ),
                    ));
                }
                for out_mv in starting_outs {
                    original_outflow = original_outflow.checked_add(out_mv.amount)?;
                    if let Some(dests) = dest_mvs_by_source_mv.get(out_mv.id.as_str()) {
                        for dest in dests {
                            match dest.kind {
                                LotMovementKind::TransferIn => {
                                    let child_id = dest.lot_id.as_deref().ok_or_else(|| {
                                        CoreError::invariant(
                                            codes::INVARIANT_VIOLATION,
                                            format!(
                                                "transferIn movement '{}' missing lot_id",
                                                dest.id
                                            ),
                                        )
                                    })?;
                                    if !visited_lots.insert(child_id) {
                                        return Err(CoreError::invariant(
                                            codes::PROVENANCE_CYCLE,
                                            format!(
                                                "cycle detected visiting transferred lot '{child_id}'"
                                            ),
                                        ));
                                    }
                                    queue.push_back((child_id, Some(dest.id.as_str()), 1));
                                }
                                LotMovementKind::Compensate => {
                                    if dest.pool_id == request.target_pool_id {
                                        counted_return_movement_ids.insert(dest.id.as_str());
                                        already_returned_to_target =
                                            already_returned_to_target.checked_add(dest.amount)?;
                                    } else {
                                        let entry = deficit_absorbed_by_pool
                                            .entry(dest.pool_id.clone())
                                            .or_insert(Money::ZERO);
                                        *entry = entry.checked_add(dest.amount)?;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            RecoveryScope::RootLots { root_lot_ids } => {
                if root_lot_ids.is_empty() {
                    return Err(CoreError::validation(
                        codes::INVALID_AMOUNT,
                        "root_lot_ids must not be empty",
                    ));
                }
                let mut seen_roots = HashSet::with_capacity(root_lot_ids.len());
                for root_id in root_lot_ids {
                    if !seen_roots.insert(root_id.as_str()) {
                        continue;
                    }
                    let root_lot = lot_by_id.get(root_id.as_str()).ok_or_else(|| {
                        CoreError::invariant(
                            codes::INVARIANT_VIOLATION,
                            format!("root lot '{root_id}' not found"),
                        )
                    })?;
                    original_outflow = original_outflow.checked_add(root_lot.initial_amount)?;
                    if !visited_lots.insert(root_lot.id.as_str()) {
                        return Err(CoreError::invariant(
                            codes::PROVENANCE_CYCLE,
                            format!("cycle detected at root lot '{}'", root_lot.id),
                        ));
                    }
                    queue.push_back((root_lot.id.as_str(), None, 1));
                }
            }
            RecoveryScope::BudgetSettlement {
                budget_id,
                lifecycle_generation,
            } => {
                let mut outflow_ops: HashSet<&str> = HashSet::new();
                for link in &snapshot.settlement_operation_links {
                    if link.budget_id == *budget_id
                        && link.lifecycle_generation == *lifecycle_generation
                        && link.direction == SettlementDirection::Outflow
                    {
                        outflow_ops.insert(link.operation_id.as_str());
                    }
                }
                if !outflow_ops.is_empty() {
                    let mut starting_outs: Vec<&LotMovement> = snapshot
                        .lot_movements
                        .iter()
                        .filter(|mv| {
                            outflow_ops.contains(mv.operation_id.as_str())
                                && mv.pool_id == request.target_pool_id
                                && mv.kind == LotMovementKind::TransferOut
                        })
                        .collect();
                    starting_outs.sort_by(|a, b| a.id.cmp(&b.id));
                    for out_mv in starting_outs {
                        original_outflow = original_outflow.checked_add(out_mv.amount)?;
                        if let Some(dests) = dest_mvs_by_source_mv.get(out_mv.id.as_str()) {
                            for dest in dests {
                                match dest.kind {
                                    LotMovementKind::TransferIn => {
                                        let child_id = dest.lot_id.as_deref().ok_or_else(|| {
                                            CoreError::invariant(
                                                codes::INVARIANT_VIOLATION,
                                                format!(
                                                    "transferIn movement '{}' missing lot_id",
                                                    dest.id
                                                ),
                                            )
                                        })?;
                                        if !visited_lots.insert(child_id) {
                                            return Err(CoreError::invariant(
                                                codes::PROVENANCE_CYCLE,
                                                format!(
                                                    "cycle detected visiting transferred lot '{child_id}'"
                                                ),
                                            ));
                                        }
                                        queue.push_back((child_id, Some(dest.id.as_str()), 1));
                                    }
                                    LotMovementKind::Compensate => {
                                        if dest.pool_id == request.target_pool_id {
                                            counted_return_movement_ids.insert(dest.id.as_str());
                                            already_returned_to_target = already_returned_to_target
                                                .checked_add(dest.amount)?;
                                        } else {
                                            let entry = deficit_absorbed_by_pool
                                                .entry(dest.pool_id.clone())
                                                .or_insert(Money::ZERO);
                                            *entry = entry.checked_add(dest.amount)?;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
            RecoveryScope::PoolLotsOutflows { root_lot_ids } => {
                let root_set: HashSet<&str> = root_lot_ids.iter().map(String::as_str).collect();
                let mut starting_outs: Vec<&LotMovement> = snapshot
                    .lot_movements
                    .iter()
                    .filter(|mv| {
                        mv.pool_id == request.target_pool_id
                            && mv.kind == LotMovementKind::TransferOut
                            && mv
                                .lot_id
                                .as_deref()
                                .is_some_and(|lid| root_set.contains(lid))
                    })
                    .collect();
                starting_outs.sort_by(|a, b| a.id.cmp(&b.id));
                for out_mv in starting_outs {
                    original_outflow = original_outflow.checked_add(out_mv.amount)?;
                    if let Some(dests) = dest_mvs_by_source_mv.get(out_mv.id.as_str()) {
                        for dest in dests {
                            match dest.kind {
                                LotMovementKind::TransferIn => {
                                    let child_id = dest.lot_id.as_deref().ok_or_else(|| {
                                        CoreError::invariant(
                                            codes::INVARIANT_VIOLATION,
                                            format!(
                                                "transferIn movement '{}' missing lot_id",
                                                dest.id
                                            ),
                                        )
                                    })?;
                                    if !visited_lots.insert(child_id) {
                                        return Err(CoreError::invariant(
                                            codes::PROVENANCE_CYCLE,
                                            format!(
                                                "cycle detected visiting transferred lot '{child_id}'"
                                            ),
                                        ));
                                    }
                                    queue.push_back((child_id, Some(dest.id.as_str()), 1));
                                }
                                LotMovementKind::Compensate => {
                                    if dest.pool_id == request.target_pool_id {
                                        counted_return_movement_ids.insert(dest.id.as_str());
                                        already_returned_to_target =
                                            already_returned_to_target.checked_add(dest.amount)?;
                                    } else {
                                        let entry = deficit_absorbed_by_pool
                                            .entry(dest.pool_id.clone())
                                            .or_insert(Money::ZERO);
                                        *entry = entry.checked_add(dest.amount)?;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }

        // BFS by lot_id (not pool_id) so chains like A -> savings -> B -> savings trace cleanly.
        let mut trace_nodes: Vec<ProvenanceTraceNode> = Vec::new();
        let mut same_origin_legs: Vec<SameOriginRecoveryLeg> = Vec::new();
        let mut same_origin_available_total = Money::ZERO;
        let mut same_origin_lot_ids: HashSet<&str> = HashSet::new();

        while let Some((lot_id, inbound_mv_id, hop_depth)) = queue.pop_front() {
            let lot = lot_by_id.get(lot_id).ok_or_else(|| {
                CoreError::invariant(
                    codes::INVARIANT_VIOLATION,
                    format!("traced lot '{lot_id}' not found"),
                )
            })?;
            let remaining = lot_remainings.get(lot_id).copied().unwrap_or(Money::ZERO);
            let net_consumed = net_consumed_by_lot
                .get(lot_id)
                .copied()
                .unwrap_or(Money::ZERO);
            let transferred_out = transferred_out_amount_by_lot
                .get(lot_id)
                .copied()
                .unwrap_or(Money::ZERO);

            if lot.pool_id == request.target_pool_id {
                let not_yet_counted = match inbound_mv_id {
                    Some(mv_id) => counted_return_movement_ids.insert(mv_id),
                    None => true,
                };
                if not_yet_counted {
                    already_returned_to_target =
                        already_returned_to_target.checked_add(lot.initial_amount)?;
                }
                trace_nodes.push(ProvenanceTraceNode {
                    lot_id: lot.id.clone(),
                    parent_lot_id: lot.parent_lot_id.clone(),
                    pool_id: lot.pool_id.clone(),
                    hop_depth,
                    initial_amount: lot.initial_amount,
                    remaining_amount: remaining,
                    net_consumed_amount: net_consumed,
                    transferred_out_amount: transferred_out,
                    returned_to_target: true,
                });
                continue;
            }

            trace_nodes.push(ProvenanceTraceNode {
                lot_id: lot.id.clone(),
                parent_lot_id: lot.parent_lot_id.clone(),
                pool_id: lot.pool_id.clone(),
                hop_depth,
                initial_amount: lot.initial_amount,
                remaining_amount: remaining,
                net_consumed_amount: net_consumed,
                transferred_out_amount: transferred_out,
                returned_to_target: false,
            });

            if remaining.is_positive() && !is_pool_deleted(&lot.pool_id) {
                same_origin_available_total = same_origin_available_total.checked_add(remaining)?;
                same_origin_lot_ids.insert(lot.id.as_str());
                same_origin_legs.push(SameOriginRecoveryLeg {
                    lot_id: lot.id.clone(),
                    pool_id: lot.pool_id.clone(),
                    hop_depth,
                    available_amount: remaining,
                    planned_amount: Money::ZERO,
                });
            }

            if net_consumed.is_positive() {
                let entry = consumed_by_pool
                    .entry(lot.pool_id.clone())
                    .or_insert(Money::ZERO);
                *entry = entry.checked_add(net_consumed)?;
            }

            if let Some(out_mvs) = transfer_out_mvs_by_lot.get(lot_id) {
                for out_mv in out_mvs {
                    if let Some(dests) = dest_mvs_by_source_mv.get(out_mv.id.as_str()) {
                        for dest in dests {
                            match dest.kind {
                                LotMovementKind::TransferIn => {
                                    let child_id = dest.lot_id.as_deref().ok_or_else(|| {
                                        CoreError::invariant(
                                            codes::INVARIANT_VIOLATION,
                                            format!(
                                                "transferIn movement '{}' missing lot_id",
                                                dest.id
                                            ),
                                        )
                                    })?;
                                    let child = lot_by_id.get(child_id).ok_or_else(|| {
                                        CoreError::invariant(
                                            codes::INVARIANT_VIOLATION,
                                            format!("child lot '{child_id}' not found"),
                                        )
                                    })?;
                                    if child.parent_lot_id.as_deref() != Some(lot_id) {
                                        return Err(CoreError::invariant(
                                            codes::INVARIANT_VIOLATION,
                                            format!(
                                                "child lot '{child_id}' parent_lot_id {:?} does not match '{lot_id}'",
                                                child.parent_lot_id
                                            ),
                                        ));
                                    }
                                    if child.created_order <= lot.created_order
                                        || child.created_at < lot.created_at
                                    {
                                        return Err(CoreError::invariant(
                                            codes::PROVENANCE_CYCLE,
                                            format!(
                                                "child lot '{child_id}' violates monotonic order from parent '{lot_id}'"
                                            ),
                                        ));
                                    }
                                    if !visited_lots.insert(child_id) {
                                        return Err(CoreError::invariant(
                                            codes::PROVENANCE_CYCLE,
                                            format!(
                                                "cycle detected visiting child lot '{child_id}'"
                                            ),
                                        ));
                                    }
                                    queue.push_back((
                                        child_id,
                                        Some(dest.id.as_str()),
                                        hop_depth.saturating_add(1),
                                    ));
                                }
                                LotMovementKind::Compensate => {
                                    if dest.pool_id == request.target_pool_id {
                                        counted_return_movement_ids.insert(dest.id.as_str());
                                        already_returned_to_target =
                                            already_returned_to_target.checked_add(dest.amount)?;
                                    } else {
                                        let entry = deficit_absorbed_by_pool
                                            .entry(dest.pool_id.clone())
                                            .or_insert(Money::ZERO);
                                        *entry = entry.checked_add(dest.amount)?;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }

        // Count replacement-funded returns linked to this transfer operation without double-counting
        // any same-origin movement already accumulated during BFS.
        if let RecoveryScope::TransferOperation {
            operation_id: src_op_id,
        } = &request.scope
        {
            let linked_recover_ops: HashSet<&str> = snapshot
                .recovery_links
                .iter()
                .filter_map(|(rec_op, linked_src)| {
                    if linked_src == src_op_id {
                        Some(rec_op.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            if !linked_recover_ops.is_empty() {
                for mv in &snapshot.lot_movements {
                    if linked_recover_ops.contains(mv.operation_id.as_str())
                        && mv.pool_id == request.target_pool_id
                        && matches!(
                            mv.kind,
                            LotMovementKind::TransferIn | LotMovementKind::Compensate
                        )
                        && counted_return_movement_ids.insert(mv.id.as_str())
                    {
                        already_returned_to_target =
                            already_returned_to_target.checked_add(mv.amount)?;
                    }
                }
            }
        }

        // Count replacement-funded clawback returns for BudgetSettlement without double-counting
        // any same-origin movement already accumulated during BFS.
        if let RecoveryScope::BudgetSettlement {
            budget_id,
            lifecycle_generation,
        } = &request.scope
        {
            let clawback_ops: HashSet<&str> = snapshot
                .settlement_operation_links
                .iter()
                .filter_map(|link| {
                    if link.budget_id == *budget_id
                        && link.lifecycle_generation == *lifecycle_generation
                        && link.direction == SettlementDirection::Clawback
                    {
                        Some(link.operation_id.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            if !clawback_ops.is_empty() {
                for mv in &snapshot.lot_movements {
                    if clawback_ops.contains(mv.operation_id.as_str())
                        && mv.pool_id == request.target_pool_id
                        && matches!(
                            mv.kind,
                            LotMovementKind::TransferIn | LotMovementKind::Compensate
                        )
                        && counted_return_movement_ids.insert(mv.id.as_str())
                    {
                        already_returned_to_target =
                            already_returned_to_target.checked_add(mv.amount)?;
                    }
                }
            }
        }

        // For `PoolLotsOutflows`, allow replacement candidates to satisfy shortfalls even when
        // no direct same-origin outflow exists.
        let is_pool_lots_outflows = matches!(request.scope, RecoveryScope::PoolLotsOutflows { .. });

        let outstanding_outflow = if original_outflow > already_returned_to_target {
            original_outflow.checked_sub(already_returned_to_target)?
        } else {
            Money::ZERO
        };

        let requested_amount = match request.requested_amount {
            Some(amount) => {
                amount.require_business_positive()?;
                amount
            }
            None => outstanding_outflow,
        };

        // Sort same-origin legs by (hop_depth ASC, created_order ASC, lot_id ASC).
        same_origin_legs.sort_by(|a, b| {
            let ord_a = lot_by_id
                .get(a.lot_id.as_str())
                .map_or(0, |l| l.created_order);
            let ord_b = lot_by_id
                .get(b.lot_id.as_str())
                .map_or(0, |l| l.created_order);
            a.hop_depth
                .cmp(&b.hop_depth)
                .then_with(|| ord_a.cmp(&ord_b))
                .then_with(|| a.lot_id.cmp(&b.lot_id))
        });

        let mut remaining_to_plan =
            if is_pool_lots_outflows || requested_amount <= outstanding_outflow {
                requested_amount
            } else {
                outstanding_outflow
            };
        let mut same_origin_planned_total = Money::ZERO;
        for leg in &mut same_origin_legs {
            if !remaining_to_plan.is_positive() {
                break;
            }
            let take = if remaining_to_plan <= leg.available_amount {
                remaining_to_plan
            } else {
                leg.available_amount
            };
            leg.planned_amount = take;
            same_origin_planned_total = same_origin_planned_total.checked_add(take)?;
            remaining_to_plan = remaining_to_plan.checked_sub(take)?;
        }

        // Aggregate receiving pool shortfalls
        let mut shortfall_pools: HashSet<String> = HashSet::new();
        for p in consumed_by_pool.keys() {
            shortfall_pools.insert(p.clone());
        }
        for p in deficit_absorbed_by_pool.keys() {
            shortfall_pools.insert(p.clone());
        }
        let mut receiving_shortfalls = Vec::new();
        let mut sorted_shortfall_pools: Vec<String> = shortfall_pools.into_iter().collect();
        sorted_shortfall_pools.sort();
        for pool_id in sorted_shortfall_pools {
            let consumed = consumed_by_pool
                .get(&pool_id)
                .copied()
                .unwrap_or(Money::ZERO);
            let deficit_absorbed = deficit_absorbed_by_pool
                .get(&pool_id)
                .copied()
                .unwrap_or(Money::ZERO);
            let total_shortfall = consumed.checked_add(deficit_absorbed)?;
            if total_shortfall.is_positive() {
                receiving_shortfalls.push(ReceivingPoolShortfall {
                    pool_id,
                    consumed_amount: consumed,
                    deficit_absorbed_amount: deficit_absorbed,
                    total_shortfall,
                });
            }
        }
        let shortfall_pool_set: HashSet<&str> = receiving_shortfalls
            .iter()
            .map(|s| s.pool_id.as_str())
            .collect();

        // Enumerate replacement candidates strictly excluding same-origin lots (no double-counting).
        let mut replacement_candidates: Vec<ReplacementCandidateLot> = Vec::new();
        let mut max_replacement_available = Money::ZERO;
        for lot in &snapshot.fund_lots {
            if lot.pool_id == request.target_pool_id
                || is_pool_deleted(&lot.pool_id)
                || same_origin_lot_ids.contains(lot.id.as_str())
            {
                continue;
            }
            let free = lot_remainings
                .get(lot.id.as_str())
                .copied()
                .unwrap_or(Money::ZERO);
            if free.is_positive() {
                max_replacement_available = max_replacement_available.checked_add(free)?;
                replacement_candidates.push(ReplacementCandidateLot {
                    lot_id: lot.id.clone(),
                    pool_id: lot.pool_id.clone(),
                    origin_operation_id: lot.origin_operation_id.clone(),
                    created_order: lot.created_order,
                    created_at: lot.created_at,
                    available_amount: free,
                    is_from_shortfall_pool: shortfall_pool_set.contains(lot.pool_id.as_str()),
                });
            }
        }
        replacement_candidates.sort_by(|a, b| {
            (!a.is_from_shortfall_pool)
                .cmp(&(!b.is_from_shortfall_pool))
                .then_with(|| a.created_order.cmp(&b.created_order))
                .then_with(|| a.lot_id.cmp(&b.lot_id))
        });

        let total_supply = same_origin_available_total.checked_add(max_replacement_available)?;
        let max_recoverable_amount = if is_pool_lots_outflows {
            total_supply
        } else if outstanding_outflow <= total_supply {
            outstanding_outflow
        } else {
            total_supply
        };

        let shortfall_amount = requested_amount.checked_sub(same_origin_planned_total)?;
        let is_feasible =
            requested_amount.is_positive() && requested_amount <= max_recoverable_amount;
        let requires_replacement_selection = is_feasible && shortfall_amount.is_positive();

        Ok(RecoveryAnalysis {
            target_pool_id: request.target_pool_id.clone(),
            original_outflow,
            already_returned_to_target,
            outstanding_outflow,
            requested_amount,
            same_origin_available_total,
            same_origin_planned_total,
            shortfall_amount,
            same_origin_legs,
            receiving_shortfalls,
            replacement_candidates,
            max_replacement_available,
            max_recoverable_amount,
            is_feasible,
            requires_replacement_selection,
            trace_nodes,
        })
    }
}
