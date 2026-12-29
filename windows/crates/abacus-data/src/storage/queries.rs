use std::collections::{HashMap, HashSet};

use abacus_core::application::view_state::{
    BudgetChangeDto, BudgetChangesPageView, BudgetDeletePreviewDto, BudgetDetailDto,
    BudgetOptionsPageView, BudgetOutOfRangeExpenseDto, BudgetSummaryDto, BudgetsView,
    CategoriesView, CategoryBreakdownItemDto, CategoryItemDto, CategoryOptionsPageView,
    DailyExpensePointDto, FundLotViewDto, FundsView, IncomeAllocationViewDto,
    InvalidLinkedBudgetDto, LedgerFilter, LedgerListView, LinkedBudgetTagDto,
    MissedExpenseOptionDto, MissedExpensesView, MonthlySavingsPointDto, MutationImpactPreviewDto,
    OverdraftWarningDto, OverviewView, PeriodTotalsDto, PoolOptionsPageView, PoolSummaryDto,
    ProvenanceTraceNodeDto, PurgeTrashGroupPreviewDto, QuickEntryMetaView, ReceivingShortfallDto,
    RecoveryPreviewDto, RefundableExpenseOptionDto, ReplacementCandidateDto, SameOriginLegDto,
    StatisticsGranularity, StatisticsTrendBucket, StatisticsView, ThemeMode, TransactionItemDto,
    TransferHistoryItemDto, TrashGroupItemDto, TrashMemberSummaryDto, TrashView, TrendPointDto,
    UpdateBudgetPreviewDto,
};
use abacus_core::domain::{
    derive_budget_status, BudgetStatus, DateRange, ImpactPlanner, ImpactPreview, LedgerDate, Money,
    ProvenanceResolver, RecoveryAnalysis, RecoveryRequest, TransactionKind, TrashMemberKind,
    TrashMemberRef, UpdateTransactionPayload, SHANGHAI_OFFSET_SECONDS,
};
use abacus_core::{codes, CoreError};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use crate::storage::database::ReadTransactionGuard;
use crate::storage::store::{load_snapshot_from_conn, SqlCipherLedgerStore};

pub const THEME_SETTING_KEY: &str = "ui.theme";
pub const UNCATEGORIZED_FILTER_KEY: &str = "__uncategorized__";
/// Return value of `query_maintenance_candidates`: `(expired_unsettled_budgets, expired_trash_group_ids)`.
pub type MaintenanceCandidates = (Vec<(String, u32)>, Vec<String>);
const OVERVIEW_RECENT_LIMIT: u32 = 8;
pub const OVERVIEW_ACTIVE_BUDGETS_LIMIT: u32 = 20;
const REFUNDABLE_OPTION_LIMIT: u32 = 50;
pub const OPTION_PAGE_DEFAULT_LIMIT: u32 = 50;
pub const TRASH_PAGE_DEFAULT_LIMIT: u32 = 50;
pub const MAX_SELECTED_OPTION_IDS: usize = 2_000;
pub(crate) const SQL_IN_CHUNK_SIZE: usize = 200;
const ACTIVE_LOTS_LIMIT: u32 = 200;
const RECENT_TRANSFERS_LIMIT: u32 = 50;
const MIN_PAGE_LIMIT: u32 = 1;
const MAX_PAGE_LIMIT: u32 = 100;
const SECONDS_PER_DAY: i64 = 86_400;

impl SqlCipherLedgerStore {
    fn with_read_tx<T, F>(&self, f: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Connection) -> Result<T, CoreError>,
    {
        let guard = ReadTransactionGuard::begin(self.database().connection())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let out = f(guard.connection())?;
        guard
            .finish()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(out)
    }

    pub fn query_overview(&self, today: LedgerDate) -> Result<OverviewView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (savings_pool_id, unallocated_pool_id) = query_singleton_pool_ids(conn)?;
            let month_range = today.month_range()?;
            let month_totals = query_period_totals(conn, Some(month_range))?;
            let singleton_balances = batch_query_pool_balances(
                conn,
                &[savings_pool_id.clone(), unallocated_pool_id.clone()],
            )?;
            let savings_balance_cents = *singleton_balances.get(&savings_pool_id).unwrap_or(&0);
            let unallocated_balance_cents =
                *singleton_balances.get(&unallocated_pool_id).unwrap_or(&0);
            let last_7_days = query_last_7_days(conn, today)?;

