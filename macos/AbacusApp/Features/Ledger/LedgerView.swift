import AbacusCore
import SwiftUI
import Charts

/// The ledger (账目流水) screen. It shows expenses, income and refunds, and offers
/// a refund entry point on expenses that still have a refundable balance.
public struct LedgerView: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    @State private var historyRequest: HistoryRequest?
    @State private var filterError: String?
    @State private var keyword = ""
    @State private var typeChoice = "all"
    @State private var categoryChoice = "all"
    @State private var budgetChoice = "all"
    @State private var useDates = false
    @State private var startDate = Date()
    @State private var endDate = Date()
    private let model: LedgerViewModel
    private let onRefund: (String) -> Void

    public init(model: LedgerViewModel, onRefund: @escaping (String) -> Void) {
        self.model = model
        self.onRefund = onRefund
    }

    public var body: some View {
        Group {
            switch model.state {
            case .locked:
                EmptyStateView(title: "账本已锁定", message: "解锁后可查看流水", systemImage: "lock.fill")
            case .loading:
                LoadingStateView()
            case .empty:
                VStack {
                    filters
                    EmptyStateView(title: "暂无匹配流水", message: "调整筛选条件，或记一笔新账。", systemImage: "list.bullet")
                }
            case .error(let error):
                ErrorStateView(error: error) { Task { await model.load() } }
            case .content(let entries):
                VStack(spacing: 0) {
                    filters
                    list(entries)
                }
            }
        }
        .task { await model.load() }
        .background(theme.background)
        .environment(\.timeZone, LedgerTimeZone.timeZone)
        .sheet(item: $historyRequest) { request in
            if let actions = model.actions {
                HistoryActionSheet(model: actions, member: request.member, action: request.action)
                    .environment(\.abacusTheme, theme)
                    .environment(\.abacusMotion, motion)
            }
        }
        .onChange(of: model.actions?.completion) { _, _ in Task { await model.load() } }
    }

    private var filters: some View {
        VStack(alignment: .leading, spacing: theme.spacing.sm) {
            HStack {
                TextField("搜索备注", text: $keyword)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("ledger.filter.keyword")
                Picker("类型", selection: $typeChoice) {
                    Text("全部").tag("all")
                    Text("支出").tag("expense")
                    Text("收入").tag("income")
                    Text("退款").tag("refund")
                }
                .frame(width: 150)
                .accessibilityIdentifier("ledger.filter.type")
                Button("筛选") { applyFilter() }
                    .accessibilityIdentifier("ledger.filter.apply")
            }
            HStack {
                Picker("分类", selection: $categoryChoice) {
                    Text("全部分类").tag("all")
                    Text("未分类").tag("uncategorized")
                    ForEach(model.categories) { category in
                        Text(category.name).tag(category.id)
                    }
                }
                .accessibilityIdentifier("ledger.filter.category")
                Picker("预算", selection: $budgetChoice) {
                    Text("全部预算").tag("all")
                    ForEach(model.budgets) { budget in
                        Text(budget.name).tag(budget.budgetID)
                    }
                }
                .accessibilityIdentifier("ledger.filter.budget")
                Toggle("日期", isOn: $useDates)
                    .toggleStyle(.checkbox)
            }
            if useDates {
                HStack {
                    DatePicker("起始", selection: $startDate, displayedComponents: .date)
                    DatePicker("结束", selection: $endDate, displayedComponents: .date)
                }
            }
            if let filterError { Text(filterError).foregroundStyle(theme.expense) }
            if let summary = model.summary {
                Text("收入 \(MoneyFormat.yuan(summary.income)) · 支出 \(MoneyFormat.yuan(summary.expense)) · 净额 \(MoneyFormat.yuan(summary.net)) · 本期退款到账 \(MoneyFormat.yuan(summary.refundReceived))")
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.secondaryText)
                    .accessibilityIdentifier("ledger.filter.summary")
                Text("收入、支出和净额按统计归属日；退款记录按到账日显示。")
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.tertiaryText)
            }
        }
        .padding(theme.layout.pagePadding)
    }

    private func applyFilter() {
        filterError = nil
        let category: LedgerEntryFilter.Category
        switch categoryChoice {
        case "all": category = .all
        case "uncategorized": category = .uncategorized
        default: category = .id(categoryChoice)
        }
        let type = TransactionType(rawValue: typeChoice)
        let range: LedgerDateRange?
        if useDates,
           let start = try? LocalDate(date: startDate),
           let end = try? LocalDate(date: endDate) {
            guard let validated = try? LedgerDateRange(start: start, end: end) else {
                filterError = "结束日期不能早于开始日期"
                return
            }
            range = validated
        } else {
            range = nil
        }
        model.filter = LedgerEntryFilter(range: range, type: type, category: category,
            budgetID: budgetChoice == "all" ? nil : budgetChoice, noteKeyword: keyword)
        Task { await model.load() }
    }

    private func list(_ entries: [LedgerEntryRow]) -> some View {
        ScrollView(.vertical) {
            LazyVStack(alignment: .leading, spacing: theme.layout.cardSpacing) {
                ForEach(entries) { entry in
                    EntryCard(entry: entry, onRefund: onRefund,
                        onEdit: { historyRequest = HistoryRequest(member: TrashMember(kind: .transaction, id: entry.id), action: .edit) },
                        onDelete: { historyRequest = HistoryRequest(member: TrashMember(kind: .transaction, id: entry.id), action: .delete) })
                }
            }
            .padding(theme.layout.pagePadding)
            .frame(maxWidth: theme.layout.contentMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .accessibilityIdentifier("ledger.content")
        .animation(motion.updateAnimation, value: entries)
    }
}

/// One ledger entry card, including the linked-refund action.
struct EntryCard: View {
    @Environment(\.abacusTheme) private var theme
    let entry: LedgerEntryRow
    let onRefund: (String) -> Void
    let onEdit: () -> Void
    let onDelete: () -> Void

    private var title: String {
        if let note = entry.note, !note.isEmpty { return note }
        return entry.categoryName
    }

    private var amountTint: Color {
        switch entry.type {
        case .expense: return theme.expense
        case .income, .refund: return theme.income
        }
    }

    var body: some View {
        AbacusCard {
            HStack(alignment: .top, spacing: theme.spacing.md) {
                EntryTypeBadge(type: entry.type)
                VStack(alignment: .leading, spacing: theme.spacing.xs) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(title)
                            .font(theme.typography.cardTitle)
                            .foregroundStyle(theme.primaryText)
                        Spacer(minLength: theme.spacing.sm)
                        Text(MoneyFormat.ledger(entry.type, amount: entry.amount))
                            .font(theme.typography.amountMedium)
                            .foregroundStyle(amountTint)
                    }
                    Text(subtitle)
                        .font(theme.typography.caption)
                        .foregroundStyle(theme.secondaryText)
                    if entry.type == .refund, let original = entry.originalExpenseID {
                        Text("原支出：\(original)")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.tertiaryText)
                    }
                    if entry.type == .expense, entry.refundableAmount.isPositive {
                        HStack {
                            Text("已退 \(MoneyFormat.yuan(entry.refundedAmount)) · 可退 \(MoneyFormat.yuan(entry.refundableAmount))")
                                .font(theme.typography.caption)
                                .foregroundStyle(theme.tertiaryText)
                            Spacer()
                            Button("退款") { onRefund(entry.id) }
                                .controlSize(.large)
                                .accessibilityIdentifier("ledger.refund.\(entry.id)")
                        }
                    }
                    HStack {
                        Spacer()
                        Button("编辑", action: onEdit).accessibilityIdentifier("ledger.edit.\(entry.id)")
                        Button("删除", role: .destructive, action: onDelete).accessibilityIdentifier("ledger.delete.\(entry.id)")
                    }.controlSize(.large)
                }
            }
        }
        // Keep the row anchor on the card itself; without `.contain` the card
        // identifier is pushed down and overwrites `ledger.refund.<id>` (same
        // fix as QuickEntryView).
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("ledger.entry.\(entry.id)")
    }

    private var subtitle: String {
        var parts = [entry.type.displayName, DateFormat.slashDate(entry.accountingDate)]
        if !entry.budgetNames.isEmpty {
            parts.append(entry.budgetNames.joined(separator: "、"))
        }
        return parts.joined(separator: " · ")
    }
}

