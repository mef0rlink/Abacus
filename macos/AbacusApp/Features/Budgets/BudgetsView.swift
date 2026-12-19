import AbacusCore
import SwiftUI

/// Budgets screen: create arbitrary inclusive periods, adjust amounts, link an
/// expense manually, and show negative (overdrawn) balances.
public struct BudgetsView: View {
    @Environment(\.abacusTheme) private var theme
    @Bindable var model: BudgetsViewModel
    private let onDelete: (String) -> Void
    private let onAddExpense: (String) -> Void
    @State private var editingBudget: BudgetProgress?
    @State private var extendingBudget: BudgetProgress?

    public init(model: BudgetsViewModel, onDelete: @escaping (String) -> Void = { _ in }, onAddExpense: @escaping (String) -> Void) {
        self.model = model
        self.onDelete = onDelete
        self.onAddExpense = onAddExpense
    }

    public var body: some View {
        Group {
            switch model.state {
            case .locked:
                EmptyStateView(title: "账本已锁定", message: "解锁后可查看预算", systemImage: "lock.fill")
            case .loading:
                LoadingStateView()
            case .error(let error):
                ErrorStateView(error: error) { Task { await model.load() } }
            case .empty, .content:
                content
            }
        }
        .task { await model.load() }
        .sheet(item: $editingBudget) { budget in
            AdjustBudgetSheet(budget: budget, model: model, now: { Date() })
        }
        .sheet(item: $extendingBudget) { budget in
            ExtendBudgetSheet(budget: budget, model: model)
        }
        .alert(
            "预算将超支",
            isPresented: Binding(
                get: { model.pendingConfirmation != nil },
                set: { if !$0 { model.dismissConfirmation() } }
            ),
            presenting: model.pendingConfirmation
        ) { _ in
            Button("返回修改", role: .cancel) { model.cancelPending() }
            Button("确认调整", role: .destructive) {
                // Capture the confirmation synchronously: dismissing the alert
                // writes `false` through the `isPresented` binding above, whose
                // setter only drops the presentation. Capturing the plan first
                // guarantees the commit below still submits it exactly once even
                // when that write lands before this `Task` body runs.
                model.beginConfirmation()
                Task { await model.confirmPending() }
            }
        } message: { confirmation in
            Text("调整后超支 \(MoneyFormat.yuan(confirmation.overdraftTotal))，是否仍然保存？")
        }
    }