            let today_iso = today.to_iso_string();
            let active_total_i64: i64 = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT COUNT(*) FROM budgets b \
                         WHERE b.status != 'deleted' AND b.status != 'archived' \
                           AND b.start_date <= ?1 AND b.end_date >= ?1",
                    )
                    .map_err(db_err)?;
                stmt.query_row(params![today_iso], |r| r.get(0))
                    .map_err(db_err)?
            };
            let active_budgets_total_count = u64::try_from(active_total_i64).unwrap_or(0);

            let raw_active: Vec<RawBudgetSummaryRow> = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT b.id, b.pool_id, b.name, b.amount_cents, b.start_date, b.end_date, \
                                b.status, b.lifecycle_generation, COALESCE(s.carried_amount_cents, 0) \
                         FROM budgets b \
                         LEFT JOIN budget_settlements s \
                           ON s.budget_id = b.id AND s.lifecycle_generation = b.lifecycle_generation \
                         WHERE b.status != 'deleted' AND b.status != 'archived' \
                           AND b.start_date <= ?1 AND b.end_date >= ?1 \
                         ORDER BY b.end_date ASC, b.id ASC \
                         LIMIT ?2",
                    )
                    .map_err(db_err)?;
                let rows = stmt
                    .query_map(
                        params![today_iso, i64::from(OVERVIEW_ACTIVE_BUDGETS_LIMIT)],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, i64>(3)?,
                                row.get::<_, String>(4)?,
                                row.get::<_, String>(5)?,
                                row.get::<_, String>(6)?,
                                row.get::<_, i64>(7)?,
                                row.get::<_, i64>(8)?,
                            ))
                        },
                    )
                    .map_err(db_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
            };
            let active_budgets = build_budget_summary_dtos(conn, today, raw_active)?;

            let filter = LedgerFilter::default();
            let recent_transactions =
                query_transactions_filtered(conn, &filter, OVERVIEW_RECENT_LIMIT, 0)?;
            let has_any_data = query_has_any_active_data(conn)?;

            Ok(OverviewView {
                revision,
                today,
                month_start: month_range.start(),
                month_end: month_range.end_inclusive(),
                month_totals,
                savings_balance_cents,
                unallocated_balance_cents,
                last_7_days,
                active_budgets,
                active_budgets_total_count,
                recent_transactions,
                is_empty: !has_any_data,
            })
        })
    }

    pub fn query_ledger_page(
        &self,
        kind_filter: Option<TransactionKind>,
        limit: u32,
        offset: u32,
    ) -> Result<LedgerListView, CoreError> {
        let filter = LedgerFilter {
            kind: kind_filter,
            ..LedgerFilter::default()
        };
        self.query_ledger_filtered(&filter, limit, offset)
    }

    pub fn query_ledger_filtered(
        &self,
        filter: &LedgerFilter,
        limit: u32,
        offset: u32,
    ) -> Result<LedgerListView, CoreError> {
        if let (Some(s), Some(e)) = (filter.start_date, filter.end_date) {
            if s > e {
                return Err(CoreError::validation(
                    codes::INVALID_DATE_RANGE,
                    format!("start_date {s} must be <= end_date {e}"),
                ));
            }
        }
        let normalized = LedgerFilter {
            kind: filter.kind,
            start_date: filter.start_date,
            end_date: filter.end_date,
            category_id: filter
                .category_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            budget_id: filter
                .budget_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            keyword: filter
                .keyword
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
            let total_count = query_transaction_count_filtered(conn, &normalized)?;
            let totals = query_period_totals_filtered(conn, &normalized)?;
            let items = query_transactions_filtered(conn, &normalized, clamped_limit, offset)?;
            let loaded_end = u64::from(offset).saturating_add(items.len() as u64);
            let has_more = loaded_end < total_count;

            Ok(LedgerListView {
                revision,
                total_count,
                limit: clamped_limit,
                offset,
                has_more,
                kind_filter: normalized.kind,
                applied_filter: normalized,
                totals,
                items,
            })
        })
    }

    pub fn query_budgets_view(&self, today: LedgerDate) -> Result<BudgetsView, CoreError> {
        self.query_budgets_view_paged(today, None, OPTION_PAGE_DEFAULT_LIMIT, 0)
    }

    pub fn query_budgets_view_paged(
        &self,
        today: LedgerDate,
        keyword: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<BudgetsView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (savings_pool_id, unallocated_pool_id) = query_singleton_pool_ids(conn)?;
            let (total_count, clamped_limit, effective_offset, has_more, summaries, _) =
                query_budget_options_in_tx(conn, today, keyword, true, limit, offset, &[], &[])?;
            let page_ids: Vec<String> = summaries.iter().map(|s| s.id.clone()).collect();
            let change_counts = batch_query_budget_change_counts(conn, &page_ids)?;

            let budgets = summaries
                .into_iter()
                .map(|summary| {
                    let change_count = *change_counts.get(&summary.id).unwrap_or(&0);
                    BudgetDetailDto {
                        summary,
                        change_count,
                    }
                })
                .collect();

            Ok(BudgetsView {
                revision,
                today,
                savings_pool_id,
                unallocated_pool_id,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                budgets,
            })
        })
    }

    /// W18 & W30: On-demand paginated budget change history strictly ordered by commit revision DESC.
    pub fn query_budget_changes(
        &self,
        budget_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<BudgetChangesPageView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
            let total_i64: i64 = {
                let mut stmt = conn
                    .prepare_cached("SELECT COUNT(*) FROM budget_changes WHERE budget_id = ?1")
                    .map_err(db_err)?;
                stmt.query_row(params![budget_id], |r| r.get(0))
                    .map_err(db_err)?
            };
            let total_count = u64::try_from(total_i64).unwrap_or(0);

            let items = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT bc.id, bc.old_name, bc.new_name, \
                                bc.old_amount_cents, bc.new_amount_cents, \
                                bc.old_start_date, bc.old_end_date, \
                                bc.new_start_date, bc.new_end_date, bc.changed_at \
                         FROM budget_changes bc \
                         JOIN operations o ON o.id = bc.operation_id \
                         WHERE bc.budget_id = ?1 \
                         ORDER BY o.result_revision DESC, bc.rowid DESC \
                         LIMIT ?2 OFFSET ?3",
                    )
                    .map_err(db_err)?;
                let rows = stmt
                    .query_map(
                        params![budget_id, i64::from(clamped_limit), i64::from(offset)],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, i64>(3)?,
                                row.get::<_, i64>(4)?,
                                row.get::<_, String>(5)?,
                                row.get::<_, String>(6)?,
                                row.get::<_, String>(7)?,
                                row.get::<_, String>(8)?,
                                row.get::<_, i64>(9)?,
                            ))
                        },
                    )
                    .map_err(db_err)?;
                let mut out = Vec::new();
                for row in rows {
                    let (
                        id,
                        old_name,
                        new_name,
                        old_amount_cents,
                        new_amount_cents,
                        old_start_s,
                        old_end_s,
                        new_start_s,
                        new_end_s,
                        changed_at,
                    ) = row.map_err(db_err)?;
                    out.push(BudgetChangeDto {
                        id,
                        old_name,
                        new_name,
                        old_amount_cents,
                        new_amount_cents,
                        old_start_date: LedgerDate::parse(&old_start_s)?,
                        old_end_date: LedgerDate::parse(&old_end_s)?,
                        new_start_date: LedgerDate::parse(&new_start_s)?,
                        new_end_date: LedgerDate::parse(&new_end_s)?,
                        changed_at,
                    });
                }
                out
            };
            let loaded_end = u64::from(offset).saturating_add(items.len() as u64);
            let has_more = loaded_end < total_count;

            Ok(BudgetChangesPageView {
                revision,
                budget_id: budget_id.to_owned(),
                total_count,
                limit: clamped_limit,
                offset,
                has_more,
                items,
            })
        })
    }

    pub fn query_categories_view(&self) -> Result<CategoriesView, CoreError> {
        self.query_categories_view_paged(None, OPTION_PAGE_DEFAULT_LIMIT, 0)
    }

    pub fn query_categories_view_paged(
        &self,
        keyword: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<CategoriesView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (total_count, clamped_limit, effective_offset, has_more, categories, _) =
                query_category_options_in_tx(conn, keyword, limit, offset, &[])?;
            Ok(CategoriesView {
                revision,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                categories,
            })
        })
    }

    pub fn query_category_options(
        &self,
        keyword: Option<&str>,
        limit: u32,
        offset: u32,
        selected_ids: &[String],
    ) -> Result<CategoryOptionsPageView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (total_count, clamped_limit, effective_offset, has_more, items, selected_items) =
                query_category_options_in_tx(conn, keyword, limit, offset, selected_ids)?;
            Ok(CategoryOptionsPageView {
                revision,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                items,
                selected_items,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn query_budget_options(
        &self,
        today: LedgerDate,
        keyword: Option<&str>,
        include_archived: bool,
        limit: u32,
        offset: u32,
        selected_budget_ids: &[String],
        selected_pool_ids: &[String],
    ) -> Result<BudgetOptionsPageView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (total_count, clamped_limit, effective_offset, has_more, items, selected_items) =
                query_budget_options_in_tx(
                    conn,
                    today,
                    keyword,
                    include_archived,
                    limit,
                    offset,
                    selected_budget_ids,
                    selected_pool_ids,
                )?;
            Ok(BudgetOptionsPageView {
                revision,
                today,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                items,
                selected_items,
            })
        })
    }

    pub fn query_quick_entry_meta(
        &self,
        today: LedgerDate,
        selected_expense_id: Option<&str>,
    ) -> Result<QuickEntryMetaView, CoreError> {
        self.query_quick_entry_meta_with_selected(today, selected_expense_id, None, &[], &[])
    }

    pub fn query_quick_entry_meta_with_selected(
        &self,
        today: LedgerDate,
        selected_expense_id: Option<&str>,
        selected_category_id: Option<&str>,
        selected_budget_ids: &[String],
        selected_pool_ids: &[String],
    ) -> Result<QuickEntryMetaView, CoreError> {
        let sel_cats: Vec<String> = selected_category_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| vec![s.to_owned()])
            .unwrap_or_default();
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (savings_pool_id, unallocated_pool_id) = query_singleton_pool_ids(conn)?;
            let norm_cats = normalize_selected_ids(&sel_cats);
            let norm_bids = normalize_selected_ids(selected_budget_ids);
            let non_singleton_pool_ids: Vec<String> = selected_pool_ids
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != savings_pool_id && *s != unallocated_pool_id)
                .map(str::to_owned)
                .collect();
            let norm_pids = normalize_selected_ids(&non_singleton_pool_ids);
            let selected_ids_truncated =
                norm_cats.truncated || norm_bids.truncated || norm_pids.truncated;

            let (categories_total_count, _, _, categories_has_more, mut categories, sel_cat_items) =
                query_category_options_in_tx(
                    conn,
                    None,
                    OPTION_PAGE_DEFAULT_LIMIT,
                    0,
                    &norm_cats.ids,
                )?;
            let mut seen_cats: HashSet<String> = categories.iter().map(|c| c.id.clone()).collect();
            for item in sel_cat_items {
                if seen_cats.insert(item.id.clone()) {
                    categories.push(item);
                }
            }
            let (budgets_total_count, _, _, budgets_has_more, mut budgets, sel_budget_items) =
                query_budget_options_in_tx(
                    conn,
                    today,
                    None,
                    true,
                    OPTION_PAGE_DEFAULT_LIMIT,
                    0,
                    &norm_bids.ids,
                    &norm_pids.ids,
                )?;
            let mut seen_budgets: HashSet<String> = budgets.iter().map(|b| b.id.clone()).collect();
            for item in sel_budget_items {
                if seen_budgets.insert(item.id.clone()) {
                    budgets.push(item);
                }
            }
            let found_pool_ids: HashSet<&str> =
                budgets.iter().map(|b| b.pool_id.as_str()).collect();
            let missing_selected_category_ids: Vec<String> = norm_cats
                .ids
                .into_iter()
                .filter(|id| !seen_cats.contains(id))
                .collect();
            let missing_selected_budget_ids: Vec<String> = norm_bids
                .ids
                .into_iter()
                .filter(|id| !seen_budgets.contains(id))
                .collect();
            let missing_selected_pool_ids: Vec<String> = norm_pids
                .ids
                .into_iter()
                .filter(|id| !found_pool_ids.contains(id.as_str()))
                .collect();

            let refundable_expenses =
                query_refundable_expenses(conn, REFUNDABLE_OPTION_LIMIT, selected_expense_id)?;

            Ok(QuickEntryMetaView {
                revision,
                today,
                savings_pool_id,
                unallocated_pool_id,
                categories,
                categories_total_count,
                categories_has_more,
                budgets,
                budgets_total_count,
                budgets_has_more,
                refundable_expenses,
                missing_selected_category_ids,
                missing_selected_budget_ids,
                missing_selected_pool_ids,
                selected_ids_truncated,
            })
        })
    }

    pub fn query_funds_view(&self, today: LedgerDate) -> Result<FundsView, CoreError> {
        self.query_funds_view_paged(today, None, OPTION_PAGE_DEFAULT_LIMIT, 0)
    }

    pub fn query_funds_view_paged(
        &self,
        today: LedgerDate,
        keyword: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<FundsView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (savings_pool_id, unallocated_pool_id) = query_singleton_pool_ids(conn)?;
            let singleton_ids = vec![savings_pool_id.clone(), unallocated_pool_id.clone()];
            let singleton_pools = query_pool_summaries_by_ids_in_tx(conn, today, &singleton_ids)?;
            let savings_balance_cents = singleton_pools
                .iter()
                .find(|p| p.id == savings_pool_id)
                .map_or(0, |p| p.balance_cents);
            let unallocated_balance_cents = singleton_pools
                .iter()
                .find(|p| p.id == unallocated_pool_id)
                .map_or(0, |p| p.balance_cents);
            let (pools_total_count, pools_limit, pools_offset, pools_has_more, pools, _) =
                query_pool_summaries_page_in_tx(conn, today, keyword, true, limit, offset, &[])?;
            let active_lots = query_active_fund_lots(conn, ACTIVE_LOTS_LIMIT)?;
            let recent_transfers = query_recent_transfers(conn, today, RECENT_TRANSFERS_LIMIT)?;

            Ok(FundsView {
                revision,
                today,
                savings_pool_id,
                unallocated_pool_id,
                savings_balance_cents,
                unallocated_balance_cents,
                singleton_pools,
                pools_total_count,
                pools_limit,
                pools_offset,
                pools_has_more,
                pools,
                active_lots,
                recent_transfers,
            })
        })
    }

    pub fn query_pool_options(
        &self,
        today: LedgerDate,
        keyword: Option<&str>,
        include_archived: bool,
        limit: u32,
        offset: u32,
        selected_pool_ids: &[String],
    ) -> Result<PoolOptionsPageView, CoreError> {
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (total_count, clamped_limit, effective_offset, has_more, items, selected_items) =
                query_pool_summaries_page_in_tx(
                    conn,
                    today,
                    keyword,
                    include_archived,
                    limit,
                    offset,
                    selected_pool_ids,
                )?;
            Ok(PoolOptionsPageView {
                revision,
                today,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                items,
                selected_items,
            })
        })
    }

    pub fn query_statistics(
        &self,
        granularity: StatisticsGranularity,
        anchor_date: LedgerDate,
        custom_start: Option<LedgerDate>,
        custom_end: Option<LedgerDate>,
    ) -> Result<StatisticsView, CoreError> {
        let range = match granularity {
            StatisticsGranularity::Day => DateRange::new(anchor_date, anchor_date)?,
            StatisticsGranularity::Week => anchor_date.week_range()?,
            StatisticsGranularity::Month => anchor_date.month_range()?,
            StatisticsGranularity::Year => anchor_date.year_range()?,
            StatisticsGranularity::Custom => {
                let s = custom_start.unwrap_or(anchor_date);
                let e = custom_end.unwrap_or(anchor_date);
                DateRange::new(s, e)?
            }
        };
        let day_count = range.day_count()?;
        if day_count > 3660 {
            return Err(CoreError::validation(
                codes::INVALID_DATE_RANGE,
                format!("statistics range {day_count} days exceeds maximum 3660 days"),
            ));
        }
        let trend_bucket = if day_count <= 62 {
            StatisticsTrendBucket::Day
        } else {
            StatisticsTrendBucket::Month
        };

        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (savings_pool_id, _) = query_singleton_pool_ids(conn)?;
            let totals = query_period_totals(conn, Some(range))?;
            let trend = query_statistics_trend(conn, range, trend_bucket)?;
            let category_breakdown = query_category_breakdown(conn, range)?;
            let monthly_savings = query_monthly_savings_trend(conn, &savings_pool_id, range)?;

            Ok(StatisticsView {
                revision,
                granularity,
                trend_bucket,
                start_date: range.start(),
                end_date: range.end_inclusive(),
                totals,
                trend,
                category_breakdown,
                monthly_savings,
            })
        })
    }

    pub fn query_missed_expenses_for_budget(
        &self,
        budget_id: &str,
        window_start: Option<LedgerDate>,
        window_end: Option<LedgerDate>,
        limit: u32,
        offset: u32,
    ) -> Result<MissedExpensesView, CoreError> {
        let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (name, start_s, end_s): (String, String, String) = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT name, start_date, end_date FROM budgets \
                         WHERE id = ?1 AND status != 'deleted'",
                    )
                    .map_err(db_err)?;
                stmt.query_row(params![budget_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()
                .map_err(db_err)?
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::BUDGET_NOT_FOUND,
                        format!("budget '{budget_id}' not found"),
                    )
                })?
            };
            let budget_start = LedgerDate::parse(&start_s)?;
            let budget_end = LedgerDate::parse(&end_s)?;
            let eff_start = match window_start {
                Some(ws) if ws > budget_start => ws,
                _ => budget_start,
            };
            let eff_end = match window_end {
                Some(we) if we < budget_end => we,
                _ => budget_end,
            };
            if eff_start > eff_end {
                return Ok(MissedExpensesView {
                    revision,
                    budget_id: budget_id.to_owned(),
                    budget_name: name,
                    start_date: eff_start,
                    end_date: eff_end,
                    total_count: 0,
                    limit: clamped_limit,
                    offset: 0,
                    has_more: false,
                    items: Vec::new(),
                });
            }
            let eff_start_s = eff_start.to_iso_string();
            let eff_end_s = eff_end.to_iso_string();

            let total_count_i64: i64 = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT COUNT(*) \
                         FROM transactions e \
                         WHERE e.type = 'expense' AND e.deleted_at IS NULL \
                           AND e.accounting_date BETWEEN ?1 AND ?2 \
                           AND NOT EXISTS ( \
                               SELECT 1 FROM expense_budget_links l \
                               WHERE l.expense_id = e.id AND l.budget_id = ?3 \
                           )",
                    )
                    .map_err(db_err)?;
                stmt.query_row(params![eff_start_s, eff_end_s, budget_id], |r| r.get(0))
                    .map_err(db_err)?
            };
            let total_count = u64::try_from(total_count_i64).unwrap_or(0);
            let effective_offset = if total_count == 0 {
                0
            } else if u64::from(offset) >= total_count {
                let last_page = (total_count - 1) / u64::from(clamped_limit);
                u32::try_from(last_page * u64::from(clamped_limit)).unwrap_or(0)
            } else {
                offset
            };

            let mut stmt = conn
                .prepare_cached(
                    "SELECT e.id, e.accounting_date, e.category_name_snapshot, \
                            e.amount_cents, COALESCE(rf.refunded_cents, 0), e.note \
                     FROM transactions e \
                     LEFT JOIN ( \
                         SELECT original_expense_id, SUM(amount_cents) AS refunded_cents \
                         FROM transactions \
                         WHERE type = 'refund' AND deleted_at IS NULL \
                         GROUP BY original_expense_id \
                     ) rf ON rf.original_expense_id = e.id \
                     WHERE e.type = 'expense' AND e.deleted_at IS NULL \
                       AND e.accounting_date BETWEEN ?1 AND ?2 \
                       AND NOT EXISTS ( \
                           SELECT 1 FROM expense_budget_links l \
                           WHERE l.expense_id = e.id AND l.budget_id = ?3 \
                       ) \
                     ORDER BY e.accounting_date DESC, e.recorded_at DESC, e.id DESC \
                     LIMIT ?4 OFFSET ?5",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map(
                    params![
                        eff_start_s,
                        eff_end_s,
                        budget_id,
                        i64::from(clamped_limit),
                        i64::from(effective_offset)
                    ],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, String>(5)?,
                        ))
                    },
                )
                .map_err(db_err)?;

            let mut items = Vec::new();
            for row in rows {
                let (id, date_s, category_name_snapshot, amount_cents, refunded_cents, note) =
                    row.map_err(db_err)?;
                let net_expense_cents = Money::from_cents(amount_cents)
                    .checked_sub(Money::from_cents(refunded_cents))?
                    .cents();
                items.push(MissedExpenseOptionDto {
                    id,
                    accounting_date: LedgerDate::parse(&date_s)?,
                    category_name_snapshot,
                    amount_cents,
                    refunded_cents,
                    net_expense_cents,
                    note,
                });
            }
            let has_more = u64::from(effective_offset) + (items.len() as u64) < total_count;

            Ok(MissedExpensesView {
                revision,
                budget_id: budget_id.to_owned(),
                budget_name: name,
                start_date: eff_start,
                end_date: eff_end,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                items,
            })
        })
    }

    /// R27 (Plan A): Lists active linked expenses that would fall outside the proposed budget range.
    pub fn preview_update_budget(
        &self,
        budget_id: &str,
        new_start: LedgerDate,
        new_end: LedgerDate,
    ) -> Result<UpdateBudgetPreviewDto, CoreError> {
        let _ = DateRange::new(new_start, new_end)?;
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let (budget_name, old_start_s, old_end_s, status_s): (String, String, String, String) = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT name, start_date, end_date, status FROM budgets WHERE id = ?1",
                    )
                    .map_err(db_err)?;
                stmt.query_row(params![budget_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()
                .map_err(db_err)?
                .ok_or_else(|| {
                    CoreError::validation(
                        codes::BUDGET_NOT_FOUND,
                        format!("budget '{budget_id}' not found"),
                    )
                })?
            };
            if BudgetStatus::parse(&status_s)? == BudgetStatus::Deleted {
                return Err(CoreError::validation(
                    codes::BUDGET_DELETED,
                    format!("budget '{budget_id}' is deleted"),
                ));
            }
            let old_start_date = LedgerDate::parse(&old_start_s)?;
            let old_end_date = LedgerDate::parse(&old_end_s)?;
            let mut out_of_range_expenses = Vec::new();
            if (new_start, new_end) != (old_start_date, old_end_date) {
                let new_start_s = new_start.to_iso_string();
                let new_end_s = new_end.to_iso_string();
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT e.id, e.accounting_date, e.category_name_snapshot, \
                                e.amount_cents, COALESCE(rf.refunded_cents, 0), e.note \
                         FROM expense_budget_links l \
                         JOIN transactions e ON e.id = l.expense_id \
                         LEFT JOIN ( \
                             SELECT original_expense_id, SUM(amount_cents) AS refunded_cents \
                             FROM transactions \
                             WHERE type = 'refund' AND deleted_at IS NULL \
                             GROUP BY original_expense_id \
                         ) rf ON rf.original_expense_id = e.id \
                         WHERE l.budget_id = ?1 \
                           AND e.type = 'expense' AND e.deleted_at IS NULL \
                           AND (e.accounting_date < ?2 OR e.accounting_date > ?3) \
                         ORDER BY e.accounting_date ASC, e.recorded_at ASC, e.id ASC",
                    )
                    .map_err(db_err)?;
                let rows = stmt
                    .query_map(params![budget_id, new_start_s, new_end_s], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    })
                    .map_err(db_err)?;
                for row in rows {
                    let (
                        expense_id,
                        date_s,
                        category_name_snapshot,
                        amount_cents,
                        refunded_cents,
                        note,
                    ) = row.map_err(db_err)?;
                    let net_expense_cents = Money::from_cents(amount_cents)
                        .checked_sub(Money::from_cents(refunded_cents))?
                        .cents();
                    out_of_range_expenses.push(BudgetOutOfRangeExpenseDto {
                        expense_id,
                        accounting_date: LedgerDate::parse(&date_s)?,
                        category_name_snapshot,
                        amount_cents,
                        refunded_cents,
                        net_expense_cents,
                        note,
                    });
                }
            }
            Ok(UpdateBudgetPreviewDto {
                revision,
                budget_id: budget_id.to_owned(),
                budget_name,
                old_start_date,
                old_end_date,
                new_start_date: new_start,
                new_end_date: new_end,
                out_of_range_expenses,
            })
        })
    }

    pub fn query_trash_view(&self, now: i64) -> Result<TrashView, CoreError> {
        self.query_trash_view_paged(now, TRASH_PAGE_DEFAULT_LIMIT, 0)
    }

    pub fn query_trash_view_paged(
        &self,
        now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<TrashView, CoreError> {
        let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
        self.with_read_tx(|conn| {
            let revision = read_revision(conn)?;
            let total_count_i64: i64 = conn
                .prepare_cached("SELECT COUNT(*) FROM trash_groups")
                .map_err(db_err)?
                .query_row([], |r| r.get(0))
                .map_err(db_err)?;
            let total_count = u64::try_from(total_count_i64).unwrap_or(0);
            let effective_offset = if total_count == 0 {
                0
            } else if u64::from(offset) >= total_count {
                let last_page = (total_count - 1) / u64::from(clamped_limit);
                u32::try_from(last_page * u64::from(clamped_limit)).unwrap_or(0)
            } else {
                offset
            };

            let raw_groups: Vec<(String, String, i64, i64)> = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT group_id, member_refs, deleted_at, purge_after \
                         FROM trash_groups ORDER BY deleted_at DESC, group_id ASC \
                         LIMIT ?1 OFFSET ?2",
                    )
                    .map_err(db_err)?;
                let rows = stmt
                    .query_map(
                        params![i64::from(clamped_limit), i64::from(effective_offset)],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .map_err(db_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
            };

            let mut tx_ids = Vec::new();
            let mut budget_ids = Vec::new();
            let mut parsed_groups: Vec<(String, Vec<TrashMemberRef>, i64, i64)> =
                Vec::with_capacity(raw_groups.len());
            for (group_id, json, deleted_at, purge_after) in raw_groups {
                let members: Vec<TrashMemberRef> = serde_json::from_str(&json).map_err(|err| {
                    CoreError::invariant(
                        codes::INVARIANT_VIOLATION,
                        format!("invalid trash_groups JSON '{group_id}': {err}"),
                    )
                })?;
                for m in &members {
                    match m.kind {
                        TrashMemberKind::Transaction => tx_ids.push(m.id.clone()),
                        TrashMemberKind::Budget => budget_ids.push(m.id.clone()),
                    }
                }
                parsed_groups.push((group_id, members, deleted_at, purge_after));
            }

            let tx_map = batch_query_tx_summaries(conn, &tx_ids)?;
            let budget_map = batch_query_budget_trash_summaries(conn, &budget_ids)?;

            let mut groups = Vec::with_capacity(parsed_groups.len());
            for (group_id, members, deleted_at, purge_after) in parsed_groups {
                let remaining_secs = purge_after.saturating_sub(now).max(0);
                let remaining_days = if remaining_secs == 0 {
                    0
                } else {
                    u32::try_from((remaining_secs + SECONDS_PER_DAY - 1) / SECONDS_PER_DAY)
                        .unwrap_or(u32::MAX)
                };
                let mut member_dtos = Vec::with_capacity(members.len());
                let mut primary_kind = "transaction".to_owned();
                for m in members {
                    match m.kind {
                        TrashMemberKind::Transaction => {
                            if let Some(dto) = tx_map.get(&m.id) {
                                if dto.tx_kind == Some(TransactionKind::Expense) {
                                    primary_kind = "expense".to_owned();
                                } else if primary_kind == "transaction" {
                                    primary_kind = match dto.tx_kind {
                                        Some(k) => k.as_str().to_owned(),
                                        None => "transaction".to_owned(),
                                    };
                                }
                                member_dtos.push(dto.clone());
                            }
                        }
                        TrashMemberKind::Budget => {
                            primary_kind = "budget".to_owned();
                            if let Some(dto) = budget_map.get(&m.id) {
                                member_dtos.push(dto.clone());
                            }
                        }
                    }
                }
                groups.push(TrashGroupItemDto {
                    group_id,
                    primary_kind,
                    deleted_at,
                    purge_after,
                    remaining_days,
                    members: member_dtos,
                });
            }

            let has_more =
                u64::from(effective_offset).saturating_add(groups.len() as u64) < total_count;
            Ok(TrashView {
                revision,
                now,
                total_count,
                limit: clamped_limit,
                offset: effective_offset,
                has_more,
                groups,
            })
        })
    }

    /// Return `(expired_unsettled_budgets, expired_trash_group_ids)` for idempotent maintenance.
    pub fn query_maintenance_candidates(
        &self,
        today: LedgerDate,
        now: i64,
    ) -> Result<MaintenanceCandidates, CoreError> {
        self.with_read_tx(|conn| {
            let today_s = today.to_iso_string();
            let budgets: Vec<(String, u32)> = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT b.id, b.lifecycle_generation \
                         FROM budgets b \
                         LEFT JOIN budget_settlements s \
                           ON s.budget_id = b.id AND s.lifecycle_generation = b.lifecycle_generation \
                         WHERE b.status != 'deleted' AND b.end_date < ?1 AND s.id IS NULL \
                         ORDER BY b.id ASC",
                    )
                    .map_err(db_err)?;
                let rows = stmt
                    .query_map(params![today_s], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })
                    .map_err(db_err)?;
                let mut out = Vec::new();
                for row in rows {
                    let (id, g_i64) = row.map_err(db_err)?;
                    if let Ok(g) = u32::try_from(g_i64) {
                        out.push((id, g));
                    }
                }
                out
            };

            let trash_ids: Vec<String> = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT group_id FROM trash_groups WHERE purge_after <= ?1 ORDER BY group_id ASC",
                    )
                    .map_err(db_err)?;
                let rows = stmt
                    .query_map(params![now], |r| r.get::<_, String>(0))
                    .map_err(db_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
            };

            Ok((budgets, trash_ids))
        })
    }

    pub fn preview_fund_recovery(
        &mut self,
        request: &RecoveryRequest,
    ) -> Result<RecoveryPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let analysis = ProvenanceResolver::analyze_recovery(&snapshot, request)?;
            let pool_names = query_all_pool_names(conn)?;
            Ok(map_recovery_analysis_to_dto(
                snapshot.revision,
                analysis,
                &pool_names,
            ))
        })
    }

    pub fn preview_extend_budget(
        &self,
        budget_id: &str,
        new_end_date: LedgerDate,
        today: LedgerDate,
    ) -> Result<MutationImpactPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let preview =
                ImpactPlanner::preview_extend_budget(&snapshot, budget_id, new_end_date, today)?;
            let pool_names = query_all_pool_names(conn)?;
            map_impact_preview_to_dto(conn, snapshot.revision, preview, &pool_names)
        })
    }

    pub fn preview_expense_retroactive(
        &self,
        input: &abacus_core::domain::RecordExpenseInput,
    ) -> Result<MutationImpactPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let preview = ImpactPlanner::preview_record_expense_retroactive(&snapshot, input)?;
            let pool_names = query_all_pool_names(conn)?;
            map_impact_preview_to_dto(conn, snapshot.revision, preview, &pool_names)
        })
    }

    pub fn preview_update_transaction(
        &self,
        transaction_id: &str,
        payload: &UpdateTransactionPayload,
        recorded_at: i64,
    ) -> Result<MutationImpactPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let preview = ImpactPlanner::preview_update_transaction(
                &snapshot,
                transaction_id,
                payload,
                recorded_at,
            )?;
            let pool_names = query_all_pool_names(conn)?;
            map_impact_preview_to_dto(conn, snapshot.revision, preview, &pool_names)
        })
    }

    pub fn preview_soft_delete_transaction(
        &self,
        transaction_id: &str,
    ) -> Result<MutationImpactPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let preview =
                ImpactPlanner::preview_soft_delete_transaction(&snapshot, transaction_id)?;
            let pool_names = query_all_pool_names(conn)?;
            map_impact_preview_to_dto(conn, snapshot.revision, preview, &pool_names)
        })
    }

    pub fn preview_restore_trash_group(
        &self,
        group_id: &str,
    ) -> Result<MutationImpactPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let preview = ImpactPlanner::preview_restore_trash_group(&snapshot, group_id)?;
            let pool_names = query_all_pool_names(conn)?;
            map_impact_preview_to_dto(conn, snapshot.revision, preview, &pool_names)
        })
    }

    pub fn preview_soft_delete_budget(
        &self,
        budget_id: &str,
    ) -> Result<BudgetDeletePreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let prev = ImpactPlanner::preview_soft_delete_budget(&snapshot, budget_id)?;
            Ok(BudgetDeletePreviewDto {
                revision: snapshot.revision,
                budget_id: prev.budget_id,
                budget_name: prev.budget_name,
                remaining_balance_cents: prev.remaining_balance.cents(),
                external_funded_remaining_cents: prev.external_funded_remaining.cents(),
                active_linked_expense_count: prev.active_linked_expense_count,
                trashed_linked_expense_group_count: prev.trashed_linked_expense_group_count,
                requires_evacuation: prev.requires_evacuation,
                savings_pool_id: prev.savings_pool_id,
                unallocated_pool_id: prev.unallocated_pool_id,
            })
        })
    }

    pub fn preview_purge_trash_group(
        &self,
        group_id: &str,
    ) -> Result<PurgeTrashGroupPreviewDto, CoreError> {
        self.with_read_tx(|conn| {
            let snapshot = load_snapshot_from_conn(conn)?;
            let prev = ImpactPlanner::preview_purge_trash_group(&snapshot, group_id)?;
            Ok(PurgeTrashGroupPreviewDto {
                revision: snapshot.revision,
                group_id: prev.group_id,
                has_budget_member: prev.has_budget_member,
                budget_id: prev.budget_id,
                budget_name: prev.budget_name,
                remaining_balance_cents: prev.remaining_balance.cents(),
                external_funded_remaining_cents: prev.external_funded_remaining.cents(),
                active_linked_expense_count: prev.active_linked_expense_count,
                trashed_linked_expense_group_count: prev.trashed_linked_expense_group_count,
                trashed_allocated_income_group_count: prev.trashed_allocated_income_group_count,
                requires_evacuation: prev.requires_evacuation,
                savings_pool_id: prev.savings_pool_id,
                unallocated_pool_id: prev.unallocated_pool_id,
            })
        })
    }

    pub fn read_theme_setting(&self) -> Result<ThemeMode, CoreError> {
        let conn = self.database().connection();
        let mut stmt = conn
            .prepare_cached("SELECT value FROM settings WHERE key = ?1")
            .map_err(db_err)?;
        let value: Option<String> = stmt
            .query_row(params![THEME_SETTING_KEY], |row| row.get(0))
            .optional()
            .map_err(db_err)?;
        match value {
            Some(raw) => ThemeMode::parse(&raw),
            None => Ok(ThemeMode::System),
        }
    }

    pub fn write_theme_setting(&mut self, theme: ThemeMode, now: i64) -> Result<(), CoreError> {
        let conn = self.database().connection();
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            )
            .map_err(db_err)?;
        stmt.execute(params![THEME_SETTING_KEY, theme.as_str(), now])
            .map_err(db_err)?;
        Ok(())
    }
}