private extension TransactionType {
    var displayName: String {
        switch self {
        case .expense: return "支出"
        case .income: return "收入"
        case .refund: return "退款"
        }
    }
}

/// P5 statistics derived from the same committed facts as the ledger.
public struct StatisticsView: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    @State private var rangeError: String?
    @State private var periodChoice = "month"
    @State private var anchor = Date()
    @State private var customStart = Date()
    @State private var customEnd = Date()
    private let model: StatisticsViewModel

    public init(model: StatisticsViewModel) {
        self.model = model
        _anchor = State(initialValue: model.initialDate)
        _customStart = State(initialValue: model.initialDate)
        _customEnd = State(initialValue: model.initialDate)
    }

    public var body: some View {
        VStack(spacing: 0) {
            HStack {
                Picker("范围", selection: $periodChoice) {
                    Text("日").tag("day")
                    Text("周").tag("week")
                    Text("月").tag("month")
                    Text("年").tag("year")
                    Text("自定义").tag("custom")
                }
                .frame(width: 160)
                if periodChoice == "custom" {
                    DatePicker("开始", selection: $customStart, displayedComponents: .date)
                    DatePicker("结束", selection: $customEnd, displayedComponents: .date)
                } else {
                    DatePicker("日期", selection: $anchor, displayedComponents: .date)
                }
                Button("查询") { reload() }
                    .accessibilityIdentifier("statistics.query")
            }
            .padding(theme.layout.pagePadding)
            if let rangeError { Text(rangeError).foregroundStyle(theme.expense) }
            Group {
                switch model.state {
                case .locked:
                    EmptyStateView(title: "账本已锁定", message: "解锁后可查看统计", systemImage: "lock.fill")
                case .loading:
                    LoadingStateView()
                case .empty:
                    EmptyStateView(title: "暂无统计", message: "记录收支后会显示在这里。", systemImage: "chart.bar")
                case .error(let error):
                    ErrorStateView(error: error) { reload() }
                case .content(let statistics):
                    contents(statistics)
                }
            }
        }
        .task { reload() }
        .background(theme.background)
        .environment(\.timeZone, LedgerTimeZone.timeZone)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("statistics.page")
    }

    private func reload() {
        rangeError = nil
        guard let date = try? LocalDate(date: anchor) else { return }
        let period: StatisticsPeriod
        switch periodChoice {
        case "day": period = .day(date)
        case "week": period = .week(date)
        case "year": period = .year(date.year)
        case "custom":
            guard let start = try? LocalDate(date: customStart),
                  let end = try? LocalDate(date: customEnd),
                  let range = try? LedgerDateRange(start: start, end: end) else { rangeError = "结束日期不能早于开始日期"; return }
            period = .custom(range)
        default: period = .month(date)
        }
        Task { await model.load(period) }
    }

    private func contents(_ statistics: DetailedStatistics) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: theme.spacing.md) {
                AbacusCard {
                    VStack(alignment: .leading, spacing: theme.spacing.sm) {
                        Text("收支汇总").font(theme.typography.cardTitle)
                        Text("收入 \(MoneyFormat.yuan(statistics.totals.income))")
                        Text("支出 \(MoneyFormat.yuan(statistics.totals.expense))")
                        Text("净额 \(MoneyFormat.yuan(statistics.totals.net))")
                        Text("本期退款到账 \(MoneyFormat.yuan(statistics.totals.refundReceived))")
                            .font(theme.typography.caption)
                        Text("退款冲销原支出日期，不计普通收入。")
                            .font(theme.typography.caption)
                            .foregroundStyle(theme.secondaryText)
                    }
                }
                AbacusCard {
                    VStack(alignment: .leading, spacing: theme.spacing.sm) {
                        Text("每日支出").font(theme.typography.cardTitle)
                        Chart(statistics.dailyExpense) { point in
                            BarMark(x: .value("日期", point.date.startOfDay, unit: .day), y: .value("支出（元）", Double(point.amount.cents) / 100))
                                .foregroundStyle(theme.expense)
                        }
                        .chartXScale(domain: statistics.range.start.startOfDay...statistics.range.end.startOfDay.addingTimeInterval(86_400))
                        .chartXAxis {
                            AxisMarks(values: .stride(by: .day, count: max(1, Int(statistics.range.end.startOfDay.timeIntervalSince(statistics.range.start.startOfDay) / 86_400) / 6))) {
                                AxisGridLine()
                                AxisTick()
                                AxisValueLabel(format: .dateTime.month(.twoDigits).day(.twoDigits))
                            }
                        }
                        .frame(height: 190).accessibilityIdentifier("statistics.dailyChart")
                        ForEach(statistics.dailyExpense) { point in
                            HStack {
                                Text(point.date.iso8601)
                                Spacer()
                                Text(MoneyFormat.yuan(point.amount))
                            }
                        }
                    }
                }
                AbacusCard {
                    VStack(alignment: .leading, spacing: theme.spacing.sm) {
                        Text("分类构成").font(theme.typography.cardTitle)
                        Chart(statistics.categoryExpense) { item in
                            BarMark(x: .value("净支出（元）", Double(item.amount.cents) / 100), y: .value("分类", item.name))
                                .foregroundStyle(theme.accent)
                        }.frame(height: max(100, CGFloat(statistics.categoryExpense.count) * 30))
                        ForEach(statistics.categoryExpense) { item in
                            HStack {
                                Text(item.name)
                                Spacer()
                                Text(MoneyFormat.yuan(item.amount))
                            }
                        }
                    }
                }
                AbacusCard {
                    VStack(alignment: .leading, spacing: theme.spacing.sm) {
                        Text("月度储蓄变化").font(theme.typography.cardTitle)
                        Chart(statistics.monthlySavings) { point in
                            LineMark(x: .value("月份", point.month.startOfDay, unit: .month), y: .value("储蓄结余（元）", Double(point.endingBalance.cents) / 100))
                                .foregroundStyle(theme.income)
                            PointMark(x: .value("月份", point.month.startOfDay, unit: .month), y: .value("储蓄结余（元）", Double(point.endingBalance.cents) / 100))
                                .foregroundStyle(theme.income)
                        }.frame(height: 190).accessibilityIdentifier("statistics.savingsChart")
                        ForEach(statistics.monthlySavings) { point in
                            HStack {
                                Text(point.month.iso8601)
                                Spacer()
                                Text("变化 \(MoneyFormat.yuan(point.change)) · 结余 \(MoneyFormat.yuan(point.endingBalance))")
                            }
                        }
                    }
                }
            }
            .padding(theme.layout.pagePadding)
            .frame(maxWidth: theme.layout.contentMaxWidth)
            .frame(maxWidth: .infinity)
        }
        .background(theme.background)
        .accessibilityIdentifier("statistics.content")
        .animation(motion.updateAnimation, value: statistics)
        .onAppear { UIDiagnostics.chart(points: statistics.dailyExpense.count + statistics.categoryExpense.count + statistics.monthlySavings.count) }
    }
}

