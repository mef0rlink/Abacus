import type {
  BackupFileEntry,
  BackupPreviewDto,
  BackupSummary,
  BootstrapState,
  BudgetChangesPageView,
  BudgetDeletePreviewDto,
  BudgetOptionsPageView,
  BudgetsView,
  CategoriesView,
  CategoryOptionsPageView,
  CommitResult,
  CompleteOnboardingRequest,
  CreateBudgetRequest,
  ExpenseRequest,
  ExtendBudgetRequest,
  FundsView,
  IncomeRequest,
  InteractiveSaveOutcomeDto,
  IpcError,
  LedgerFilter,
  LedgerListView,
  MaintenanceReportDto,
  MissedExpensesView,
  MutationImpactPreviewDto,
  OverviewView,
  PoolOptionsPageView,
  PreparedMutationDto,
  PreviewRecoveryRequest,
  PreviewUpdateRecurringRuleRequest,
  PurgeTrashGroupPreviewDto,
  QuickEntryMetaView,
  RecoverFundsRequest,
  RecoveryPreviewDto,
  RecurringRuleDto,
  RecurringRuleRequest,
  RecurringView,
  RefundRequest,
  ReminderScheduleStatusDto,
  RestoreResultDto,
  RestoreTrashGroupRequest,
  RetroactiveExpenseRequest,
  SecuritySettings,
  SecuritySettingsView,
  SoftDeleteTransactionRequest,
  StatisticsRequest,
  StatisticsView,
  ThemeMode,
  TransactionKind,
  TransferFundsRequest,
  TrashView,
  UnlockAttemptResult,
  UnlockFlowState,
  UnlockMethod,
  UpdateBudgetPreviewDto,
  UpdateBudgetRequest,
  UpdateRecurringRulePreviewDto,
  UpdateRecurringRuleRequest,
  UpdateTransactionPayloadRequest,
  UpdateTransactionRequest,
} from "./types";

type InvokeFn = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
type UnlistenFn = () => void;

interface TauriWindow extends Window {
  __TAURI__?: {
    core?: {
      invoke?: InvokeFn;
    };
    event?: {
      listen?: <T = unknown>(
        event: string,
        handler: (event: { payload: T }) => void,
      ) => Promise<UnlistenFn>;
    };
  };
  __TAURI_INTERNALS__?: {
    invoke?: InvokeFn;
  };
}

export async function listenEvent<T = unknown>(
  eventName: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  if (typeof window !== "undefined") {
    const win = window as TauriWindow;
    if (typeof win.__TAURI__?.event?.listen === "function") {
      try {
        return await win.__TAURI__.event.listen<T>(eventName, (ev) => handler(ev.payload));
      } catch {
        return () => {};
      }
    }
  }
  return () => {};
}

export const listenSessionLocked = (handler: () => void): Promise<UnlistenFn> =>
  listenEvent("abacus://session-locked", () => handler());

export const listenLedgerChanged = (handler: () => void): Promise<UnlistenFn> =>
  listenEvent("abacus://ledger-changed", () => handler());

export const listenThemeChanged = (handler: (theme: ThemeMode) => void): Promise<UnlistenFn> =>
  listenEvent<ThemeMode>("abacus://theme-changed", handler);

let testBridge: InvokeFn | null = null;

export function setIpcBridgeForTest(bridge: InvokeFn | null): void {
  testBridge = bridge;
}

function getInvoke(): InvokeFn {
  if (testBridge) {
    return testBridge;
  }
  if (typeof window !== "undefined") {
    const win = window as TauriWindow;
    if (typeof win.__TAURI__?.core?.invoke === "function") {
      return win.__TAURI__.core.invoke;
    }
    if (typeof win.__TAURI_INTERNALS__?.invoke === "function") {
      return win.__TAURI_INTERNALS__.invoke;
    }
  }
  throw {
    code: "IPC_UNAVAILABLE",
    message: "未检测到桌面端 IPC 环境，请通过 Abacus 桌面应用打开。",
  } satisfies IpcError;
}