fn db_err(err: rusqlite::Error) -> CoreError {
    CoreError::Storage(err.to_string())
}

fn map_recovery_analysis_to_dto(
    revision: u64,
    analysis: RecoveryAnalysis,
    pool_names: &HashMap<String, String>,
) -> RecoveryPreviewDto {
    let name_of = |pool_id: &str| -> String {
        pool_names
            .get(pool_id)
            .cloned()
            .unwrap_or_else(|| pool_id.to_owned())
    };
    RecoveryPreviewDto {
        revision,
        target_pool_name: name_of(&analysis.target_pool_id),
        target_pool_id: analysis.target_pool_id,
        original_outflow_cents: analysis.original_outflow.cents(),
        already_returned_to_target_cents: analysis.already_returned_to_target.cents(),
        outstanding_outflow_cents: analysis.outstanding_outflow.cents(),
        requested_amount_cents: analysis.requested_amount.cents(),
        same_origin_available_total_cents: analysis.same_origin_available_total.cents(),
        same_origin_planned_total_cents: analysis.same_origin_planned_total.cents(),
        shortfall_amount_cents: analysis.shortfall_amount.cents(),
        max_replacement_available_cents: analysis.max_replacement_available.cents(),
        max_recoverable_amount_cents: analysis.max_recoverable_amount.cents(),
        is_feasible: analysis.is_feasible,
        requires_replacement_selection: analysis.requires_replacement_selection,
        same_origin_legs: analysis
            .same_origin_legs
            .into_iter()
            .map(|l| SameOriginLegDto {
                pool_name: name_of(&l.pool_id),
                lot_id: l.lot_id,
                pool_id: l.pool_id,
                hop_depth: l.hop_depth,
                available_amount_cents: l.available_amount.cents(),
                planned_amount_cents: l.planned_amount.cents(),
            })
            .collect(),
        receiving_shortfalls: analysis
            .receiving_shortfalls
            .into_iter()
            .map(|s| ReceivingShortfallDto {
                pool_name: name_of(&s.pool_id),
                pool_id: s.pool_id,
                consumed_amount_cents: s.consumed_amount.cents(),
                deficit_absorbed_amount_cents: s.deficit_absorbed_amount.cents(),
                total_shortfall_cents: s.total_shortfall.cents(),
            })
            .collect(),
        replacement_candidates: analysis
            .replacement_candidates
            .into_iter()
            .map(|c| ReplacementCandidateDto {
                pool_name: name_of(&c.pool_id),
                lot_id: c.lot_id,
                pool_id: c.pool_id,
                origin_operation_id: c.origin_operation_id,
                created_order: c.created_order,
                created_at: c.created_at,
                available_amount_cents: c.available_amount.cents(),
                is_from_shortfall_pool: c.is_from_shortfall_pool,
            })
            .collect(),
        trace_nodes: analysis
            .trace_nodes
            .into_iter()
            .map(|n| ProvenanceTraceNodeDto {
                pool_name: name_of(&n.pool_id),
                lot_id: n.lot_id,
                parent_lot_id: n.parent_lot_id,
                pool_id: n.pool_id,
                hop_depth: n.hop_depth,
                initial_amount_cents: n.initial_amount.cents(),
                remaining_amount_cents: n.remaining_amount.cents(),
                net_consumed_amount_cents: n.net_consumed_amount.cents(),
                transferred_out_amount_cents: n.transferred_out_amount.cents(),
                returned_to_target: n.returned_to_target,
            })
            .collect(),
    }
}