public struct HistoryRequest: Identifiable {
    public let member: TrashMember
    public let action: HistoryAction
    public let groupID: String?
    public var id: String { "\(member.id)#\(action.id)" }
    public init(member: TrashMember, action: HistoryAction, groupID: String? = nil) {
        self.member = member; self.action = action; self.groupID = groupID
    }
}

public struct HistoryActionSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.abacusTheme) private var theme
    @Bindable private var model: HistoryActionsModel
    private let member: TrashMember
    private let action: HistoryAction
    private let groupID: String?
    public init(model: HistoryActionsModel, member: TrashMember, action: HistoryAction, groupID: String? = nil) {
        self.model = model; self.member = member; self.action = action; self.groupID = groupID
    }
    public var body: some View {
        VStack(alignment: .leading, spacing: theme.spacing.md) {
            Text(action.title).font(theme.typography.pageTitle)
            ScrollView {
                VStack(alignment: .leading, spacing: theme.spacing.md) {
                    Group {
                    if let context = model.context {
                        if let transaction = context.transaction {
                            Text("\(transaction.category.displayName) · \(MoneyFormat.yuan(transaction.amount))")
                            if action == .edit {
                                TextField("金额（元）", text: $model.amountText).accessibilityIdentifier("history.amount")
                                DatePicker("发生日期", selection: $model.occurredAt, displayedComponents: .date)
                                if transaction.type != .refund {
                                    Picker("分类", selection: $model.categoryID) {
                                        Text("未分类").tag("")
                                        if let id = transaction.category.categoryID, !context.categories.contains(where: { $0.id == id }) {
                                            Text(transaction.category.displayName + "（历史分类）").tag(id)
                                        }
                                        ForEach(context.categories) { Text($0.name).tag($0.id) }
                                    }
                                }
                                TextField("备注", text: $model.note).accessibilityIdentifier("history.note")
                                if transaction.type == .expense {
                                    Text("关联预算（每个预算扣全额，已有退款一起重新规划）")
                                    ForEach(context.budgets.filter { $0.status != .deleted || model.budgetIDs.contains($0.id) }) { budget in
                                        BudgetSelectionButton(name: budget.name, selected: model.budgetIDs.contains(budget.id)) {
                                            if model.budgetIDs.contains(budget.id) { model.budgetIDs.remove(budget.id) }
                                            else { model.budgetIDs.insert(budget.id) }
                                        }
                                        .accessibilityIdentifier("history.budget.\(budget.id)")
                                    }
                                } else if transaction.type == .income {
                                    Text("收入分配（总和须等于收入）")
                                    ForEach(context.poolNames.keys.sorted(), id: \.self) { pool in
                                        HStack {
                                            Text(context.poolNames[pool] ?? pool)
                                            TextField("分配金额", text: Binding(get: { model.allocationAmounts[pool] ?? "" }, set: { model.allocationAmounts[pool] = $0 }))
                                        }
                                    }
                                }
                            }
                        } else if let budget = context.budget { Text(budget.name) }
                        else if let category = context.category { Text(category.name) }
                        if action != .purge && (action != .delete || context.transaction?.type != .expense) {
                            if !context.incomeSources.isEmpty {
                                Text("收入追回来源：原分配池可用的原来源自动收回，转移或耗用后请明确填写。")
                                ForEach(context.incomeSources) { source in
                                    HStack {
                                        Text("\(context.poolNames[source.poolID] ?? source.poolID) · \(source.isAlternative ? "替代" : "同源") · 可用 \(MoneyFormat.yuan(source.available))")
                                        TextField("追回金额", text: Binding(get: { model.incomeSourceAmounts[source.id] ?? "" }, set: { model.incomeSourceAmounts[source.id] = $0 }))
                                            .frame(width: 110)
                                    }
                                }
                            }
                            ForEach(context.settlementPreviews.filter { preview in
                                context.transaction?.type != .expense || model.budgetIDs.contains(preview.budgetID)
                            }, id: \.budgetID) { preview in
                                Text("\(preview.budgetName) · 已净结转 \(MoneyFormat.yuan(preview.carriedAmount))")
                                Text("需要追回时可填写来源；储蓄中可直接返回的同源额度自动处理。")
                                    .font(theme.typography.caption)
                                ForEach(preview.sameSourceCandidates + preview.alternativeSources, id: \.lotID) { source in
                                    HStack {
                                        Text("\(context.poolNames[source.poolID] ?? source.poolID) · \(source.isAlternative ? "替代" : "同源") · 可用 \(MoneyFormat.yuan(source.available))")
                                        TextField("追回金额", text: Binding(get: { model.settlementSourceAmounts[QuickEntryViewModel.recoveryKey(source)] ?? "" }, set: { model.settlementSourceAmounts[QuickEntryViewModel.recoveryKey(source)] = $0 }))
                                            .frame(width: 110)
                                    }
                                }
                            }
                        }
                    } else if model.errorMessage == nil { ProgressView() }
                    }
                    .disabled(model.isSaving || model.previewMessage != nil)
                    if let error = model.errorMessage { Text(error).foregroundStyle(theme.expense).accessibilityIdentifier("history.error") }
                    if let preview = model.previewMessage {
                        Text(preview).accessibilityIdentifier("history.preview")
                        HStack {
                            Button("返回修改") { model.cancelPreview() }
                            Button("确认保存") { Task { await model.confirm() } }
                                .buttonStyle(.borderedProminent).accessibilityIdentifier("history.confirm")
                        }
                        .controlSize(.large)
                    }
                }.textFieldStyle(.roundedBorder)
            }
            HStack {
                Button("取消") { dismiss() }
                Spacer()
                Button("预览影响") { Task { await model.preview(action, groupID: groupID) } }
                    .disabled(model.isSaving || model.context == nil || model.previewMessage != nil)
                    .accessibilityIdentifier("history.prepare")
            }
            .controlSize(.large)
        }
        .padding(theme.layout.pagePadding).frame(width: 620, height: 620)
        .foregroundStyle(theme.primaryText)
        .background(theme.background)
        .tint(theme.accent)
        .abacusAppearance(scheme: theme.preferredColorScheme)
        .environment(\.timeZone, LedgerTimeZone.timeZone)
        .task { await model.load(member) }
        .onChange(of: model.completion) { _, _ in dismiss() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("history.sheet")
    }
}