    private var content: some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: theme.layout.cardSpacing) {
                createCard
                if let budgets = model.state.content, !budgets.isEmpty {
                    ForEach(budgets) { budget in
                        budgetCard(budget)
                    }
                } else if model.state.isEmpty {
                    AbacusCard {
                        Text("还没有预算。创建一个任意起止日期的预算，记账时即可手动关联。")
                            .font(theme.typography.body)
                            .foregroundStyle(theme.secondaryText)
                    }
                }
                if let errorMessage = model.errorMessage {
                    Text(errorMessage)
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.expense)
                }
            }
            .padding(theme.layout.pagePadding)
            .frame(maxWidth: theme.layout.contentMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .accessibilityIdentifier("budgets.content")
    }

    private var createCard: some View {
        SectionCard("新建预算") {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                TextField("预算名称", text: $model.newName)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("budgets.newName")
                TextField("金额（元）", text: $model.newAmountText)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("budgets.newAmount")
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: theme.spacing.sm) {
                        DatePicker("开始", selection: $model.newStartDate, displayedComponents: .date)
                        DatePicker("结束", selection: $model.newEndDate, displayedComponents: .date)
                    }
                    VStack(spacing: theme.spacing.sm) {
                        DatePicker("开始", selection: $model.newStartDate, displayedComponents: .date)
                        DatePicker("结束", selection: $model.newEndDate, displayedComponents: .date)
                    }
                }
                HStack {
                    Spacer()
                    Button("创建预算") { Task { await model.createBudget() } }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.large)
                        .disabled(model.isSaving)
                        .accessibilityIdentifier("budgets.create")
                }
            }
        }
    }

    private func budgetCard(_ budget: BudgetProgress) -> some View {
        AbacusCard {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                HStack(alignment: .firstTextBaseline) {
                    Text(budget.name)
                        .font(theme.typography.cardTitle)
                        .foregroundStyle(theme.primaryText)
                    Text(statusLabel(budget.status))
                        .accessibilityIdentifier("budgets.status.\(budget.budgetID)")
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.tertiaryText)
                    Spacer(minLength: theme.spacing.sm)
                    Text(budget.isOverBudget
                        ? "已超支 \(MoneyFormat.yuan(budget.overdraft))"
                        : "剩余 \(MoneyFormat.yuan(budget.remaining))")
                        .accessibilityIdentifier("budgets.remaining.\(budget.budgetID)")
                        .font(theme.typography.cardTitle)
                        .foregroundStyle(budget.isOverBudget ? theme.expense : theme.primaryText)
                }
                BudgetProgressBar(
                    remaining: budget.remaining,
                    issued: budget.issued,
                    isOverBudget: budget.isOverBudget
                )
                Text("\(DateFormat.slashDate(budget.startDate)) — \(DateFormat.slashDate(budget.endDate)) · 共发放 \(MoneyFormat.yuan(budget.issued))")
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.tertiaryText)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: theme.spacing.sm) {
                        budgetEntryAction(budget)
                        budgetManagementActions(budget)
                    }
                    VStack(alignment: .leading, spacing: theme.spacing.sm) {
                        budgetEntryAction(budget)
                        HStack(spacing: theme.spacing.sm) {
                            budgetManagementActions(budget)
                        }
                    }
                }
                .controlSize(.large)
                .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        // Keep the row anchor on the card itself; without `.contain` the card
        // identifier is pushed down onto every child and overwrites
        // `budgets.link.<id>` / `budgets.adjust.<id>` (same fix as QuickEntryView).
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("budgets.row.\(budget.budgetID)")
    }

    private func budgetEntryAction(_ budget: BudgetProgress) -> some View {
        Button("记一笔关联支出") { onAddExpense(budget.budgetID) }
            .accessibilityIdentifier("budgets.link.\(budget.budgetID)")
            .accessibilityLabel("记一笔关联支出·\(budget.name)")
    }

    @ViewBuilder
    private func budgetManagementActions(_ budget: BudgetProgress) -> some View {
        Button("调整") { editingBudget = budget }
            .accessibilityIdentifier("budgets.adjust.\(budget.budgetID)")
        Button("删除", role: .destructive) { onDelete(budget.budgetID) }
            .accessibilityIdentifier("budgets.delete.\(budget.budgetID)")
        Button("延期") { extendingBudget = budget }
            .accessibilityIdentifier("budgets.extend.\(budget.budgetID)")
        if budget.status == .archived {
            Button("结算归档") { Task { await model.archive(budgetID: budget.budgetID) } }
                .accessibilityIdentifier("budgets.archive.\(budget.budgetID)")
        }
    }

    private func statusLabel(_ status: BudgetStatus) -> String {
        switch status {
        case .future: return "未开始"
        case .active: return "进行中"
        case .archived: return "已归档"
        case .deleted: return "已删除"
        }
    }
}