fn map_impact_preview_to_dto(
    conn: &Connection,
    revision: u64,
    preview: ImpactPreview,
    pool_names: &HashMap<String, String>,
) -> Result<MutationImpactPreviewDto, CoreError> {
    let tx_map = batch_query_tx_summaries(conn, &preview.bundled_refund_ids)?;
    let bundled_refunds: Vec<TrashMemberSummaryDto> = preview
        .bundled_refund_ids
        .into_iter()
        .filter_map(|id| tx_map.get(&id).cloned())
        .collect();
    Ok(MutationImpactPreviewDto {
        revision,
        bundled_refunds,
        recovery_previews: preview
            .recovery_analyses
            .into_iter()
            .map(|a| map_recovery_analysis_to_dto(revision, a, pool_names))
            .collect(),
        overdraft_warnings: preview
            .overdraft_warnings
            .into_iter()
            .map(|w| OverdraftWarningDto {
                budget_id: w.budget_id,
                budget_name: w.budget_name,
                balance_before_cents: w.balance_before.cents(),
                deducted_amount_cents: w.deducted_amount.cents(),
                balance_after_cents: w.balance_after.cents(),
                overdraft_amount_cents: w.overdraft_amount.cents(),
            })
            .collect(),
        invalid_linked_budgets: preview
            .invalid_linked_budgets
            .into_iter()
            .map(|(budget_id, budget_name)| InvalidLinkedBudgetDto {
                budget_id,
                budget_name,
            })
            .collect(),
        requires_replacement_selection: preview.requires_replacement_selection,
        is_feasible: preview.is_feasible,
        blocking_reason: preview.blocking_reason,
    })
}

pub(crate) fn status_sort_rank(status: BudgetStatus) -> u8 {
    match status {
        BudgetStatus::Active => 0,
        BudgetStatus::Future => 1,
        BudgetStatus::Archived => 2,
        BudgetStatus::Deleted => 3,
    }
}

fn read_revision(conn: &Connection) -> Result<u64, CoreError> {
    let mut stmt = conn
        .prepare_cached("SELECT revision FROM ledger_meta WHERE id = 1")
        .map_err(db_err)?;
    let rev_i64: i64 = stmt.query_row([], |row| row.get(0)).map_err(db_err)?;
    u64::try_from(rev_i64).map_err(|_| {
        CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            format!("negative ledger revision: {rev_i64}"),
        )
    })
}

fn query_has_any_active_data(conn: &Connection) -> Result<bool, CoreError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM transactions WHERE deleted_at IS NULL) \
                 OR EXISTS(SELECT 1 FROM budgets WHERE status != 'deleted')",
        )
        .map_err(db_err)?;
    let exists: i64 = stmt.query_row([], |row| row.get(0)).map_err(db_err)?;
    Ok(exists != 0)
}

pub(crate) fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('%');
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out.push('%');
    out
}

fn build_tx_where_clause(
    filter: &LedgerFilter,
    alias: &str,
    include_kind: bool,
) -> (String, Vec<Value>) {
    let p = if alias.is_empty() {
        "transactions.".to_owned()
    } else {
        format!("{alias}.")
    };
    let mut clauses = vec![format!("{p}deleted_at IS NULL")];
    let mut args: Vec<Value> = Vec::new();

    if include_kind {
        if let Some(kind) = filter.kind {
            clauses.push(format!("{p}type = ?"));
            args.push(Value::Text(kind.as_str().to_owned()));
        }
    }
    if let Some(start) = filter.start_date {
        clauses.push(format!("{p}accounting_date >= ?"));
        args.push(Value::Text(start.to_iso_string()));
    }
    if let Some(end) = filter.end_date {
        clauses.push(format!("{p}accounting_date <= ?"));
        args.push(Value::Text(end.to_iso_string()));
    }
    if let Some(cat_id) = filter.category_id.as_deref() {
        if cat_id == UNCATEGORIZED_FILTER_KEY {
            clauses.push(format!("{p}category_id IS NULL"));
        } else {
            clauses.push(format!("{p}category_id = ?"));
            args.push(Value::Text(cat_id.to_owned()));
        }
    }
    if let Some(budget_id) = filter.budget_id.as_deref() {
        clauses.push(format!(
            "(EXISTS (SELECT 1 FROM expense_budget_links l WHERE l.expense_id = {p}id AND l.budget_id = ?) \
              OR ({p}type = 'refund' AND EXISTS (SELECT 1 FROM expense_budget_links l WHERE l.expense_id = {p}original_expense_id AND l.budget_id = ?)) \
              OR ({p}type = 'income' AND EXISTS (SELECT 1 FROM income_allocations a JOIN pools po ON po.id = a.target_pool_id WHERE a.income_id = {p}id AND po.budget_id = ?)))"
        ));
        args.push(Value::Text(budget_id.to_owned()));
        args.push(Value::Text(budget_id.to_owned()));
        args.push(Value::Text(budget_id.to_owned()));
    }
    if let Some(kw) = filter.keyword.as_deref() {
        let pat = escape_like_pattern(kw);
        clauses.push(format!(
            "({p}note LIKE ? ESCAPE '\\' OR {p}category_name_snapshot LIKE ? ESCAPE '\\')"
        ));
        args.push(Value::Text(pat.clone()));
        args.push(Value::Text(pat));
    }

    (clauses.join(" AND "), args)
}

fn query_period_totals(
    conn: &Connection,
    range: Option<DateRange>,
) -> Result<PeriodTotalsDto, CoreError> {
    let filter = LedgerFilter {
        start_date: range.map(DateRange::start),
        end_date: range.map(DateRange::end_inclusive),
        ..LedgerFilter::default()
    };
    query_period_totals_filtered(conn, &filter)
}

fn query_period_totals_filtered(
    conn: &Connection,
    filter: &LedgerFilter,
) -> Result<PeriodTotalsDto, CoreError> {
    // Summary strip ignores kind filter for coherent income/expense/net summary,
    // while strictly honoring date, category, budget, and keyword filters.
    let (where_sql, args) = build_tx_where_clause(filter, "t", false);
    let sum_sql = format!(
        "SELECT \
             COALESCE(SUM(CASE WHEN t.type = 'expense' THEN t.amount_cents ELSE 0 END), 0), \
             COALESCE(SUM(CASE WHEN t.type = 'income' THEN t.amount_cents ELSE 0 END), 0), \
             COALESCE(SUM(CASE WHEN t.type = 'refund' THEN t.amount_cents ELSE 0 END), 0) \
         FROM transactions t WHERE {where_sql}"
    );
    let (gross_expense_cents, total_income_cents, period_refund_arrivals_cents): (i64, i64, i64) = {
        let mut stmt = conn.prepare_cached(&sum_sql).map_err(db_err)?;
        stmt.query_row(params_from_iter(args.iter()), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(db_err)?
    };

    let (e_where, e_args) = build_tx_where_clause(filter, "e", false);
    let retro_sql = format!(
        "SELECT COALESCE(SUM(r.amount_cents), 0) \
         FROM transactions r \
         JOIN transactions e ON r.original_expense_id = e.id \
         WHERE r.deleted_at IS NULL AND r.type = 'refund' AND {e_where}"
    );
    let retroactive_refunds_cents: i64 = {
        let mut stmt = conn.prepare_cached(&retro_sql).map_err(db_err)?;
        stmt.query_row(params_from_iter(e_args.iter()), |row| row.get(0))
            .map_err(db_err)?
    };

    let net_expense = Money::from_cents(gross_expense_cents)
        .checked_sub(Money::from_cents(retroactive_refunds_cents))?;
    let net_cashflow = Money::from_cents(total_income_cents).checked_sub(net_expense)?;

    Ok(PeriodTotalsDto {
        gross_expense_cents,
        retroactive_refunds_cents,
        net_expense_cents: net_expense.cents(),
        total_income_cents,
        net_cashflow_cents: net_cashflow.cents(),
        period_refund_arrivals_cents,
    })
}

fn query_last_7_days(
    conn: &Connection,
    today: LedgerDate,
) -> Result<Vec<DailyExpensePointDto>, CoreError> {
    let start_date = today.add_days(-6)?;
    let start_s = start_date.to_iso_string();
    let end_s = today.to_iso_string();

    let mut gross_by_day: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT accounting_date, COALESCE(SUM(amount_cents), 0) \
                 FROM transactions \
                 WHERE deleted_at IS NULL AND type = 'expense' \
                   AND accounting_date BETWEEN ?1 AND ?2 \
                 GROUP BY accounting_date",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![start_s, end_s], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (date, sum) = row.map_err(db_err)?;
            gross_by_day.insert(date, sum);
        }
    }

    let mut refund_by_day: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT e.accounting_date, COALESCE(SUM(r.amount_cents), 0) \
                 FROM transactions r \
                 JOIN transactions e ON r.original_expense_id = e.id \
                 WHERE r.deleted_at IS NULL AND e.deleted_at IS NULL \
                   AND r.type = 'refund' AND e.accounting_date BETWEEN ?1 AND ?2 \
                 GROUP BY e.accounting_date",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![start_s, end_s], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (date, sum) = row.map_err(db_err)?;
            refund_by_day.insert(date, sum);
        }
    }

    let mut points = Vec::with_capacity(7);
    for offset in 0..=6 {
        let day = start_date.add_days(offset)?;
        let date_str = day.to_iso_string();
        let gross = *gross_by_day.get(&date_str).unwrap_or(&0);
        let retro = *refund_by_day.get(&date_str).unwrap_or(&0);
        let net = Money::from_cents(gross).checked_sub(Money::from_cents(retro))?;
        points.push(DailyExpensePointDto {
            date: date_str,
            label: format!("{:02}-{:02}", day.month(), day.day()),
            gross_expense_cents: gross,
            retroactive_refund_cents: retro,
            net_expense_cents: net.cents(),
        });
    }
    Ok(points)
}

fn query_statistics_trend(
    conn: &Connection,
    range: DateRange,
    bucket: StatisticsTrendBucket,
) -> Result<Vec<TrendPointDto>, CoreError> {
    let start_s = range.start().to_iso_string();
    let end_s = range.end_inclusive().to_iso_string();

    let key_expr = match bucket {
        StatisticsTrendBucket::Day => "accounting_date",
        StatisticsTrendBucket::Month => "substr(accounting_date, 1, 7)",
    };
    let e_key_expr = match bucket {
        StatisticsTrendBucket::Day => "e.accounting_date",
        StatisticsTrendBucket::Month => "substr(e.accounting_date, 1, 7)",
    };

    let mut gross_by_key: HashMap<String, i64> = HashMap::new();
    let mut income_by_key: HashMap<String, i64> = HashMap::new();
    {
        let sql = format!(
            "SELECT {key_expr} AS k, \
                    COALESCE(SUM(CASE WHEN type = 'expense' THEN amount_cents ELSE 0 END), 0), \
                    COALESCE(SUM(CASE WHEN type = 'income' THEN amount_cents ELSE 0 END), 0) \
             FROM transactions \
             WHERE deleted_at IS NULL AND type IN ('expense', 'income') \
               AND accounting_date BETWEEN ?1 AND ?2 \
             GROUP BY k"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![start_s, end_s], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let (k, g, i) = row.map_err(db_err)?;
            gross_by_key.insert(k.clone(), g);
            income_by_key.insert(k, i);
        }
    }

    let mut retro_by_key: HashMap<String, i64> = HashMap::new();
    {
        let sql = format!(
            "SELECT {e_key_expr} AS k, COALESCE(SUM(r.amount_cents), 0) \
             FROM transactions r \
             JOIN transactions e ON r.original_expense_id = e.id \
             WHERE r.deleted_at IS NULL AND e.deleted_at IS NULL \
               AND r.type = 'refund' AND e.accounting_date BETWEEN ?1 AND ?2 \
             GROUP BY k"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![start_s, end_s], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (k, v) = row.map_err(db_err)?;
            retro_by_key.insert(k, v);
        }
    }

    let mut points = Vec::new();
    match bucket {
        StatisticsTrendBucket::Day => {
            let mut d = range.start();
            while d <= range.end_inclusive() {
                let key = d.to_iso_string();
                let gross = *gross_by_key.get(&key).unwrap_or(&0);
                let retro = *retro_by_key.get(&key).unwrap_or(&0);
                let income = *income_by_key.get(&key).unwrap_or(&0);
                let net = Money::from_cents(gross).checked_sub(Money::from_cents(retro))?;
                points.push(TrendPointDto {
                    key,
                    label: format!("{:02}-{:02}", d.month(), d.day()),
                    gross_expense_cents: gross,
                    retroactive_refund_cents: retro,
                    net_expense_cents: net.cents(),
                    income_cents: income,
                });
                d = d.next_day()?;
            }
        }
        StatisticsTrendBucket::Month => {
            let mut y = range.start().year();
            let mut m = range.start().month();
            let end_ym = (range.end_inclusive().year(), range.end_inclusive().month());
            while (y, m) <= end_ym {
                let key = format!("{y:04}-{m:02}");
                let gross = *gross_by_key.get(&key).unwrap_or(&0);
                let retro = *retro_by_key.get(&key).unwrap_or(&0);
                let income = *income_by_key.get(&key).unwrap_or(&0);
                let net = Money::from_cents(gross).checked_sub(Money::from_cents(retro))?;
                points.push(TrendPointDto {
                    key,
                    label: format!("{m}月"),
                    gross_expense_cents: gross,
                    retroactive_refund_cents: retro,
                    net_expense_cents: net.cents(),
                    income_cents: income,
                });
                if m == 12 {
                    y += 1;
                    m = 1;
                } else {
                    m += 1;
                }
            }
        }
    }
    Ok(points)
}