public struct TrashView: View {
    @Environment(\.abacusTheme) private var theme
    @Environment(\.abacusMotion) private var motion
    @State private var selected: HistoryRequest?
    private let model: HistoryActionsModel
    public init(model: HistoryActionsModel) { self.model = model }
    public var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: theme.spacing.md) {
                Text("最近删除 · 保留 30 天").font(theme.typography.pageTitle)
                Text("删除已撤销或结算业务效果。永久删除只清理可恢复内容，不再改变余额；保留最小经济凭证，旧备份不追溯删除。")
                    .font(theme.typography.caption).foregroundStyle(theme.secondaryText)
                if model.trash.isEmpty { Text("暂无删除记录") }
                ForEach(model.trash) { row in
                    AbacusCard {
                        VStack(alignment: .leading, spacing: theme.spacing.sm) {
                            Text(row.title).font(theme.typography.cardTitle)
                            Text("\(row.group.members.count) 项 · 恢复期限 \(row.group.purgeAfter.formatted(date: .numeric, time: .omitted))")
                                .font(theme.typography.caption)
                            HStack {
                                Button("恢复") { selected = HistoryRequest(member: row.primary, action: .restore, groupID: row.id) }
                                    .accessibilityIdentifier("trash.restore.\(row.id)")
                                Button("永久删除", role: .destructive) { selected = HistoryRequest(member: row.primary, action: .purge, groupID: row.id) }
                                    .accessibilityIdentifier("trash.purge.\(row.id)")
                            }
                        }
                    }
                }
                if let error = model.errorMessage { Text(error).foregroundStyle(theme.expense) }
            }.padding(theme.layout.pagePadding).frame(maxWidth: theme.layout.contentMaxWidth)
        }
        .task { await model.loadTrash() }
        .sheet(item: $selected) { request in
            HistoryActionSheet(model: model, member: request.member, action: request.action, groupID: request.groupID)
                .environment(\.abacusTheme, theme)
                .environment(\.abacusMotion, motion)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("trash.page")
        .background(theme.background)
        .animation(motion.updateAnimation, value: model.trash.map(\.id))
    }
}