export async function invokeCommand<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const invoke = getInvoke();
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    if (err && typeof err === "object" && "code" in err && "message" in err) {
      throw err as IpcError;
    }
    throw {
      code: "STORAGE_ERROR",
      message: err instanceof Error ? err.message : String(err),
    } satisfies IpcError;
  }
}

export function formatIpcError(err: unknown): string {
  const code =
    err && typeof err === "object" && "code" in err
      ? String((err as IpcError).code)
      : "";
  const rawMessage =
    err && typeof err === "object" && "message" in err
      ? String((err as IpcError).message)
      : String(err);

  switch (code) {
    case "DATABASE_LOCKED":
      return "账本已锁定，请先解锁后再操作。";
    case "INVALID_AMOUNT":
      return "金额格式不正确，请输入大于 0 且最多两位小数的金额。";
    case "AMOUNT_OVERFLOW":
      return "金额超出允许范围（单笔最高支持 1,000 亿元）。";
    case "INVALID_DATE":
      return "日期不合法（不能晚于今天，且退款日期不能早于原支出日期）。";
    case "INVALID_DATE_RANGE":
      return "日期范围不合法（开始日期不能晚于结束日期，且统计跨度不超过 10 年）。";
    case "EMPTY_NAME":
      return "名称不能为空。";
    case "DUPLICATE_CATEGORY_NAME":
      return "已存在同名分类，请更换名称。";
    case "RESERVED_CATEGORY_NAME":
      return "“未分类”为系统保留名称，不能用作自定义分类名。";
    case "INCOME_ALLOCATION_MISMATCH":
      return "收入拆分金额之和必须严格等于收入总额。";
    case "EMPTY_ALLOCATIONS":
      return "请至少添加一个收入分配去向。";
    case "REFUND_EXCEEDS_EXPENSE":
      return "累计退款金额不能超过原支出金额。";
    case "INSUFFICIENT_RECOVERABLE_FUNDS":
      return "可用或可追回资金不足，整项操作未提交。";
    case "SAME_POOL_TRANSFER":
      return "转出资金池与转入资金池不能相同。";
    case "DUPLICATE_RELEASE":
      return "检测到重复或超额退款释放，操作已拒绝。";
    case "PROVENANCE_CYCLE":
      return "检测到资金来源循环依赖，无法继续操作。";
    case "REPLACEMENT_SELECTION_REQUIRED":
      return "同源未耗用资金不足，请显式勾选替代来源片段补齐缺口。";
    case "INVALID_REPLACEMENT_SELECTION":
      return "替代来源选择不合法，请确保勾选金额严格等于缺口且不重复。";
    case "OPERATION_NOT_FOUND":
      return "未找到对应的资金转移操作记录。";
    case "BUDGET_ARCHIVED":
      return "该预算已归档，如需恢复使用或接收资金请先执行“重新延期”。";
    case "BUDGET_ARCHIVED_OUT_OF_RANGE":
      return "记账日期不在该已归档预算的有效周期内。";
    case "BUDGET_NOT_ARCHIVED":
      return "该预算尚未到期，无需归档。";
    case "INVALID_EXTENSION_DATE":
      return "延期结束日期必须晚于原结束日期（归档后延期须不早于今天）。";
    case "TRANSACTION_NOT_FOUND":
      return "未找到对应的账目记录。";
    case "TRANSACTION_DELETED":
      return "该记录已在最近删除中，无法直接修改。";
    case "TRASH_GROUP_NOT_FOUND":
      return "未找到对应的最近删除分组。";
    case "EXPENSE_ALREADY_LINKED":
      return "部分支出已关联该预算，请勿重复补入。";
    case "SETTLEMENT_CONFLICT":
      return "该预算当前代次已完成归档结转，无需重复结算。";
    case "CONFIRMATION_REQUIRED":
      return "此操作会导致预算超支，请确认后再保存。";
    case "STALE_PLAN":
      return "账本数据已更新，请重新核对并提交。";
    case "PASSWORD_TOO_SHORT":
      return "密码长度至少需要 8 个字符。";
    case "INVALID_CREDENTIALS":
      return "密码不正确，请重试。";
    case "INVALID_RECOVERY_KEY":
      return "恢复密钥无效或与当前账本不匹配，请检查 58 位字符。";
    case "BIOMETRIC_UNAVAILABLE":
      return "Windows Hello 当前不可用，请使用主密码解锁。";
    case "BIOMETRIC_FAILED":
      return "Windows Hello 验证未通过。";
    case "BIOMETRIC_CANCELLED":
      return "已取消 Windows Hello 验证，请输入主密码。";
    case "BIOMETRIC_LOCKED_OUT":
      return "Windows Hello 已暂时锁定，请使用主密码或恢复密钥。";
    case "MISSING_DATABASE":
      return "主数据库文件缺失，已拒绝自动新建空库，请从加密备份恢复。";
    case "CORRUPT_DATABASE":
      return "主数据库文件异常或为空，已拒绝自动新建空账并保留现场，请从加密备份恢复。";
    case "INVALID_BACKUP":
      return "备份文件无效、已损坏或未通过完整性校验。";
    case "BACKUP_INCOMPATIBLE":
      return "备份版本高于当前应用支持的版本，已拒绝降级恢复。";
    case "BACKUP_DIRECTORY_UNAVAILABLE":
      return "备份目录不存在或不可访问。";
    case "BACKUP_FILE_CHANGED":
      return "备份文件已变更，与已预览内容不一致，请重新验证并预览后再恢复。";
    case "BUDGET_HAS_POSITIVE_BALANCE":
      return "该预算仍有剩余正余额，请先选择目标资金池迁出后再继续删除或清理。";
    case "BUDGET_DELETED":
      return "关联预算已删除，请先解绑失效预算或恢复该预算。";
    case "BUDGET_OUT_OF_RANGE_EXPENSES":
      return "修改后的预算周期之外仍有已关联支出，请在预览中确认解绑或保留后再保存。";
    case "RECURRING_RULE_NOT_FOUND":
      return "未找到对应的周期支出规则。";
    case "RECURRING_OCCURRENCE_NOT_FOUND":
      return "未找到对应的周期支出到期记录。";
    case "RECURRING_OCCURRENCE_ALREADY_PROCESSED":
      return "该周期支出实例已处理，请勿重复操作。";
    case "INVALID_RECURRING_RULE":
      return "周期支出规则配置不合法，请检查频率与备注长度。";
    case "IPC_UNAVAILABLE":
      return rawMessage;
    default:
      if (
        /ambiguous column|no such (?:table|column)|sqlite_|syntax error|near "|rusqlite|constraint failed|database disk image/i.test(
          rawMessage,
        )
      ) {
        return "本地账本读写异常，请重试或重新打开应用；若问题持续请检查最近备份。";
      }
      return rawMessage || "操作失败，请重试。";
  }
}