fn query_category_breakdown(
    conn: &Connection,
    range: DateRange,
) -> Result<Vec<CategoryBreakdownItemDto>, CoreError> {
    let start_s = range.start().to_iso_string();
    let end_s = range.end_inclusive().to_iso_string();

    let mut stmt = conn
        .prepare_cached(
            "SELECT e.category_id, e.category_name_snapshot, \
                    COALESCE(SUM(e.amount_cents), 0) AS gross, \
                    COALESCE(SUM(COALESCE(rf.refunded_cents, 0)), 0) AS retro \
             FROM transactions e \
             LEFT JOIN ( \
                 SELECT original_expense_id, SUM(amount_cents) AS refunded_cents \
                 FROM transactions \
                 WHERE type = 'refund' AND deleted_at IS NULL \
                 GROUP BY original_expense_id \
             ) rf ON rf.original_expense_id = e.id \
             WHERE e.deleted_at IS NULL AND e.type = 'expense' \
               AND e.accounting_date BETWEEN ?1 AND ?2 \
             GROUP BY e.category_id, e.category_name_snapshot",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![start_s, end_s], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(db_err)?;

    let mut items = Vec::new();
    let mut total_positive_net: i128 = 0;
    for row in rows {
        let (category_id, category_name, gross, retro) = row.map_err(db_err)?;
        let net = Money::from_cents(gross)
            .checked_sub(Money::from_cents(retro))?
            .cents();
        if net > 0 {
            total_positive_net += i128::from(net);
        }
        items.push(CategoryBreakdownItemDto {
            category_id,
            category_name,
            gross_expense_cents: gross,
            retroactive_refunds_cents: retro,
            net_expense_cents: net,
            share_bps: 0,
        });
    }

    if total_positive_net > 0 {
        for item in &mut items {
            if item.net_expense_cents > 0 {
                let bps = (i128::from(item.net_expense_cents) * 10_000 + total_positive_net / 2)
                    / total_positive_net;
                item.share_bps = u32::try_from(bps).unwrap_or(10_000);
            }
        }
    }

    items.sort_by(|a, b| {
        b.net_expense_cents
            .cmp(&a.net_expense_cents)
            .then_with(|| a.category_name.cmp(&b.category_name))
    });
    Ok(items)
}

fn shift_ym(year: i32, month: u8, delta_months: i32) -> (i32, u8) {
    let total = year * 12 + (i32::from(month) - 1) + delta_months;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u8;
    (ny, nm)
}

fn month_start_epoch_utc(year: i32, month: u8) -> Result<i64, CoreError> {
    let d = LedgerDate::new(year, month, 1)?;
    Ok(d.to_epoch_days() * SECONDS_PER_DAY - SHANGHAI_OFFSET_SECONDS)
}

fn query_monthly_savings_trend(
    conn: &Connection,
    savings_pool_id: &str,
    range: DateRange,
) -> Result<Vec<MonthlySavingsPointDto>, CoreError> {
    let end_ym = (range.end_inclusive().year(), range.end_inclusive().month());
    let range_start_ym = (range.start().year(), range.start().month());
    let trailing_6_start = shift_ym(end_ym.0, end_ym.1, -5);
    let start_ym = if range_start_ym < trailing_6_start {
        range_start_ym
    } else {
        trailing_6_start
    };
    let next_after_end = shift_ym(end_ym.0, end_ym.1, 1);

    let start_epoch = month_start_epoch_utc(start_ym.0, start_ym.1)?;
    let end_epoch = month_start_epoch_utc(next_after_end.0, next_after_end.1)?;

    let opening_initial: i64 = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT COALESCE(SUM(delta_cents), 0) FROM postings \
                 WHERE pool_id = ?1 AND created_at < ?2",
            )
            .map_err(db_err)?;
        stmt.query_row(params![savings_pool_id, start_epoch], |r| r.get(0))
            .map_err(db_err)?
    };

    let mut flows_by_month: HashMap<String, (i64, i64)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT strftime('%Y-%m', created_at + ?1, 'unixepoch') AS ym, \
                        COALESCE(SUM(CASE WHEN delta_cents > 0 THEN delta_cents ELSE 0 END), 0), \
                        COALESCE(SUM(CASE WHEN delta_cents < 0 THEN -delta_cents ELSE 0 END), 0) \
                 FROM postings \
                 WHERE pool_id = ?2 AND created_at >= ?3 AND created_at < ?4 \
                 GROUP BY ym",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![
                    SHANGHAI_OFFSET_SECONDS,
                    savings_pool_id,
                    start_epoch,
                    end_epoch
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .map_err(db_err)?;
        for row in rows {
            let (ym, inf, outf) = row.map_err(db_err)?;
            flows_by_month.insert(ym, (inf, outf));
        }
    }

    let mut points = Vec::new();
    let mut running = Money::from_cents(opening_initial);
    let mut cur = start_ym;
    while cur <= end_ym {
        let key = format!("{:04}-{:02}", cur.0, cur.1);
        let (inflow_cents, outflow_cents) = *flows_by_month.get(&key).unwrap_or(&(0, 0));
        let net_change =
            Money::from_cents(inflow_cents).checked_sub(Money::from_cents(outflow_cents))?;
        let closing = running.checked_add(net_change)?;
        points.push(MonthlySavingsPointDto {
            month: key,
            label: format!("{:02}月", cur.1),
            opening_balance_cents: running.cents(),
            inflow_cents,
            outflow_cents,
            net_change_cents: net_change.cents(),
            closing_balance_cents: closing.cents(),
        });
        running = closing;
        cur = shift_ym(cur.0, cur.1, 1);
    }
    Ok(points)
}

fn batch_query_budget_change_counts(
    conn: &Connection,
    budget_ids: &[String],
) -> Result<HashMap<String, u64>, CoreError> {
    let mut map = HashMap::new();
    if budget_ids.is_empty() {
        return Ok(map);
    }
    for chunk in budget_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT budget_id, COUNT(*) FROM budget_changes \
             WHERE budget_id IN ({}) GROUP BY budget_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (bid, cnt) = row.map_err(db_err)?;
            map.insert(bid, u64::try_from(cnt).unwrap_or(0));
        }
    }
    Ok(map)
}

struct NormalizedSelectedIds {
    ids: Vec<String>,
    truncated: bool,
}

fn normalize_selected_ids(ids: &[String]) -> NormalizedSelectedIds {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut truncated = false;
    for raw in ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            if out.len() >= MAX_SELECTED_OPTION_IDS {
                truncated = true;
                break;
            }
            out.push(trimmed.to_owned());
        }
    }
    NormalizedSelectedIds {
        ids: out,
        truncated,
    }
}

fn batch_query_category_tx_counts(
    conn: &Connection,
    category_ids: &[String],
) -> Result<HashMap<String, u64>, CoreError> {
    let mut map: HashMap<String, u64> = HashMap::new();
    if category_ids.is_empty() {
        return Ok(map);
    }
    for chunk in category_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT category_id, COUNT(*) FROM transactions \
             WHERE deleted_at IS NULL AND category_id IN ({}) \
             GROUP BY category_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (cid, cnt) = row.map_err(db_err)?;
            map.insert(cid, u64::try_from(cnt).unwrap_or(0));
        }
    }
    Ok(map)
}

pub(crate) fn query_categories_by_ids(
    conn: &Connection,
    ids: &[String],
) -> Result<Vec<CategoryItemDto>, CoreError> {
    let dedup = normalize_selected_ids(ids).ids;
    if dedup.is_empty() {
        return Ok(Vec::new());
    }
    let mut raw: Vec<(String, String, bool, i64)> = Vec::new();
    for chunk in dedup.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT id, name, is_preset, sort_order FROM categories \
             WHERE deleted_at IS NULL AND id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? != 0,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            raw.push(row.map_err(db_err)?);
        }
    }
    raw.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
    let fetched_ids: Vec<String> = raw.iter().map(|(id, ..)| id.clone()).collect();
    let tx_counts = batch_query_category_tx_counts(conn, &fetched_ids)?;
    Ok(raw
        .into_iter()
        .map(|(id, name, is_preset, _)| {
            let tx_count = tx_counts.get(&id).copied().unwrap_or(0);
            CategoryItemDto {
                id,
                name,
                is_preset,
                tx_count,
            }
        })
        .collect())
}

pub(crate) type OptionPageTuple<T> = (u64, u32, u32, bool, Vec<T>, Vec<T>);

pub(crate) fn query_category_options_in_tx(
    conn: &Connection,
    keyword: Option<&str>,
    limit: u32,
    offset: u32,
    selected_ids: &[String],
) -> Result<OptionPageTuple<CategoryItemDto>, CoreError> {
    let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
    let trimmed_kw = keyword.map(str::trim).filter(|s| !s.is_empty());
    let (where_sql, mut args): (String, Vec<Value>) = if let Some(kw) = trimmed_kw {
        (
            "c.deleted_at IS NULL AND c.name LIKE ? ESCAPE '\\'".to_owned(),
            vec![Value::Text(escape_like_pattern(kw))],
        )
    } else {
        ("c.deleted_at IS NULL".to_owned(), Vec::new())
    };

    let count_sql = format!("SELECT COUNT(*) FROM categories c WHERE {where_sql}");
    let total_count_i64: i64 = conn
        .prepare_cached(&count_sql)
        .map_err(db_err)?
        .query_row(params_from_iter(args.iter()), |r| r.get(0))
        .map_err(db_err)?;
    let total_count = u64::try_from(total_count_i64).unwrap_or(0);
    let effective_offset = if total_count == 0 {
        0
    } else if u64::from(offset) >= total_count {
        let last_page = (total_count - 1) / u64::from(clamped_limit);
        u32::try_from(last_page * u64::from(clamped_limit)).unwrap_or(0)
    } else {
        offset
    };

    args.push(Value::Integer(i64::from(clamped_limit)));
    args.push(Value::Integer(i64::from(effective_offset)));
    let list_sql = format!(
        "SELECT c.id, c.name, c.is_preset FROM categories c \
         WHERE {where_sql} \
         ORDER BY c.sort_order ASC, c.id ASC \
         LIMIT ? OFFSET ?"
    );
    let raw_page: Vec<(String, String, bool)> = {
        let mut stmt = conn.prepare_cached(&list_sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? != 0,
                ))
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let dedup_selected = normalize_selected_ids(selected_ids).ids;
    let page_id_set: HashSet<&str> = raw_page.iter().map(|(id, ..)| id.as_str()).collect();
    let missing_selected: Vec<String> = dedup_selected
        .iter()
        .filter(|id| !page_id_set.contains(id.as_str()))
        .cloned()
        .collect();

    let mut raw_missing: Vec<(String, String, bool, i64)> = Vec::new();
    for chunk in missing_selected.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT id, name, is_preset, sort_order FROM categories \
             WHERE deleted_at IS NULL AND id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? != 0,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            raw_missing.push(row.map_err(db_err)?);
        }
    }
    raw_missing.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));

    let mut all_ids_for_counts: Vec<String> = raw_page.iter().map(|(id, ..)| id.clone()).collect();
    for (id, ..) in &raw_missing {
        all_ids_for_counts.push(id.clone());
    }
    let tx_counts = batch_query_category_tx_counts(conn, &all_ids_for_counts)?;

    let items: Vec<CategoryItemDto> = raw_page
        .into_iter()
        .map(|(id, name, is_preset)| {
            let tx_count = tx_counts.get(&id).copied().unwrap_or(0);
            CategoryItemDto {
                id,
                name,
                is_preset,
                tx_count,
            }
        })
        .collect();

    let mut by_id: HashMap<&str, &CategoryItemDto> =
        items.iter().map(|c| (c.id.as_str(), c)).collect();
    let missing_items: Vec<CategoryItemDto> = raw_missing
        .into_iter()
        .map(|(id, name, is_preset, _)| {
            let tx_count = tx_counts.get(&id).copied().unwrap_or(0);
            CategoryItemDto {
                id,
                name,
                is_preset,
                tx_count,
            }
        })
        .collect();
    for c in &missing_items {
        by_id.insert(c.id.as_str(), c);
    }

    let selected_items: Vec<CategoryItemDto> = dedup_selected
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).map(|c| (*c).clone()))
        .collect();

    let has_more = u64::from(effective_offset).saturating_add(items.len() as u64) < total_count;
    Ok((
        total_count,
        clamped_limit,
        effective_offset,
        has_more,
        items,
        selected_items,
    ))
}

type RawBudgetSummaryRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    i64,
    i64,
);

fn batch_query_pool_balances(
    conn: &Connection,
    pool_ids: &[String],
) -> Result<HashMap<String, i64>, CoreError> {
    let mut map: HashMap<String, i64> = HashMap::new();
    if pool_ids.is_empty() {
        return Ok(map);
    }
    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT pool_id, COALESCE(SUM(delta_cents), 0) FROM postings \
             WHERE pool_id IN ({}) GROUP BY pool_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (pid, bal) = row.map_err(db_err)?;
            map.insert(pid, bal);
        }
    }
    Ok(map)
}

fn batch_query_budget_net_spent(
    conn: &Connection,
    budget_ids: &[String],
) -> Result<HashMap<String, i64>, CoreError> {
    let mut map: HashMap<String, i64> = HashMap::new();
    if budget_ids.is_empty() {
        return Ok(map);
    }
    for chunk in budget_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT l.budget_id, \
                    COALESCE(SUM(l.deducted_amount_cents), 0) - COALESCE(SUM( \
                        (SELECT COALESCE(SUM(r.amount_cents), 0) \
                         FROM transactions r \
                         WHERE r.original_expense_id = e.id \
                           AND r.type = 'refund' \
                           AND r.deleted_at IS NULL) \
                    ), 0) AS net_spent_cents \
             FROM expense_budget_links l \
             JOIN transactions e ON e.id = l.expense_id AND e.deleted_at IS NULL AND e.type = 'expense' \
             WHERE l.budget_id IN ({}) \
             GROUP BY l.budget_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (bid, spent) = row.map_err(db_err)?;
            map.insert(bid, spent);
        }
    }
    Ok(map)
}

fn build_budget_summary_dtos(
    conn: &Connection,
    today: LedgerDate,
    raw_rows: Vec<RawBudgetSummaryRow>,
) -> Result<Vec<BudgetSummaryDto>, CoreError> {
    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }
    let budget_ids: Vec<String> = raw_rows.iter().map(|r| r.0.clone()).collect();
    let pool_ids: Vec<String> = raw_rows.iter().map(|r| r.1.clone()).collect();
    let pool_balances = batch_query_pool_balances(conn, &pool_ids)?;
    let net_spent_by_budget = batch_query_budget_net_spent(conn, &budget_ids)?;

    let mut out = Vec::with_capacity(raw_rows.len());
    for (
        id,
        pool_id,
        name,
        amount_cents,
        start_s,
        end_s,
        status_s,
        gen_i64,
        settled_carried_cents,
    ) in raw_rows
    {
        let start_date = LedgerDate::parse(&start_s)?;
        let end_date = LedgerDate::parse(&end_s)?;
        let range = DateRange::new(start_date, end_date)?;
        let persisted_status = BudgetStatus::parse(&status_s)?;
        let status = if persisted_status == BudgetStatus::Archived {
            BudgetStatus::Archived
        } else {
            derive_budget_status(range, today, false)
        };
        let balance_cents = *pool_balances.get(&pool_id).unwrap_or(&0);
        let spent_cents = *net_spent_by_budget.get(&id).unwrap_or(&0);
        let total_funded_cents = Money::from_cents(balance_cents)
            .checked_add(Money::from_cents(spent_cents))?
            .checked_add(Money::from_cents(settled_carried_cents))?
            .cents()
            .max(0);
        out.push(BudgetSummaryDto {
            id,
            pool_id,
            name,
            amount_cents,
            total_funded_cents,
            balance_cents,
            spent_cents,
            start_date,
            end_date,
            status,
            is_overdraft: balance_cents < 0,
            lifecycle_generation: u32::try_from(gen_i64).unwrap_or(1),
            settled_carried_cents,
        });
    }
    Ok(out)
}

fn fetch_raw_budgets_by_ids_or_pools(
    conn: &Connection,
    budget_ids: &[String],
    pool_ids: &[String],
    include_deleted: bool,
) -> Result<Vec<RawBudgetSummaryRow>, CoreError> {
    let mut rows_out: Vec<RawBudgetSummaryRow> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let deleted_clause = if include_deleted {
        ""
    } else {
        " AND b.status != 'deleted'"
    };

    for chunk in budget_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT b.id, b.pool_id, b.name, b.amount_cents, b.start_date, b.end_date, \
                    b.status, b.lifecycle_generation, COALESCE(s.carried_amount_cents, 0) \
             FROM budgets b \
             LEFT JOIN budget_settlements s \
               ON s.budget_id = b.id AND s.lifecycle_generation = b.lifecycle_generation \
             WHERE b.id IN ({}){deleted_clause}",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let item = row.map_err(db_err)?;
            if seen_ids.insert(item.0.clone()) {
                rows_out.push(item);
            }
        }
    }

    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT b.id, b.pool_id, b.name, b.amount_cents, b.start_date, b.end_date, \
                    b.status, b.lifecycle_generation, COALESCE(s.carried_amount_cents, 0) \
             FROM budgets b \
             LEFT JOIN budget_settlements s \
               ON s.budget_id = b.id AND s.lifecycle_generation = b.lifecycle_generation \
             WHERE b.pool_id IN ({}){deleted_clause}",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let item = row.map_err(db_err)?;
            if seen_ids.insert(item.0.clone()) {
                rows_out.push(item);
            }
        }
    }

    Ok(rows_out)
}

