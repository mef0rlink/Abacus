import AbacusCore
import SwiftUI

/// Quick entry: every key field on one compact screen (requirements §4.4/§14.2).
public struct QuickEntryView: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: QuickEntryViewModel
    @State private var dateText: String
    @FocusState private var amountFocused: Bool
    private let onClose: (() -> Void)?

    public init(model: QuickEntryViewModel, onClose: (() -> Void)? = nil) {
        self.model = model
        self.onClose = onClose
        _dateText = State(initialValue: (try? LocalDate(date: model.draft.occurredAt).iso8601) ?? "")
    }

    public var body: some View {
        VStack(spacing: 0) {
            header
            Divider().overlay(theme.divider)
            scrollBody
            Divider().overlay(theme.divider)
            footer
        }
        .frame(minWidth: 460, idealWidth: 520, minHeight: 480, idealHeight: 620)
        .background(theme.background)
        .onExitCommand { close() }
        .task { await model.load() }
        .onAppear { amountFocused = true }
        .environment(\.timeZone, LedgerTimeZone.timeZone)
        .onChange(of: dateText) { _, text in
            if let date = LocalDate(iso8601: text), date.iso8601 == text { model.draft.occurredAt = date.startOfDay }
        }
        .onChange(of: model.draft.occurredAt) { _, date in dateText = (try? LocalDate(date: date).iso8601) ?? "" }
        .alert(
            "预算将超支",
            isPresented: Binding(
                get: { model.pendingConfirmation != nil },
                set: { if !$0 { model.dismissConfirmation() } }
            ),
            presenting: model.pendingConfirmation
        ) { _ in
            Button("返回修改", role: .cancel) { model.cancelPending() }
            Button("确认超支并保存", role: .destructive) {
                // Capture the confirmation synchronously: dismissing the alert
                // writes `false` through the `isPresented` binding above, whose
                // setter calls `dismissConfirmation()` and only drops the
                // presentation. Capturing the plan first guarantees the commit
                // still submits it exactly once even when that write lands
                // before this `Task` body runs.
                model.beginConfirmation()
                Task { await model.confirmPending() }
            }
        } message: { confirmation in
            Text(overdraftMessage(confirmation))
        }
        .onChange(of: model.lastCommit) { _, newValue in
            if newValue != nil { close() }
        }
        // Make the form an accessibility *container* first. Without this, a bare
        // `.accessibilityIdentifier("quickEntry.root")` on the root VStack is pushed
        // down to every direct accessibility child and silently overwrites their own
        // identifiers (the save button became `quickEntry.root` in the real AX tree).
        // `.accessibilityElement(children: .contain)` keeps the root anchor on the
        // container so `quickEntry.save`, `quickEntry.kind`, … stay addressable.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("quickEntry.root")
    }

    private func close() { if let onClose { onClose() } else { dismiss() } }

    // MARK: - Header

    private var header: some View {
        HStack(alignment: .center) {
            Text("快速记账")
                .font(theme.typography.pageTitle)
                .foregroundStyle(theme.primaryText)
            Spacer(minLength: theme.spacing.md)
            Picker("账目类型", selection: kindBinding) {
                ForEach(QuickEntryKind.allCases) { kind in
                    Text(kind.displayName).tag(kind)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: 210)
            .accessibilityIdentifier("quickEntry.kind")
            .disabled(model.recurringOccurrenceID != nil)
        }
        .padding(theme.layout.pagePadding)
    }

    // MARK: - Body

    private var scrollBody: some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: theme.spacing.lg) {
                amountSection
                dateAndCategorySection
                switch model.draft.kind {
                case .expense:
                    budgetSection
                    recoverySection
                case .income:
                    incomeSplitSection
                case .refund:
                    refundSection
                }
                noteSection
                if let errorMessage = model.errorMessage {
                    Text(errorMessage)
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.expense)
                        .accessibilityIdentifier("quickEntry.error")
                }
            }
            .padding(theme.layout.pagePadding)
        }
    }

    private var recoverySection: some View {
        VStack(alignment: .leading, spacing: theme.spacing.sm) {
            Button("查看归档预算追回来源") { Task { await model.loadRecoverySources() } }
                .accessibilityIdentifier("quickEntry.recovery.load")
                .disabled(model.draft.budgetIDs.isEmpty || model.isSaving)
            ForEach(model.settlementPreviews, id: \.budgetID) { preview in
                Text("\(preview.budgetName) · 已净结转 \(MoneyFormat.yuan(preview.carriedAmount))")
                    .font(theme.typography.formLabel)
                Text("储蓄中的同源额度可自动追回；其余来源请填写需要追回的金额。")
                    .font(theme.typography.caption).foregroundStyle(theme.secondaryText)
                ForEach(preview.sameSourceCandidates + preview.alternativeSources, id: \.lotID) { source in
                    HStack {
                        Text("\(model.recoveryPoolNames[source.poolID] ?? source.poolID)\(source.isAlternative ? " · 替代来源" : " · 同源") · 可用 \(MoneyFormat.yuan(source.available))")
                        TextField("追回金额", text: Binding(
                            get: { model.recoveryAmounts[QuickEntryViewModel.recoveryKey(source)] ?? "" },
                            set: { model.recoveryAmounts[QuickEntryViewModel.recoveryKey(source)] = $0 }))
                            .frame(width: 110)
                            .accessibilityIdentifier("quickEntry.recovery.source.\(source.poolID)")
                    }
                }
            }
        }
    }

    private var amountSection: some View {
        VStack(alignment: .leading, spacing: theme.spacing.sm) {
            Text("金额")
                .font(theme.typography.formLabel)
                .foregroundStyle(theme.secondaryText)
            HStack(alignment: .firstTextBaseline, spacing: theme.spacing.xs) {
                Text("¥")
                    .font(theme.typography.amountLarge)
                    .foregroundStyle(theme.secondaryText)
                TextField("0.00", text: $model.draft.amountText)
                    .textFieldStyle(.plain)
                    .font(theme.typography.amountLarge)
                    .foregroundStyle(theme.primaryText)
                    .focused($amountFocused)
                    .accessibilityLabel("金额，单位元")
                    .accessibilityIdentifier("quickEntry.amount")
                    .onSubmit { Task { await saveValidatedDate() } }
            }
            .padding(theme.spacing.md)
            .background(
                theme.elevatedSurface,
                in: RoundedRectangle(cornerRadius: theme.radius.md, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: theme.radius.md, style: .continuous)
                    .strokeBorder(amountFocused ? theme.focusRing : theme.divider, lineWidth: amountFocused ? 2 : 1)
            )
        }
    }

    private var dateAndCategorySection: some View {
        VStack(alignment: .leading, spacing: theme.spacing.sm) {
            Text("日期与分类")
                .font(theme.typography.formLabel)
                .foregroundStyle(theme.secondaryText)
            TextField("日期（年-月-日）", text: $dateText)
                .textFieldStyle(.roundedBorder).accessibilityIdentifier("quickEntry.dateText")
            if LocalDate(iso8601: dateText)?.iso8601 != dateText { Text("请输入有效日期，如 2026-09-10").foregroundStyle(theme.expense) }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: theme.spacing.sm) {
                    datePicker
                    categoryPicker
                }
                VStack(spacing: theme.spacing.sm) {
                    datePicker
                    categoryPicker
                }
            }
        }
    }

    private var datePicker: some View {
        DatePicker(
            "日期与时间",
            selection: $model.draft.occurredAt,
            displayedComponents: [.date, .hourAndMinute]
        )
        .labelsHidden()
        .accessibilityLabel("日期与时间")
        .accessibilityIdentifier("quickEntry.date")
    }

    @ViewBuilder
    private var categoryPicker: some View {
        if let options = model.state.content {
            Picker("分类（选填）", selection: categoryBinding) {
                Text("未分类").tag("")
                ForEach(options.categories) { category in
                    Text(category.name).tag(category.id)
                }
            }
            .labelsHidden()
            .accessibilityLabel("分类（选填）")
            .accessibilityIdentifier("quickEntry.category")
        } else {
            Text("分类加载中…")
                .font(theme.typography.caption)
                .foregroundStyle(theme.tertiaryText)
        }
    }

    @ViewBuilder
    private var budgetSection: some View {
        if let options = model.state.content {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                Text("关联预算（可多选，每个预算全额扣减）")
                    .font(theme.typography.formLabel)
                    .foregroundStyle(theme.secondaryText)
                let ledgerDate = try? LocalDate(date: model.draft.occurredAt)
                let eligible = options.budgets.filter { budget in
                    guard let ledgerDate else { return true }
                    return budget.contains(ledgerDate)
                }
                if eligible.isEmpty {
                    Text("没有覆盖该日期的预算")
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.tertiaryText)
                } else {
                    FlowChips(items: eligible) { budget in
                        let selected = model.draft.budgetIDs.contains(budget.id)
                        BudgetSelectionButton(name: budget.name, selected: selected) {
                            toggleBudget(budget.id)
                        }
                        .accessibilityIdentifier("quickEntry.budget.\(budget.id)")
                    }
                }
                let unavailable = model.draft.budgetIDs.filter { id in !eligible.contains { $0.id == id } }
                if !unavailable.isEmpty {
                    Text("所选预算已不可用或不覆盖该日期，请移除关联后再保存。")
                        .font(theme.typography.caption).foregroundStyle(theme.expense)
                    ForEach(unavailable, id: \.self) { id in
                        let name = options.budgets.first { $0.id == id }?.name ?? "已删除或不可用的预算"
                        HStack {
                            Text(name).font(theme.typography.caption)
                            Spacer()
                            Button("移除关联") { toggleBudget(id) }
                                .accessibilityLabel("移除\(name)的关联")
                                .accessibilityIdentifier("quickEntry.removeUnavailableBudget.\(id)")
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var incomeSplitSection: some View {
        if let options = model.state.content {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                Text("收入分配（合计必须等于收入额）")
                    .font(theme.typography.formLabel)
                    .foregroundStyle(theme.secondaryText)
                ForEach($model.draft.incomeSplits) { $split in
                    incomeSplitRow(split: $split, budgets: options.budgets)
                }
                HStack {
                    Button("添加分配") {
                        model.draft.incomeSplits.append(IncomeSplitDraft(kind: .unallocated))
                    }
                    .accessibilityIdentifier("quickEntry.addSplit")
                    Spacer()
                    Text(splitSummary)
                        .font(theme.typography.caption)
                        .foregroundStyle(splitMatches ? theme.income : theme.expense)
                        .accessibilityIdentifier("quickEntry.splitSummary")
                }
            }
        }
    }

    private func incomeSplitRow(
        split: Binding<IncomeSplitDraft>,
        budgets: [BudgetOption]
    ) -> some View {
        HStack(spacing: theme.spacing.sm) {
            Picker("分配类型", selection: split.kind) {
                ForEach(IncomeSplitKind.allCases) { kind in
                    Text(kind.displayName).tag(kind)
                }
            }
            .labelsHidden()
            .frame(width: 110)

            if split.wrappedValue.kind == .budget {
                Picker("预算", selection: split.budgetID) {
                    Text("选择预算").tag(String?.none)
                    ForEach(budgets) { budget in
                        Text(budget.name).tag(String?.some(budget.id))
                    }
                }
                .labelsHidden()
                .frame(minWidth: 120)
            } else {
                Spacer(minLength: 0)
            }

            TextField("金额", text: split.amountText)
                .textFieldStyle(.roundedBorder)
                .frame(width: 110)
                .accessibilityIdentifier("quickEntry.splitAmount")

            Button(role: .destructive) {
                model.draft.incomeSplits.removeAll { $0.id == split.wrappedValue.id }
            } label: {
                Image(systemName: "minus.circle")
                    .font(.system(size: 16))
                    .frame(width: theme.accessibility.minimumHitTarget, height: theme.accessibility.minimumHitTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("删除该分配")
        }
    }

    @ViewBuilder
    private var refundSection: some View {
        if let options = model.state.content {
            VStack(alignment: .leading, spacing: theme.spacing.sm) {
                Text("原支出（退款必须关联原支出）")
                    .font(theme.typography.formLabel)
                    .foregroundStyle(theme.secondaryText)
                Picker("原支出", selection: originalExpenseBinding) {
                    Text("请选择原支出").tag("")
                    ForEach(options.refundableExpenses) { expense in
                        Text(
                            "\(DateFormat.compact(expense.accountingDate)) · \(expense.categoryName) "
                                + "\(MoneyFormat.yuan(expense.amount))（可退 \(MoneyFormat.yuan(expense.refundable))）"
                        )
                        .tag(expense.id)
                    }
                }
                .labelsHidden()
                .accessibilityIdentifier("quickEntry.originalExpense")
                if let selected = selectedRefundable(in: options) {
                    Text("该原支出最多可退 \(MoneyFormat.yuan(selected.refundable))")
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.secondaryText)
                }
            }
        }
    }

    private var noteSection: some View {
        VStack(alignment: .leading, spacing: theme.spacing.sm) {
            Text("备注（选填）")
                .font(theme.typography.formLabel)
                .foregroundStyle(theme.secondaryText)
            TextField("输入用途或商家", text: $model.draft.note)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("quickEntry.note")
        }
    }

    // MARK: - Footer

    private var footer: some View {
        HStack {
            Text("⌘↩ 快速保存 · Esc 取消")
                .font(theme.typography.caption)
                .foregroundStyle(theme.tertiaryText)
            Spacer()
            Button("取消") { close() }
                .keyboardShortcut(.cancelAction)
            Button {
                Task { await saveValidatedDate() }
            } label: {
                if model.isSaving {
                    ProgressView().controlSize(.small)
                } else {
                    Text("保存账目")
                }
            }
            .buttonStyle(.borderedProminent)
            .keyboardShortcut(.return, modifiers: .command)
            .disabled(!model.draft.isSavable || model.isSaving || LocalDate(iso8601: dateText)?.iso8601 != dateText)
            .accessibilityIdentifier("quickEntry.save")
        }
        .controlSize(.large)
        .padding(theme.layout.pagePadding)
    }

    // MARK: - Bindings / helpers

    private func saveValidatedDate() async {
        guard let date = LocalDate(iso8601: dateText), date.iso8601 == dateText else { return }
        if (try? LocalDate(date: model.draft.occurredAt)) != date { model.draft.occurredAt = date.startOfDay }
        await model.save()
    }

    private var kindBinding: Binding<QuickEntryKind> {
        Binding(
            get: { model.draft.kind },
            set: { newKind in
                switch newKind {
                case .expense: model.startExpense()
                case .income: model.startIncome()
                case .refund: model.startRefund(expenseID: "")
                }
            }
        )
    }

    private var categoryBinding: Binding<String> {
        Binding(
            get: { model.draft.categoryID ?? "" },
            set: { newValue in
                if newValue.isEmpty {
                    model.draft.categoryID = nil
                    model.draft.categoryName = nil
                } else {
                    model.draft.categoryID = newValue
                    model.draft.categoryName = model.state.content?.categories
                        .first { $0.id == newValue }?.name
                }
            }
        )
    }

    private var originalExpenseBinding: Binding<String> {
        Binding(
            get: { model.draft.originalExpenseID ?? "" },
            set: { model.draft.originalExpenseID = $0.isEmpty ? nil : $0 }
        )
    }

    private func toggleBudget(_ id: String) {
        if let index = model.draft.budgetIDs.firstIndex(of: id) {
            model.draft.budgetIDs.remove(at: index)
        } else {
            model.draft.budgetIDs.append(id)
        }
    }

    private func selectedRefundable(in options: QuickEntryOptions) -> RefundableExpenseOption? {
        guard let id = model.draft.originalExpenseID else { return nil }
        return options.refundableExpenses.first { $0.id == id }
    }

    private var splitMatches: Bool {
        guard let total = model.draft.parsedAmount, let splits = model.draft.parsedSplitTotal else {
            return false
        }
        return total == splits && total.isPositive
    }

    private var splitSummary: String {
        let totalText = model.draft.parsedAmount.map(MoneyFormat.yuan) ?? "—"
        let splitText = model.draft.parsedSplitTotal.map(MoneyFormat.yuan) ?? "—"
        return "已分配 \(splitText) / 收入 \(totalText)"
    }

    private func overdraftMessage(_ confirmation: QuickEntryConfirmation) -> String {
        guard let first = confirmation.warnings.first else {
            return "该操作会使预算超支 \(MoneyFormat.yuan(confirmation.overdraftTotal))，是否仍然保存？"
        }
        return "「\(first.budgetName)」保存后将变为 \(MoneyFormat.yuan(first.remainingAfter))，"
            + "超支 \(MoneyFormat.yuan(first.overdraft))。是否仍然保存？"
    }
}

/// Budget choices wrap into columns instead of overflowing the entry sheet.
private struct FlowChips<Item: Identifiable, Content: View>: View {
    let items: [Item]
    let content: (Item) -> Content

    init(items: [Item], @ViewBuilder content: @escaping (Item) -> Content) {
        self.items = items
        self.content = content
    }

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), alignment: .leading)], alignment: .leading, spacing: 8) {
            ForEach(items) { item in
                content(item)
            }
        }
    }
}