export const ipc = {
  bootstrap: () => invokeCommand<BootstrapState>("bootstrap"),
  lockSession: () => invokeCommand<void>("lock_session"),
  runMaintenance: () => invokeCommand<MaintenanceReportDto>("run_maintenance"),
  setTheme: (theme: ThemeMode) => invokeCommand<ThemeMode>("set_theme", { theme }),
  getOverview: () => invokeCommand<OverviewView>("get_overview"),
  getLedgerPage: (
    kindFilter: TransactionKind | null,
    limit: number,
    offset: number,
    filter: LedgerFilter | null = null,
  ) =>
    invokeCommand<LedgerListView>("get_ledger_page", {
      kindFilter,
      filter,
      limit,
      offset,
    }),
  getBudgetsView: (
    keyword: string | null = null,
    limit: number | null = null,
    offset: number | null = null,
  ) => invokeCommand<BudgetsView>("get_budgets_view", { keyword, limit, offset }),
  getBudgetChanges: (budgetId: string, limit: number, offset: number) =>
    invokeCommand<BudgetChangesPageView>("get_budget_changes", {
      budgetId,
      limit,
      offset,
    }),
  getStatisticsView: (req: StatisticsRequest) =>
    invokeCommand<StatisticsView>("get_statistics_view", { req }),
  getMissedExpensesForBudget: (
    budgetId: string,
    windowStart: string | null = null,
    windowEnd: string | null = null,
    limit: number | null = null,
    offset: number | null = null,
  ) =>
    invokeCommand<MissedExpensesView>("get_missed_expenses_for_budget", {
      budgetId,
      windowStart,
      windowEnd,
      limit,
      offset,
    }),
  previewUpdateBudget: (budgetId: string, startDate: string, endDate: string) =>
    invokeCommand<UpdateBudgetPreviewDto>("preview_update_budget", {
      req: { budget_id: budgetId, start_date: startDate, end_date: endDate },
    }),
  getTrashView: (limit: number | null = null, offset: number | null = null) =>
    invokeCommand<TrashView>("get_trash_view", { limit, offset }),
  getCategoriesView: (
    keyword: string | null = null,
    limit: number | null = null,
    offset: number | null = null,
  ) => invokeCommand<CategoriesView>("get_categories_view", { keyword, limit, offset }),
  getCategoryOptions: (
    keyword: string | null = null,
    limit: number | null = null,
    offset: number | null = null,
    selectedIds: string[] = [],
  ) =>
    invokeCommand<CategoryOptionsPageView>("get_category_options", {
      keyword,
      limit,
      offset,
      selectedIds,
    }),
  getBudgetOptions: (
    keyword: string | null = null,
    includeArchived = true,
    limit: number | null = null,
    offset: number | null = null,
    selectedBudgetIds: string[] = [],
    selectedPoolIds: string[] = [],
  ) =>
    invokeCommand<BudgetOptionsPageView>("get_budget_options", {
      keyword,
      includeArchived,
      limit,
      offset,
      selectedBudgetIds,
      selectedPoolIds,
    }),
  getQuickEntryMeta: (
    selectedExpenseId: string | null = null,
    selectedCategoryId: string | null = null,
    selectedBudgetIds: string[] = [],
    selectedPoolIds: string[] = [],
  ) =>
    invokeCommand<QuickEntryMetaView>("get_quick_entry_meta", {
      selectedExpenseId,
      selectedCategoryId,
      selectedBudgetIds,
      selectedPoolIds,
    }),
  getFundsView: (
    keyword: string | null = null,
    limit: number | null = null,
    offset: number | null = null,
  ) => invokeCommand<FundsView>("get_funds_view", { keyword, limit, offset }),
  getPoolOptions: (
    keyword: string | null = null,
    includeArchived = true,
    limit: number | null = null,
    offset: number | null = null,
    selectedPoolIds: string[] = [],
  ) =>
    invokeCommand<PoolOptionsPageView>("get_pool_options", {
      keyword,
      includeArchived,
      limit,
      offset,
      selectedPoolIds,
    }),
  previewFundRecovery: (req: PreviewRecoveryRequest) =>
    invokeCommand<RecoveryPreviewDto>("preview_fund_recovery", { req }),
  previewExtendBudget: (budgetId: string, newEndDate: string) =>
    invokeCommand<MutationImpactPreviewDto>("preview_extend_budget", {
      req: { budget_id: budgetId, new_end_date: newEndDate },
    }),
  previewExpenseRetroactive: (req: ExpenseRequest) =>
    invokeCommand<MutationImpactPreviewDto>("preview_expense_retroactive", { req }),
  previewUpdateTransaction: (
    transactionId: string,
    payload: UpdateTransactionPayloadRequest,
  ) =>
    invokeCommand<MutationImpactPreviewDto>("preview_update_transaction", {
      req: { transaction_id: transactionId, payload },
    }),
  previewSoftDeleteTransaction: (transactionId: string) =>
    invokeCommand<MutationImpactPreviewDto>("preview_soft_delete_transaction", {
      transactionId,
    }),
  previewRestoreTrashGroup: (groupId: string) =>
    invokeCommand<MutationImpactPreviewDto>("preview_restore_trash_group", { groupId }),
  prepareTransferFunds: (req: TransferFundsRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_transfer_funds", { req }),
  prepareRecoverFunds: (req: RecoverFundsRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_recover_funds", { req }),
  prepareExpense: (req: ExpenseRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_expense", { req }),
  prepareExpenseRetroactive: (req: RetroactiveExpenseRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_expense_retroactive", { req }),
  prepareIncome: (req: IncomeRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_income", { req }),
  prepareRefund: (req: RefundRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_refund", { req }),
  prepareUpdateTransaction: (req: UpdateTransactionRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_update_transaction", { req }),
  prepareSoftDeleteTransaction: (req: SoftDeleteTransactionRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_soft_delete_transaction", { req }),
  prepareCreateBudget: (req: CreateBudgetRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_create_budget", { req }),
  prepareUpdateBudget: (req: UpdateBudgetRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_update_budget", { req }),
  prepareArchiveBudget: (budgetId: string, expectedRevision: number | null = null) =>
    invokeCommand<PreparedMutationDto>("prepare_archive_budget", {
      req: { budget_id: budgetId, expected_revision: expectedRevision },
    }),
  prepareExtendBudget: (req: ExtendBudgetRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_extend_budget", { req }),
  prepareAttachExpensesToBudget: (
    budgetId: string,
    expenseIds: string[],
    expectedRevision: number | null = null,
  ) =>
    invokeCommand<PreparedMutationDto>("prepare_attach_expenses_to_budget", {
      req: {
        budget_id: budgetId,
        expense_ids: expenseIds,
        expected_revision: expectedRevision,
      },
    }),
  previewSoftDeleteBudget: (budgetId: string) =>
    invokeCommand<BudgetDeletePreviewDto>("preview_soft_delete_budget", { budgetId }),
  prepareSoftDeleteBudget: (
    budgetId: string,
    expectedRevision: number | null = null,
    evacuateToPoolId: string | null = null,
  ) =>
    invokeCommand<PreparedMutationDto>("prepare_soft_delete_budget", {
      req: {
        budget_id: budgetId,
        expected_revision: expectedRevision,
        evacuate_to_pool_id: evacuateToPoolId,
      },
    }),
  prepareRestoreTrashGroup: (req: RestoreTrashGroupRequest) =>
    invokeCommand<PreparedMutationDto>("prepare_restore_trash_group", { req }),
  previewPurgeTrashGroup: (groupId: string) =>
    invokeCommand<PurgeTrashGroupPreviewDto>("preview_purge_trash_group", { groupId }),
  preparePurgeTrashGroup: (groupId: string, evacuateToPoolId: string | null = null) =>
    invokeCommand<PreparedMutationDto>("prepare_purge_trash_group", {
      req: { group_id: groupId, evacuate_to_pool_id: evacuateToPoolId },
    }),
  prepareCreateCategory: (name: string) =>
    invokeCommand<PreparedMutationDto>("prepare_create_category", {
      req: { name },
    }),
  prepareRenameCategory: (
    categoryId: string,
    newName: string,
    expectedRevision: number | null = null,
  ) =>
    invokeCommand<PreparedMutationDto>("prepare_rename_category", {
      req: {
        category_id: categoryId,
        new_name: newName,
        expected_revision: expectedRevision,
      },
    }),
  prepareDeleteCategory: (categoryId: string, expectedRevision: number | null = null) =>
    invokeCommand<PreparedMutationDto>("prepare_delete_category", {
      req: { category_id: categoryId, expected_revision: expectedRevision },
    }),
  commitPlan: (planToken: string, idempotencyKey: string, confirmed: boolean) =>
    invokeCommand<CommitResult>("commit_plan", {
      planToken,
      idempotencyKey,
      confirmed,
    }),
  saveExpense: (req: ExpenseRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_expense", { req, idempotencyKey }),
  saveExpenseRetroactive: (req: RetroactiveExpenseRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_expense_retroactive", {
      req,
      idempotencyKey,
    }),
  saveIncome: (req: IncomeRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_income", { req, idempotencyKey }),
  saveRefund: (req: RefundRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_refund", { req, idempotencyKey }),
  saveCreateBudget: (req: CreateBudgetRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_create_budget", { req, idempotencyKey }),
  saveUpdateBudget: (req: UpdateBudgetRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_update_budget", { req, idempotencyKey }),
  saveTransferFunds: (req: TransferFundsRequest, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_transfer_funds", { req, idempotencyKey }),
  saveCreateCategory: (name: string, idempotencyKey: string) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_create_category", {
      req: { name },
      idempotencyKey,
    }),
  saveRenameCategory: (
    categoryId: string,
    newName: string,
    expectedRevision: number | null,
    idempotencyKey: string,
  ) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_rename_category", {
      req: {
        category_id: categoryId,
        new_name: newName,
        expected_revision: expectedRevision,
      },
      idempotencyKey,
    }),
  saveDeleteCategory: (
    categoryId: string,
    expectedRevision: number | null,
    idempotencyKey: string,
  ) =>
    invokeCommand<InteractiveSaveOutcomeDto>("save_delete_category", {
      req: { category_id: categoryId, expected_revision: expectedRevision },
      idempotencyKey,
    }),
  generateOnboardingRecoveryKey: () =>
    invokeCommand<string>("generate_onboarding_recovery_key"),
  completeOnboarding: (req: CompleteOnboardingRequest) =>
    invokeCommand<BootstrapState>("complete_onboarding", { req }),
  unlockWithPassword: (password: string) =>
    invokeCommand<UnlockAttemptResult>("unlock_with_password", { password }),
  unlockWithRecoveryKey: (recoveryKey: string) =>
    invokeCommand<UnlockAttemptResult>("unlock_with_recovery_key", { recoveryKey }),
  beginWindowsHelloUnlock: () =>
    invokeCommand<UnlockAttemptResult>("begin_windows_hello_unlock"),
  switchUnlockMethod: (method: UnlockMethod) =>
    invokeCommand<UnlockFlowState>("switch_unlock_method", { method }),
  setContentProtected: (protectedFlag: boolean) =>
    invokeCommand<void>("set_content_protected", { protected: protectedFlag }),
  getSecuritySettings: () =>
    invokeCommand<SecuritySettingsView>("get_security_settings"),
  updateSecuritySettings: (settings: SecuritySettings) =>
    invokeCommand<SecuritySettingsView>("update_security_settings", { settings }),
  changeMasterPassword: (currentPassword: string, newPassword: string) =>
    invokeCommand<void>("change_master_password", { currentPassword, newPassword }),
  rotateRecoveryKey: (currentPassword: string) =>
    invokeCommand<string>("rotate_recovery_key", { currentPassword }),
  configureBackupPassword: (password: string) =>
    invokeCommand<void>("configure_backup_password", { password }),
  createManualBackup: (destinationPath: string, backupPassword: string | null) =>
    invokeCommand<BackupSummary>("create_manual_backup", {
      destinationPath,
      backupPassword,
    }),
  runAutoBackupNow: () =>
    invokeCommand<BackupSummary | null>("run_auto_backup_now"),
  listDirectoryBackups: (dirPath: string) =>
    invokeCommand<BackupFileEntry[]>("list_directory_backups", { dirPath }),
  previewBackup: (backupPath: string, backupPassword: string) =>
    invokeCommand<BackupPreviewDto>("preview_backup", { backupPath, backupPassword }),
  restoreFromBackup: (
    backupPath: string,
    backupPassword: string,
    newApplicationPassword: string,
    enableWindowsHello: boolean,
    expectedFileSha256: string | null = null,
    replaceDefaultBackupPassword = false,
  ) =>
    invokeCommand<RestoreResultDto>("restore_from_backup", {
      backupPath,
      backupPassword,
      newApplicationPassword,
      enableWindowsHello,
      expectedFileSha256,
      replaceDefaultBackupPassword,
    }),
  exportCsv: (destinationPath: string) =>
    invokeCommand<number>("export_csv", { destinationPath }),
  pickDirectory: () => invokeCommand<string | null>("pick_directory"),
  pickBackupFile: () => invokeCommand<string | null>("pick_backup_file"),
  pickSaveBackupFile: (defaultName: string) =>
    invokeCommand<string | null>("pick_save_backup_file", { defaultName }),
  pickSaveCsvFile: (defaultName: string) =>
    invokeCommand<string | null>("pick_save_csv_file", { defaultName }),
  getRecurringView: (
    pendingLimit: number | null = null,
    pendingOffset: number | null = null,
    rulesKeyword: string | null = null,
    rulesLimit: number | null = null,
    rulesOffset: number | null = null,
  ) =>
    invokeCommand<RecurringView>("get_recurring_view", {
      pendingLimit,
      pendingOffset,
      rulesKeyword,
      rulesLimit,
      rulesOffset,
    }),
  catchupRecurringRuleHistory: (ruleId: string) =>
    invokeCommand<MaintenanceReportDto>("catchup_recurring_rule_history", { ruleId }),
  createRecurringRule: (req: RecurringRuleRequest) =>
    invokeCommand<RecurringRuleDto>("create_recurring_rule", { req }),
  previewUpdateRecurringRule: (req: PreviewUpdateRecurringRuleRequest) =>
    invokeCommand<UpdateRecurringRulePreviewDto>("preview_update_recurring_rule", { req }),
  updateRecurringRule: (req: UpdateRecurringRuleRequest) =>
    invokeCommand<RecurringRuleDto>("update_recurring_rule", { req }),
  toggleRecurringRule: (ruleId: string, isEnabled: boolean) =>
    invokeCommand<RecurringRuleDto>("toggle_recurring_rule", { ruleId, isEnabled }),
  deleteRecurringRule: (ruleId: string) =>
    invokeCommand<void>("delete_recurring_rule", { ruleId }),
  prepareConfirmRecurringOccurrence: (
    occurrenceId: string,
    budgetIdsOverride: string[] | null = null,
    expectedRevision: number | null = null,
    expectedRuleFingerprint: string | null = null,
  ) =>
    invokeCommand<PreparedMutationDto>("prepare_confirm_recurring_occurrence", {
      req: {
        occurrence_id: occurrenceId,
        budget_ids_override: budgetIdsOverride,
        expected_revision: expectedRevision,
        expected_rule_fingerprint: expectedRuleFingerprint,
      },
    }),
  skipRecurringOccurrence: (occurrenceId: string) =>
    invokeCommand<void>("skip_recurring_occurrence", { occurrenceId }),
  getReminderStatus: () =>
    invokeCommand<ReminderScheduleStatusDto>("get_reminder_status"),
  sendTestReminder: () => invokeCommand<void>("send_test_reminder"),
  openQuickEntryWindow: () => invokeCommand<void>("open_quick_entry_window"),
  closeQuickEntryWindow: () => invokeCommand<void>("close_quick_entry_window"),
};