pub(crate) fn query_budgets_by_ids_or_pools(
    conn: &Connection,
    today: LedgerDate,
    budget_ids: &[String],
    pool_ids: &[String],
    include_deleted: bool,
) -> Result<Vec<BudgetSummaryDto>, CoreError> {
    let dedup_bids = normalize_selected_ids(budget_ids).ids;
    let dedup_pids = normalize_selected_ids(pool_ids).ids;
    if dedup_bids.is_empty() && dedup_pids.is_empty() {
        return Ok(Vec::new());
    }
    let raw = fetch_raw_budgets_by_ids_or_pools(conn, &dedup_bids, &dedup_pids, include_deleted)?;
    let mut dtos = build_budget_summary_dtos(conn, today, raw)?;
    dtos.sort_by(|a, b| {
        status_sort_rank(a.status)
            .cmp(&status_sort_rank(b.status))
            .then_with(|| a.end_date.cmp(&b.end_date))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(dtos)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn query_budget_options_in_tx(
    conn: &Connection,
    today: LedgerDate,
    keyword: Option<&str>,
    include_archived: bool,
    limit: u32,
    offset: u32,
    selected_budget_ids: &[String],
    selected_pool_ids: &[String],
) -> Result<OptionPageTuple<BudgetSummaryDto>, CoreError> {
    let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
    let today_iso = today.to_iso_string();
    let trimmed_kw = keyword.map(str::trim).filter(|s| !s.is_empty());

    let mut clauses = vec!["b.status != 'deleted'".to_owned()];
    let mut where_args: Vec<Value> = Vec::new();
    if !include_archived {
        clauses.push("b.status != 'archived' AND b.end_date >= ?".to_owned());
        where_args.push(Value::Text(today_iso.clone()));
    }
    if let Some(kw) = trimmed_kw {
        clauses.push("b.name LIKE ? ESCAPE '\\'".to_owned());
        where_args.push(Value::Text(escape_like_pattern(kw)));
    }
    let where_sql = clauses.join(" AND ");

    let count_sql = format!("SELECT COUNT(*) FROM budgets b WHERE {where_sql}");
    let total_count_i64: i64 = conn
        .prepare_cached(&count_sql)
        .map_err(db_err)?
        .query_row(params_from_iter(where_args.iter()), |r| r.get(0))
        .map_err(db_err)?;
    let total_count = u64::try_from(total_count_i64).unwrap_or(0);
    let effective_offset = if total_count == 0 {
        0
    } else if u64::from(offset) >= total_count {
        let last_page = (total_count - 1) / u64::from(clamped_limit);
        u32::try_from(last_page * u64::from(clamped_limit)).unwrap_or(0)
    } else {
        offset
    };

    let mut list_args: Vec<Value> = where_args;
    list_args.push(Value::Text(today_iso.clone()));
    list_args.push(Value::Text(today_iso));
    list_args.push(Value::Integer(i64::from(clamped_limit)));
    list_args.push(Value::Integer(i64::from(effective_offset)));
    let list_sql = format!(
        "SELECT b.id, b.pool_id, b.name, b.amount_cents, b.start_date, b.end_date, \
                b.status, b.lifecycle_generation, COALESCE(s.carried_amount_cents, 0) \
         FROM budgets b \
         LEFT JOIN budget_settlements s \
           ON s.budget_id = b.id AND s.lifecycle_generation = b.lifecycle_generation \
         WHERE {where_sql} \
         ORDER BY CASE \
             WHEN b.status = 'archived' OR b.end_date < ? THEN 2 \
             WHEN b.start_date > ? THEN 1 \
             ELSE 0 \
         END ASC, b.end_date ASC, b.id ASC \
         LIMIT ? OFFSET ?"
    );
    let raw_page: Vec<RawBudgetSummaryRow> = {
        let mut stmt = conn.prepare_cached(&list_sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(list_args.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let dedup_bids = normalize_selected_ids(selected_budget_ids).ids;
    let dedup_pids = normalize_selected_ids(selected_pool_ids).ids;
    let page_bids: HashSet<&str> = raw_page.iter().map(|r| r.0.as_str()).collect();
    let page_pids: HashSet<&str> = raw_page.iter().map(|r| r.1.as_str()).collect();
    let missing_bids: Vec<String> = dedup_bids
        .iter()
        .filter(|id| !page_bids.contains(id.as_str()))
        .cloned()
        .collect();
    let missing_pids: Vec<String> = dedup_pids
        .iter()
        .filter(|id| !page_pids.contains(id.as_str()))
        .cloned()
        .collect();

    let raw_missing = if missing_bids.is_empty() && missing_pids.is_empty() {
        Vec::new()
    } else {
        fetch_raw_budgets_by_ids_or_pools(conn, &missing_bids, &missing_pids, false)?
    };

    let page_len = raw_page.len();
    let mut combined = raw_page;
    combined.extend(raw_missing);
    let mut built = build_budget_summary_dtos(conn, today, combined)?;
    let extra_items = built.split_off(page_len);
    let items = built;

    let want_bids: HashSet<&str> = dedup_bids.iter().map(String::as_str).collect();
    let want_pids: HashSet<&str> = dedup_pids.iter().map(String::as_str).collect();
    let mut selected_items: Vec<BudgetSummaryDto> = items
        .iter()
        .chain(extra_items.iter())
        .filter(|b| want_bids.contains(b.id.as_str()) || want_pids.contains(b.pool_id.as_str()))
        .cloned()
        .collect();
    selected_items.sort_by(|a, b| {
        status_sort_rank(a.status)
            .cmp(&status_sort_rank(b.status))
            .then_with(|| a.end_date.cmp(&b.end_date))
            .then_with(|| a.id.cmp(&b.id))
    });

    let has_more = u64::from(effective_offset).saturating_add(items.len() as u64) < total_count;
    Ok((
        total_count,
        clamped_limit,
        effective_offset,
        has_more,
        items,
        selected_items,
    ))
}

fn query_transaction_count_filtered(
    conn: &Connection,
    filter: &LedgerFilter,
) -> Result<u64, CoreError> {
    let (where_sql, args) = build_tx_where_clause(filter, "t", true);
    let sql = format!("SELECT COUNT(*) FROM transactions t WHERE {where_sql}");
    let mut stmt = conn.prepare_cached(&sql).map_err(db_err)?;
    let count_i64: i64 = stmt
        .query_row(params_from_iter(args.iter()), |row| row.get(0))
        .map_err(db_err)?;
    Ok(u64::try_from(count_i64).unwrap_or(0))
}

fn query_transactions_filtered(
    conn: &Connection,
    filter: &LedgerFilter,
    limit: u32,
    offset: u32,
) -> Result<Vec<TransactionItemDto>, CoreError> {
    let (where_sql, mut args) = build_tx_where_clause(filter, "t", true);
    args.push(Value::Integer(i64::from(limit)));
    args.push(Value::Integer(i64::from(offset)));
    let sql = format!(
        "SELECT t.id, t.type, t.amount_cents, t.occurred_at, t.accounting_date, t.recorded_at, \
                t.category_id, t.category_name_snapshot, t.original_expense_id, t.note \
         FROM transactions t \
         WHERE {where_sql} \
         ORDER BY t.accounting_date DESC, t.recorded_at DESC, t.id DESC \
         LIMIT ? OFFSET ?"
    );

    let raw_rows = {
        let mut stmt = conn.prepare_cached(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), map_tx_row)
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };
    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }

    // W30: Collect IDs and batch-fetch related rows (constant query count per page).
    let mut expense_ids = Vec::new();
    let mut income_ids = Vec::new();
    for (id, type_s, ..) in &raw_rows {
        if type_s == "expense" {
            expense_ids.push(id.clone());
        } else if type_s == "income" {
            income_ids.push(id.clone());
        }
    }
    let mut links_map = batch_query_expense_links(conn, &expense_ids)?;
    let refunded_map = batch_query_refunded_totals(conn, &expense_ids)?;
    let mut allocs_map = batch_query_income_allocations(conn, &income_ids)?;

    let mut items = Vec::with_capacity(raw_rows.len());
    for (
        id,
        type_s,
        amount_cents,
        occurred_at,
        accounting_date_s,
        recorded_at,
        category_id,
        category_name_snapshot,
        original_expense_id,
        note,
    ) in raw_rows
    {
        let kind = TransactionKind::parse(&type_s)?;
        let accounting_date = LedgerDate::parse(&accounting_date_s)?;

        let (linked_budgets, refunded_cents, refundable_cents) = if kind == TransactionKind::Expense
        {
            let links = links_map.remove(&id).unwrap_or_default();
            let refunded = *refunded_map.get(&id).unwrap_or(&0);
            let refundable = Money::from_cents(amount_cents)
                .checked_sub(Money::from_cents(refunded))?
                .cents()
                .max(0);
            (links, refunded, refundable)
        } else {
            (Vec::new(), 0, 0)
        };

        let income_allocations = if kind == TransactionKind::Income {
            allocs_map.remove(&id).unwrap_or_default()
        } else {
            Vec::new()
        };

        items.push(TransactionItemDto {
            id,
            kind,
            amount_cents,
            occurred_at,
            accounting_date,
            recorded_at,
            category_id,
            category_name_snapshot,
            original_expense_id,
            note,
            linked_budgets,
            income_allocations,
            refunded_cents,
            refundable_cents,
        });
    }
    Ok(items)
}

#[allow(clippy::type_complexity)]
fn map_tx_row(
    row: &rusqlite::Row<'_>,
) -> Result<
    (
        String,
        String,
        i64,
        i64,
        String,
        i64,
        Option<String>,
        String,
        Option<String>,
        String,
    ),
    rusqlite::Error,
> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

pub(crate) fn placeholders(count: usize) -> String {
    let mut s = String::with_capacity(count * 2);
    for i in 0..count {
        if i > 0 {
            s.push(',');
        }
        s.push('?');
    }
    s
}

fn batch_query_expense_links(
    conn: &Connection,
    expense_ids: &[String],
) -> Result<HashMap<String, Vec<LinkedBudgetTagDto>>, CoreError> {
    let mut map: HashMap<String, Vec<LinkedBudgetTagDto>> = HashMap::new();
    if expense_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT l.expense_id, l.budget_id, COALESCE(b.name, l.budget_id), l.deducted_amount_cents, \
                CASE WHEN b.status IS NULL OR b.status = 'deleted' THEN 1 ELSE 0 END AS is_deleted \
         FROM expense_budget_links l \
         LEFT JOIN budgets b ON b.id = l.budget_id \
         WHERE l.expense_id IN ({}) \
         ORDER BY l.expense_id ASC, b.name ASC, l.budget_id ASC",
        placeholders(expense_ids.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params_from_iter(expense_ids.iter()), |row| {
            let is_del: i64 = row.get(4)?;
            Ok((
                row.get::<_, String>(0)?,
                LinkedBudgetTagDto {
                    budget_id: row.get(1)?,
                    budget_name: row.get(2)?,
                    deducted_amount_cents: row.get(3)?,
                    is_deleted: is_del != 0,
                },
            ))
        })
        .map_err(db_err)?;
    for row in rows {
        let (eid, tag) = row.map_err(db_err)?;
        map.entry(eid).or_default().push(tag);
    }
    Ok(map)
}

fn batch_query_income_allocations(
    conn: &Connection,
    income_ids: &[String],
) -> Result<HashMap<String, Vec<IncomeAllocationViewDto>>, CoreError> {
    let mut map: HashMap<String, Vec<IncomeAllocationViewDto>> = HashMap::new();
    if income_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT a.income_id, a.target_pool_id, p.kind, \
                CASE p.kind \
                    WHEN 'savings' THEN '储蓄资金池' \
                    WHEN 'unallocated' THEN '未分配资金池' \
                    ELSE COALESCE(b.name, a.target_pool_id) \
                END AS target_name, \
                a.amount_cents \
         FROM income_allocations a \
         JOIN pools p ON p.id = a.target_pool_id \
         LEFT JOIN budgets b ON b.id = p.budget_id \
         WHERE a.income_id IN ({}) \
         ORDER BY a.income_id ASC, a.id ASC",
        placeholders(income_ids.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params_from_iter(income_ids.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                IncomeAllocationViewDto {
                    target_pool_id: row.get(1)?,
                    target_kind: row.get(2)?,
                    target_name: row.get(3)?,
                    amount_cents: row.get(4)?,
                },
            ))
        })
        .map_err(db_err)?;
    for row in rows {
        let (iid, dto) = row.map_err(db_err)?;
        map.entry(iid).or_default().push(dto);
    }
    Ok(map)
}

fn batch_query_refunded_totals(
    conn: &Connection,
    expense_ids: &[String],
) -> Result<HashMap<String, i64>, CoreError> {
    let mut map: HashMap<String, i64> = HashMap::new();
    if expense_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT original_expense_id, COALESCE(SUM(amount_cents), 0) \
         FROM transactions \
         WHERE original_expense_id IN ({}) AND type = 'refund' AND deleted_at IS NULL \
         GROUP BY original_expense_id",
        placeholders(expense_ids.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params_from_iter(expense_ids.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(db_err)?;
    for row in rows {
        let (eid, sum) = row.map_err(db_err)?;
        map.insert(eid, sum);
    }
    Ok(map)
}

fn batch_query_postings_by_ops(
    conn: &Connection,
    op_ids: &[String],
) -> Result<HashMap<String, Vec<(String, i64)>>, CoreError> {
    let mut map: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    if op_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT operation_id, pool_id, delta_cents \
         FROM postings WHERE operation_id IN ({}) \
         ORDER BY operation_id ASC, id ASC",
        placeholders(op_ids.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params_from_iter(op_ids.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(db_err)?;
    for row in rows {
        let (oid, pid, delta) = row.map_err(db_err)?;
        map.entry(oid).or_default().push((pid, delta));
    }
    Ok(map)
}

fn batch_query_tx_summaries(
    conn: &Connection,
    tx_ids: &[String],
) -> Result<HashMap<String, TrashMemberSummaryDto>, CoreError> {
    let mut map = HashMap::new();
    if tx_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT id, type, amount_cents, accounting_date, category_name_snapshot, note \
         FROM transactions WHERE id IN ({})",
        placeholders(tx_ids.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params_from_iter(tx_ids.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(db_err)?;
    for row in rows {
        let (id, type_s, amount_cents, date_s, cat_snap, note) = row.map_err(db_err)?;
        let tx_kind = TransactionKind::parse(&type_s)?;
        map.insert(
            id.clone(),
            TrashMemberSummaryDto {
                kind: "transaction".to_owned(),
                id,
                title: cat_snap,
                tx_kind: Some(tx_kind),
                amount_cents,
                accounting_date: Some(LedgerDate::parse(&date_s)?),
                note,
            },
        );
    }
    Ok(map)
}

fn batch_query_budget_trash_summaries(
    conn: &Connection,
    budget_ids: &[String],
) -> Result<HashMap<String, TrashMemberSummaryDto>, CoreError> {
    let mut map = HashMap::new();
    if budget_ids.is_empty() {
        return Ok(map);
    }
    let sql = format!(
        "SELECT id, name, amount_cents, start_date, end_date FROM budgets WHERE id IN ({})",
        placeholders(budget_ids.len())
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(params_from_iter(budget_ids.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(db_err)?;
    for row in rows {
        let (id, name, amount_cents, start_s, end_s) = row.map_err(db_err)?;
        map.insert(
            id.clone(),
            TrashMemberSummaryDto {
                kind: "budget".to_owned(),
                id,
                title: name,
                tx_kind: None,
                amount_cents,
                accounting_date: None,
                note: format!("{start_s}~{end_s}"),
            },
        );
    }
    Ok(map)
}

fn query_refundable_expenses(
    conn: &Connection,
    limit: u32,
    selected_expense_id: Option<&str>,
) -> Result<Vec<RefundableExpenseOptionDto>, CoreError> {
    let mut raw_rows = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT e.id, e.accounting_date, e.category_name_snapshot, e.amount_cents, \
                        COALESCE(SUM(r.amount_cents), 0) AS refunded_cents, e.note \
                 FROM transactions e \
                 LEFT JOIN transactions r \
                   ON r.original_expense_id = e.id AND r.type = 'refund' AND r.deleted_at IS NULL \
                 WHERE e.type = 'expense' AND e.deleted_at IS NULL \
                 GROUP BY e.id \
                 HAVING e.amount_cents - COALESCE(SUM(r.amount_cents), 0) > 0 \
                 ORDER BY e.accounting_date DESC, e.recorded_at DESC, e.id DESC \
                 LIMIT ?1",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![i64::from(limit)], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let normalized_selected = selected_expense_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sel_id) = normalized_selected {
        if !raw_rows.iter().any(|(id, ..)| id == sel_id) {
            let extra = {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT e.id, e.accounting_date, e.category_name_snapshot, e.amount_cents, \
                                COALESCE(SUM(r.amount_cents), 0) AS refunded_cents, e.note \
                         FROM transactions e \
                         LEFT JOIN transactions r \
                           ON r.original_expense_id = e.id AND r.type = 'refund' AND r.deleted_at IS NULL \
                         WHERE e.id = ?1 AND e.type = 'expense' AND e.deleted_at IS NULL \
                         GROUP BY e.id \
                         HAVING e.amount_cents - COALESCE(SUM(r.amount_cents), 0) > 0",
                    )
                    .map_err(db_err)?;
                stmt.query_row(params![sel_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                })
                .optional()
                .map_err(db_err)?
            };
            if let Some(row) = extra {
                raw_rows.push(row);
            }
        }
    }

    let ids: Vec<String> = raw_rows.iter().map(|(id, ..)| id.clone()).collect();
    let mut links_map = batch_query_expense_links(conn, &ids)?;

    let mut out = Vec::with_capacity(raw_rows.len());
    for (id, date_s, category_name_snapshot, amount_cents, refunded_cents, note) in raw_rows {
        let accounting_date = LedgerDate::parse(&date_s)?;
        let refundable_cents = Money::from_cents(amount_cents)
            .checked_sub(Money::from_cents(refunded_cents))?
            .cents();
        let linked_budget_names = links_map
            .remove(&id)
            .unwrap_or_default()
            .into_iter()
            .map(|l| l.budget_name)
            .collect();
        out.push(RefundableExpenseOptionDto {
            id,
            accounting_date,
            category_name_snapshot,
            amount_cents,
            refunded_cents,
            refundable_cents,
            note,
            linked_budget_names,
        });
    }
    Ok(out)
}

fn query_singleton_pool_ids(conn: &Connection) -> Result<(String, String), CoreError> {
    let mut stmt = conn
        .prepare_cached("SELECT id, kind FROM pools WHERE kind IN ('savings', 'unallocated')")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut savings_id: Option<String> = None;
    let mut unallocated_id: Option<String> = None;
    for row in rows {
        let (id, kind) = row.map_err(db_err)?;
        if kind == "savings" {
            savings_id = Some(id);
        } else if kind == "unallocated" {
            unallocated_id = Some(id);
        }
    }
    let savings = savings_id.ok_or_else(|| {
        CoreError::invariant(codes::INVARIANT_VIOLATION, "missing singleton savings pool")
    })?;
    let unallocated = unallocated_id.ok_or_else(|| {
        CoreError::invariant(
            codes::INVARIANT_VIOLATION,
            "missing singleton unallocated pool",
        )
    })?;
    Ok((savings, unallocated))
}

fn query_all_pool_names(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT p.id, \
                    CASE p.kind \
                        WHEN 'savings' THEN '储蓄资金池' \
                        WHEN 'unallocated' THEN '未分配资金池' \
                        ELSE COALESCE(b.name, p.id) \
                    END \
             FROM pools p \
             LEFT JOIN budgets b ON b.id = p.budget_id",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, name) = row.map_err(db_err)?;
        map.insert(id, name);
    }
    Ok(map)
}

type RawPoolRow = (
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn batch_query_pool_names(
    conn: &Connection,
    pool_ids: &[String],
) -> Result<HashMap<String, String>, CoreError> {
    let mut map = HashMap::new();
    if pool_ids.is_empty() {
        return Ok(map);
    }
    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT p.id, \
                    CASE p.kind \
                        WHEN 'savings' THEN '储蓄资金池' \
                        WHEN 'unallocated' THEN '未分配资金池' \
                        ELSE COALESCE(b.name, p.id) \
                    END \
             FROM pools p \
             LEFT JOIN budgets b ON b.id = p.budget_id \
             WHERE p.id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (id, name) = row.map_err(db_err)?;
            map.insert(id, name);
        }
    }
    Ok(map)
}

fn batch_query_blocked_budget_pools(
    conn: &Connection,
    today_s: &str,
    pool_ids: &[String],
) -> Result<HashSet<String>, CoreError> {
    let mut blocked = HashSet::new();
    if pool_ids.is_empty() {
        return Ok(blocked);
    }
    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT p.id FROM pools p \
             JOIN budgets b ON b.id = p.budget_id \
             WHERE p.id IN ({}) \
               AND (b.status IN ('deleted', 'archived') OR b.end_date < ?)",
            placeholders(chunk.len())
        );
        let mut args: Vec<Value> = chunk.iter().cloned().map(Value::Text).collect();
        args.push(Value::Text(today_s.to_owned()));
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |row| row.get::<_, String>(0))
            .map_err(db_err)?;
        for row in rows {
            blocked.insert(row.map_err(db_err)?);
        }
    }
    Ok(blocked)
}

fn batch_query_pool_deficits(
    conn: &Connection,
    pool_ids: &[String],
) -> Result<HashMap<String, i64>, CoreError> {
    let mut map = HashMap::new();
    if pool_ids.is_empty() {
        return Ok(map);
    }
    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT pool_id, \
                    COALESCE(SUM(CASE kind \
                        WHEN 'deficit' THEN amount_cents \
                        WHEN 'compensate' THEN -amount_cents \
                        ELSE 0 END), 0) \
             FROM lot_movements \
             WHERE kind IN ('deficit', 'compensate') AND pool_id IN ({}) \
             GROUP BY pool_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (pool_id, deficit) = row.map_err(db_err)?;
            map.insert(pool_id, deficit);
        }
    }
    Ok(map)
}

fn batch_query_pool_active_lot_stats(
    conn: &Connection,
    pool_ids: &[String],
) -> Result<HashMap<String, (i64, u64)>, CoreError> {
    let mut map = HashMap::new();
    if pool_ids.is_empty() {
        return Ok(map);
    }
    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT pool_id, COALESCE(SUM(rem), 0), COUNT(*) \
             FROM ( \
                 SELECT l.pool_id AS pool_id, \
                        COALESCE(SUM(CASE m.kind \
                            WHEN 'issue' THEN m.amount_cents \
                            WHEN 'transferIn' THEN m.amount_cents \
                            WHEN 'release' THEN m.amount_cents \
                            WHEN 'transferOut' THEN -m.amount_cents \
                            WHEN 'consume' THEN -m.amount_cents \
                            ELSE 0 END), 0) AS rem \
                 FROM fund_lots l \
                 LEFT JOIN lot_movements m ON m.lot_id = l.id \
                 WHERE l.pool_id IN ({}) \
                 GROUP BY l.id, l.pool_id \
                 HAVING rem > 0 \
             ) \
             GROUP BY pool_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let (pool_id, avail, cnt) = row.map_err(db_err)?;
            map.insert(pool_id, (avail, u64::try_from(cnt).unwrap_or(0)));
        }
    }
    Ok(map)
}