struct ExtendBudgetSheet: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.dismiss) private var dismiss
    let budget: BudgetProgress
    @Bindable var model: BudgetsViewModel
    @State private var endText: String
    @State private var didExtend = false

    init(budget: BudgetProgress, model: BudgetsViewModel) {
        self.budget = budget
        self.model = model
        let initial = (try? budget.endDate.nextDay) ?? budget.endDate
        _endText = State(initialValue: initial.iso8601)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: theme.spacing.md) {
                Text("延期 · \(budget.name)").font(theme.typography.sectionTitle)
                if !didExtend {
                    Text("新的结束日期（年-月-日）")
                    TextField("结束日期（年-月-日）", text: $endText)
                        .textFieldStyle(.roundedBorder).accessibilityIdentifier("budgets.extension.endText")
                    if let preview = model.settlementPreview, preview.carriedAmount.isPositive {
                        Text("需取回 \(MoneyFormat.yuan(preview.carriedAmount)) 的结转资金。")
                        Text("资金仍在储蓄时可自动取回；已转往其他预算时，请填写要取回的来源金额。手动选择的合计需覆盖全部应返还金额。")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.secondaryText)
                        ForEach(preview.sameSourceCandidates + preview.alternativeSources, id: \.lotID) { source in
                            sourceRow(source)
                        }
                    }
                    Button("确认延期") {
                        Task {
                            guard let validated = LocalDate(iso8601: endText), validated.iso8601 == endText else { return }
                            didExtend = await model.extend(budget, to: validated.startOfDay)
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(model.isSaving || LocalDate(iso8601: endText)?.iso8601 != endText)
                    .accessibilityIdentifier("budgets.extension.submit")
                } else {
                    Text("延期已保存。遗漏期间的支出需逐笔勾选后补入。")
                    if model.missingExpenses.isEmpty { Text("没有待补入的支出。") }
                    ForEach(model.missingExpenses) { expense in
                        Toggle(isOn: Binding(get: { model.selectedMissingExpenseIDs.contains(expense.id) },
                            set: { if $0 { model.selectedMissingExpenseIDs.insert(expense.id) } else { model.selectedMissingExpenseIDs.remove(expense.id) } })) {
                            Text("\(expense.accountingDate.iso8601) · \(expense.note ?? expense.categoryName) · \(MoneyFormat.yuan(expense.amount))")
                        }
                        .toggleStyle(.checkbox)
                        .accessibilityIdentifier("budgets.missing.\(expense.id)")
                    }
                    Button("补入勾选项") { Task { await model.linkSelectedMissingExpenses(budgetID: budget.budgetID) } }
                        .controlSize(.large)
                        .disabled(model.isSaving || model.selectedMissingExpenseIDs.isEmpty)
                        .accessibilityIdentifier("budgets.missing.submit")
                }
                if let error = model.errorMessage {
                    Text(error).foregroundStyle(theme.expense)
                        .accessibilityIdentifier("budgets.extension.error")
                }
                HStack {
                    Spacer()
                    Button(didExtend ? "完成" : "取消") { dismiss() }
                        .controlSize(.large)
                        .keyboardShortcut(.cancelAction)
                }
            }
            .padding(theme.layout.pagePadding)
        }
        .frame(minWidth: 500, minHeight: 300, maxHeight: 700)
        .background(theme.background)
        .task { await model.loadExtensionSources(budgetID: budget.budgetID) }
        .environment(\.timeZone, LedgerTimeZone.timeZone)
        .accessibilityIdentifier("budgets.extension.sheet")
    }

    private func sourceRow(_ source: SettlementSourceCandidate) -> some View {
        let key = BudgetsViewModel.sourceKey(source)
        return HStack {
            Text("\(model.recoveryPoolNames[source.poolID] ?? "预算") · \(source.isAlternative ? "替代来源" : "原资金去向") · 可用 \(MoneyFormat.yuan(source.available))")
                .font(theme.typography.caption)
            TextField("取回金额（元）", text: Binding(get: { model.settlementSourceAmounts[key] ?? "" },
                set: { model.settlementSourceAmounts[key] = $0 }))
                .textFieldStyle(.roundedBorder)
                .frame(width: 150)
                .accessibilityIdentifier("budgets.extension.source.\(source.poolID)")
        }
    }
}

/// A small sheet to rename, extend or adjust the amount of one budget.
struct AdjustBudgetSheet: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.dismiss) private var dismiss
    let budget: BudgetProgress
    let model: BudgetsViewModel
    let now: () -> Date

    @State private var name: String
    @State private var deltaText: String = ""
    @State private var endDate: Date

    init(budget: BudgetProgress, model: BudgetsViewModel, now: @escaping () -> Date) {
        self.budget = budget
        self.model = model
        self.now = now
        _name = State(initialValue: budget.name)
        _endDate = State(initialValue: budget.endDate.startOfDay)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: theme.spacing.md) {
            Text("调整预算")
                .font(theme.typography.sectionTitle)
                .foregroundStyle(theme.primaryText)
            TextField("预算名称", text: $name)
                .textFieldStyle(.roundedBorder)
            DatePicker("结束日期", selection: $endDate, displayedComponents: .date)
            TextField("金额调整（元，可为负）", text: $deltaText)
                .textFieldStyle(.roundedBorder)
            Text("当前余额 \(MoneyFormat.yuan(budget.remaining))")
                .font(theme.typography.caption)
                .foregroundStyle(theme.secondaryText)
            HStack {
                Spacer()
                Button("取消") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("保存调整") {
                    Task {
                        await model.adjust(
                            budgetID: budget.budgetID,
                            newName: name,
                            newEndDate: endDate,
                            amountDeltaText: deltaText
                        )
                        if model.errorMessage == nil {
                            dismiss()
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            }
            .controlSize(.large)
        }
        .padding(theme.layout.pagePadding)
        .frame(minWidth: 360)
        .background(theme.background)
    }
}