fn build_pool_summary_dtos(
    conn: &Connection,
    today: LedgerDate,
    raw_rows: Vec<RawPoolRow>,
) -> Result<Vec<PoolSummaryDto>, CoreError> {
    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }
    let pool_ids: Vec<String> = raw_rows.iter().map(|r| r.0.clone()).collect();
    let pool_balances = batch_query_pool_balances(conn, &pool_ids)?;
    let pool_deficits = batch_query_pool_deficits(conn, &pool_ids)?;
    let pool_lot_stats = batch_query_pool_active_lot_stats(conn, &pool_ids)?;
    let today_s = today.to_iso_string();

    let mut out = Vec::with_capacity(raw_rows.len());
    for (id, kind, budget_id, base_name, b_status, b_start, b_end) in raw_rows {
        let is_archived = if kind == "budget" {
            b_status.as_deref() == Some("archived")
                || b_end.as_deref().is_some_and(|e| today_s.as_str() > e)
        } else {
            false
        };
        let name = if kind == "budget" {
            match (b_start.as_deref(), b_end.as_deref()) {
                (Some(s), Some(e)) => format!("{base_name}（{s}~{e}）"),
                _ => base_name,
            }
        } else {
            base_name
        };
        let balance_cents = *pool_balances.get(&id).unwrap_or(&0);
        let deficit_cents = *pool_deficits.get(&id).unwrap_or(&0);
        let (available_lot_cents, active_lot_count) =
            pool_lot_stats.get(&id).copied().unwrap_or((0, 0));
        out.push(PoolSummaryDto {
            id,
            kind,
            budget_id,
            name,
            balance_cents,
            deficit_cents,
            available_lot_cents,
            active_lot_count,
            is_archived,
        });
    }
    Ok(out)
}

fn fetch_raw_pools_by_ids(
    conn: &Connection,
    pool_ids: &[String],
) -> Result<Vec<RawPoolRow>, CoreError> {
    let mut rows_out: Vec<RawPoolRow> = Vec::new();
    if pool_ids.is_empty() {
        return Ok(rows_out);
    }
    for chunk in pool_ids.chunks(SQL_IN_CHUNK_SIZE) {
        let sql = format!(
            "SELECT p.id, p.kind, p.budget_id, \
                    CASE p.kind \
                        WHEN 'savings' THEN '储蓄资金池' \
                        WHEN 'unallocated' THEN '未分配资金池' \
                        ELSE COALESCE(b.name, p.id) \
                    END AS display_name, \
                    b.status, b.start_date, b.end_date \
             FROM pools p \
             LEFT JOIN budgets b ON b.id = p.budget_id \
             WHERE p.id IN ({}) \
               AND (p.kind IN ('savings', 'unallocated') OR b.status != 'deleted') \
             ORDER BY CASE p.kind \
                        WHEN 'savings' THEN 0 \
                        WHEN 'unallocated' THEN 1 \
                        ELSE 2 END, display_name ASC, b.start_date ASC, p.id ASC",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            rows_out.push(row.map_err(db_err)?);
        }
    }
    Ok(rows_out)
}

fn query_pool_summaries_by_ids_in_tx(
    conn: &Connection,
    today: LedgerDate,
    pool_ids: &[String],
) -> Result<Vec<PoolSummaryDto>, CoreError> {
    let raw = fetch_raw_pools_by_ids(conn, pool_ids)?;
    let mut dtos = build_pool_summary_dtos(conn, today, raw)?;
    dtos.sort_by_key(|p| match p.kind.as_str() {
        "savings" => 0_u8,
        "unallocated" => 1_u8,
        _ => 2_u8,
    });
    Ok(dtos)
}

fn query_pool_summaries_page_in_tx(
    conn: &Connection,
    today: LedgerDate,
    keyword: Option<&str>,
    include_archived: bool,
    limit: u32,
    offset: u32,
    selected_pool_ids: &[String],
) -> Result<OptionPageTuple<PoolSummaryDto>, CoreError> {
    let clamped_limit = limit.clamp(MIN_PAGE_LIMIT, MAX_PAGE_LIMIT);
    let today_s = today.to_iso_string();
    let trimmed_kw = keyword.map(str::trim).filter(|s| !s.is_empty());

    let mut clauses =
        vec!["(p.kind IN ('savings', 'unallocated') OR b.status != 'deleted')".to_owned()];
    let mut where_args: Vec<Value> = Vec::new();
    if !include_archived {
        clauses.push(
            "(p.kind IN ('savings', 'unallocated') OR (b.status != 'archived' AND b.end_date >= ?))"
                .to_owned(),
        );
        where_args.push(Value::Text(today_s.clone()));
    }
    if let Some(kw) = trimmed_kw {
        clauses.push(
            "(CASE p.kind \
                WHEN 'savings' THEN '储蓄资金池' \
                WHEN 'unallocated' THEN '未分配资金池' \
                ELSE COALESCE(b.name, p.id) \
              END) LIKE ? ESCAPE '\\'"
                .to_owned(),
        );
        where_args.push(Value::Text(escape_like_pattern(kw)));
    }
    let where_sql = clauses.join(" AND ");

    let count_sql = format!(
        "SELECT COUNT(*) FROM pools p LEFT JOIN budgets b ON b.id = p.budget_id WHERE {where_sql}"
    );
    let total_count_i64: i64 = conn
        .prepare_cached(&count_sql)
        .map_err(db_err)?
        .query_row(params_from_iter(where_args.iter()), |r| r.get(0))
        .map_err(db_err)?;
    let total_count = u64::try_from(total_count_i64).unwrap_or(0);
    let effective_offset = if total_count == 0 {
        0
    } else if u64::from(offset) >= total_count {
        let last_page = (total_count - 1) / u64::from(clamped_limit);
        u32::try_from(last_page * u64::from(clamped_limit)).unwrap_or(0)
    } else {
        offset
    };

    let mut list_args = where_args;
    list_args.push(Value::Integer(i64::from(clamped_limit)));
    list_args.push(Value::Integer(i64::from(effective_offset)));
    let list_sql = format!(
        "SELECT p.id, p.kind, p.budget_id, \
                CASE p.kind \
                    WHEN 'savings' THEN '储蓄资金池' \
                    WHEN 'unallocated' THEN '未分配资金池' \
                    ELSE COALESCE(b.name, p.id) \
                END AS display_name, \
                b.status, b.start_date, b.end_date \
         FROM pools p \
         LEFT JOIN budgets b ON b.id = p.budget_id \
         WHERE {where_sql} \
         ORDER BY CASE p.kind \
                    WHEN 'savings' THEN 0 \
                    WHEN 'unallocated' THEN 1 \
                    ELSE 2 END, display_name ASC, b.start_date ASC, p.id ASC \
         LIMIT ? OFFSET ?"
    );
    let raw_page: Vec<RawPoolRow> = {
        let mut stmt = conn.prepare_cached(&list_sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params_from_iter(list_args.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };

    let dedup_sel = normalize_selected_ids(selected_pool_ids).ids;
    let page_id_set: HashSet<&str> = raw_page.iter().map(|r| r.0.as_str()).collect();
    let missing_sel: Vec<String> = dedup_sel
        .iter()
        .filter(|id| !page_id_set.contains(id.as_str()))
        .cloned()
        .collect();
    let raw_missing = fetch_raw_pools_by_ids(conn, &missing_sel)?;

    let page_len = raw_page.len();
    let mut combined = raw_page;
    combined.extend(raw_missing);
    let mut built = build_pool_summary_dtos(conn, today, combined)?;
    let extra_items = built.split_off(page_len);
    let items = built;

    let want: HashSet<&str> = dedup_sel.iter().map(String::as_str).collect();
    let selected_items: Vec<PoolSummaryDto> = items
        .iter()
        .chain(extra_items.iter())
        .filter(|p| want.contains(p.id.as_str()))
        .cloned()
        .collect();
    let has_more = u64::from(effective_offset).saturating_add(items.len() as u64) < total_count;
    Ok((
        total_count,
        clamped_limit,
        effective_offset,
        has_more,
        items,
        selected_items,
    ))
}

fn query_active_fund_lots(conn: &Connection, limit: u32) -> Result<Vec<FundLotViewDto>, CoreError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT l.id, l.pool_id, \
                    CASE p.kind \
                        WHEN 'savings' THEN '储蓄资金池' \
                        WHEN 'unallocated' THEN '未分配资金池' \
                        ELSE COALESCE(b.name, l.pool_id) \
                    END AS pool_name, \
                    l.origin_operation_id, l.parent_lot_id, \
                    l.initial_amount_cents, \
                    COALESCE(SUM(CASE m.kind \
                        WHEN 'issue' THEN m.amount_cents \
                        WHEN 'transferIn' THEN m.amount_cents \
                        WHEN 'release' THEN m.amount_cents \
                        WHEN 'transferOut' THEN -m.amount_cents \
                        WHEN 'consume' THEN -m.amount_cents \
                        ELSE 0 END), 0) AS remaining_cents, \
                    l.created_order, l.created_at \
             FROM fund_lots l \
             JOIN pools p ON p.id = l.pool_id \
             LEFT JOIN budgets b ON b.id = p.budget_id \
             LEFT JOIN lot_movements m ON m.lot_id = l.id \
             WHERE p.kind IN ('savings', 'unallocated') OR b.status != 'deleted' \
             GROUP BY l.id \
             HAVING remaining_cents > 0 \
             ORDER BY l.created_order ASC, l.id ASC \
             LIMIT ?1",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![i64::from(limit)], |row| {
            Ok(FundLotViewDto {
                id: row.get(0)?,
                pool_id: row.get(1)?,
                pool_name: row.get(2)?,
                origin_operation_id: row.get(3)?,
                parent_lot_id: row.get(4)?,
                initial_amount_cents: row.get(5)?,
                remaining_cents: row.get(6)?,
                created_order: row.get(7)?,
                created_at: row.get(8)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

fn query_recent_transfers(
    conn: &Connection,
    today: LedgerDate,
    limit: u32,
) -> Result<Vec<TransferHistoryItemDto>, CoreError> {
    let ops: Vec<(String, String, i64)> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, command_kind, created_at \
                 FROM operations \
                 WHERE command_kind IN ('transfer_funds', 'recover_funds', 'archive_budget', 'extend_budget', 'soft_delete_budget', 'purge_trash_group') \
                 ORDER BY result_revision DESC, created_at DESC, id DESC \
                 LIMIT ?1",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![i64::from(limit)], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?
    };
    if ops.is_empty() {
        return Ok(Vec::new());
    }

    let op_ids: Vec<String> = ops.iter().map(|(id, ..)| id.clone()).collect();
    let mut postings_by_op = batch_query_postings_by_ops(conn, &op_ids)?;

    let today_s = today.to_iso_string();
    let mut seen_pids: HashSet<String> = HashSet::new();
    let mut referenced_pool_ids: Vec<String> = Vec::new();
    for posts in postings_by_op.values() {
        for (pid, _) in posts {
            if seen_pids.insert(pid.clone()) {
                referenced_pool_ids.push(pid.clone());
            }
        }
    }
    let blocked_budget_pools =
        batch_query_blocked_budget_pools(conn, &today_s, &referenced_pool_ids)?;
    let pool_names = batch_query_pool_names(conn, &referenced_pool_ids)?;
    let name_of = |pid: &str| -> String {
        pool_names
            .get(pid)
            .cloned()
            .unwrap_or_else(|| pid.to_owned())
    };

    let mut out = Vec::with_capacity(ops.len());
    for (op_id, command_kind, created_at) in ops {
        let posts = postings_by_op.remove(&op_id).unwrap_or_default();
        if posts.is_empty() {
            continue;
        }
        let mut from_pool_ids = Vec::new();
        let mut from_pool_names = Vec::new();
        let mut to_pool_id = String::new();
        let mut amount_cents: i64 = 0;
        for (pool_id, delta) in posts {
            if delta < 0 {
                from_pool_names.push(name_of(&pool_id));
                from_pool_ids.push(pool_id);
            } else if delta > 0 {
                to_pool_id = pool_id;
                amount_cents = Money::from_cents(amount_cents)
                    .checked_add(Money::from_cents(delta))?
                    .cents();
            }
        }
        let can_recover = command_kind == "transfer_funds"
            && from_pool_ids.len() == 1
            && !blocked_budget_pools.contains(&from_pool_ids[0]);
        out.push(TransferHistoryItemDto {
            operation_id: op_id,
            command_kind,
            to_pool_name: name_of(&to_pool_id),
            to_pool_id,
            from_pool_ids,
            from_pool_names,
            amount_cents,
            created_at,
            can_recover,
        });
    }
    Ok(out)
}
