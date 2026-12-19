import AbacusCore
import SwiftUI

public struct RecurringView: View {
    @Environment(\.abacusTheme) private var theme
    private let service: any RecurringManaging
    private let queries: any LedgerQuerying
    private let session: LedgerSession
    private let now: @MainActor () -> Date
    private let onDraft: (RecurringOccurrence) -> Void
    private let onChanged: () -> Void
    @State private var rules: [RecurringTemplate] = []
    @State private var pending: [RecurringOccurrence] = []
    @State private var options: QuickEntryOptions?
    @State private var name = ""
    @State private var amount = ""
    @State private var cadence: RecurringCadence = .monthly
    @State private var startDate: Date
    @State private var categoryID = ""
    @State private var budgetIDs: Set<String> = []
    @State private var note = ""
    @State private var message: String?
    @State private var busy = false
    @State private var postingMode: RecurringPostingMode = .automatic
    @State private var editingRule: RecurringTemplate?
    @State private var failures: [String: String] = [:]
    @State private var loadToken = 0

    public init(service: any RecurringManaging, queries: any LedgerQuerying, session: LedgerSession,
                now: @escaping @MainActor () -> Date, onDraft: @escaping (RecurringOccurrence) -> Void,
                onChanged: @escaping () -> Void) {
        self.service = service; self.queries = queries; self.session = session; self.now = now
        self.onDraft = onDraft; self.onChanged = onChanged
        _startDate = State(initialValue: now())
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: theme.spacing.lg) {
                Text("周期支出").font(theme.typography.pageTitle)
                Text("固定支出设置一次，到期自动记账。软件关闭或账本锁定时，下一次打开并解锁后补记。也可选择提醒后确认。")
                    .foregroundStyle(theme.secondaryText)
                GroupBox(editingRule == nil ? "建立周期支出" : "修改周期支出") {
                    VStack(alignment: .leading, spacing: theme.spacing.md) {
                        TextField("名称，如房租或订阅", text: $name).accessibilityIdentifier("recurring.name")
                        TextField("金额（元）", text: $amount).accessibilityIdentifier("recurring.amount")
                        Picker("周期", selection: $cadence) {
                            ForEach(RecurringCadence.allCases) { Text($0.title).tag($0) }
                        }.accessibilityIdentifier("recurring.cadence")
                        Picker("入账方式", selection: $postingMode) {
                            ForEach(RecurringPostingMode.allCases) { Text($0.title).tag($0) }
                        }.accessibilityIdentifier("recurring.mode")
                        DatePicker("首次到期", selection: $startDate, displayedComponents: .date)
                            .accessibilityIdentifier("recurring.date")
                        Picker("分类", selection: $categoryID) {
                            Text("未分类").tag("")
                            ForEach(options?.categories ?? []) { Text($0.name).tag($0.id) }
                        }.accessibilityIdentifier("recurring.category")
                        if let options, !options.budgets.isEmpty {
                            Text("关联预算（可多选）").font(theme.typography.formLabel)
                            ForEach(options.budgets) { budget in
                                Toggle(budget.name, isOn: Binding(
                                    get: { budgetIDs.contains(budget.id) },
                                    set: { if $0 { budgetIDs.insert(budget.id) } else { budgetIDs.remove(budget.id) } }))
                            }
                        }
                        ForEach(budgetIDs.filter { id in !(options?.budgets.contains { $0.id == id } ?? false) }.sorted(), id: \.self) { id in
                            HStack {
                                Text("原关联预算已失效").foregroundStyle(theme.expense)
                                Button("移除关联") { budgetIDs.remove(id) }
                            }
                        }
                        if !categoryID.isEmpty, !(options?.categories.contains { $0.id == categoryID } ?? false) {
                            HStack {
                                Text("原分类已失效").foregroundStyle(theme.expense)
                                Button("改为未分类") { categoryID = "" }
                            }
                        }
                        TextField("备注（选填）", text: $note).accessibilityIdentifier("recurring.note")
                        if postingMode == .automatic {
                            Text("首次到期日在过去时会补记。预算超支或关联信息失效时，保留为待处理账目。")
                                .font(theme.typography.caption).foregroundStyle(theme.secondaryText)
                        }
                        Button(editingRule == nil ? "保存周期支出" : "保存修改") { save() }
                            .buttonStyle(.borderedProminent)
                            .disabled(busy || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || Money(decimalString: amount)?.isPositive != true)
                            .accessibilityIdentifier("recurring.save")
                        if editingRule != nil {
                            Button("取消修改") { clearForm() }.disabled(busy)
                                .accessibilityIdentifier("recurring.cancelEdit")
                        }
                    }.padding(theme.spacing.sm)
                }
                if let message { Text(message).foregroundStyle(theme.secondaryText).accessibilityIdentifier("recurring.status") }
                if !pending.isEmpty {
                    GroupBox("待处理") {
                        VStack(spacing: theme.spacing.sm) {
                            ForEach(pending) { occurrence in
                                HStack {
                                    VStack(alignment: .leading) {
                                        Text(occurrence.ruleName)
                                        Text(occurrence.dueDate.iso8601).foregroundStyle(theme.secondaryText)
                                        if let failure = failures[occurrence.id] {
                                            Text(failure).foregroundStyle(theme.expense)
                                                .accessibilityIdentifier("recurring.failure.\(occurrence.id)")
                                        }
                                    }
                                    Spacer()
                                    Button("检查并记账") { onDraft(occurrence) }
                                        .accessibilityIdentifier("recurring.confirm.\(occurrence.id)")
                                }
                                Divider()
                            }
                        }.padding(theme.spacing.sm)
                    }.accessibilityIdentifier("recurring.pending")
                }
                GroupBox("已设置") {
                    VStack(spacing: theme.spacing.sm) {
                        if rules.isEmpty { Text("尚未设置周期支出").foregroundStyle(theme.secondaryText) }
                        ForEach(rules) { rule in
                            HStack {
                                VStack(alignment: .leading) {
                                    Text(rule.name).font(theme.typography.formLabel)
                                    Text("\(rule.cadence.title) · \(MoneyFormat.yuan(rule.amount)) · \(rule.postingMode.title)\(rule.enabled ? "" : " · 已暂停")")
                                        .foregroundStyle(theme.secondaryText)
                                }
                                Spacer()
                                Button("修改") { edit(rule) }.disabled(busy)
                                    .accessibilityIdentifier("recurring.edit.\(rule.id)")
                                Button(rule.enabled ? "暂停" : "启用") { toggle(rule) }.disabled(busy)
                                    .accessibilityIdentifier("recurring.toggle.\(rule.id)")
                                Button("移除", role: .destructive) { remove(rule.id) }.disabled(busy)
                                    .accessibilityLabel("移除\(rule.name)周期支出")
                            }
                            Divider()
                        }
                    }.padding(theme.spacing.sm)
                }
            }.padding(theme.layout.pagePadding)
        }
        .foregroundStyle(theme.primaryText).background(theme.background)
        .textFieldStyle(.roundedBorder).environment(\.timeZone, LedgerTimeZone.timeZone)
        .task { await load() }
        .onReceive(NotificationCenter.default.publisher(for: .abacusLedgerCommitted)) { _ in Task { await load() } }
        .accessibilityElement(children: .contain).accessibilityIdentifier("recurring.content")
    }

    @MainActor private func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        do {
            let processed = try await service.processDue(now: now())
            let loadedRules = try await service.rulesIncludingPaused()
            let loadedPending = try await service.pending()
            let loadedOptions = try await queries.quickEntryOptions()
            guard token == loadToken, !Task.isCancelled, generation == session.generation, !session.isLocked else { return }
            rules = loadedRules; pending = loadedPending; options = loadedOptions; failures = processed.failures
            if !processed.transactionIDs.isEmpty {
                NotificationCenter.default.post(name: .abacusLedgerCommitted, object: nil)
                onChanged()
            }
        } catch {
            guard generation == session.generation, !session.isLocked else { return }
            message = LedgerUserError(error).message
        }
    }

    @MainActor private func save() {
        guard let money = Money(decimalString: amount), money.isPositive,
              let date = try? LocalDate(date: startDate) else { return }
        let rule = RecurringTemplate(id: editingRule?.id ?? UUID().uuidString,
            name: name.trimmingCharacters(in: .whitespacesAndNewlines), amount: money,
            cadence: cadence, startDate: date, categoryID: categoryID.isEmpty ? nil : categoryID,
            categoryName: options?.categories.first { $0.id == categoryID }?.name,
            budgetIDs: budgetIDs.sorted(), note: note, enabled: editingRule?.enabled ?? true, postingMode: postingMode)
        busy = true
        let generation = session.generation
        Task {
            do {
                try await service.save(rule, now: now())
                guard generation == session.generation, !session.isLocked else { return }
                clearForm()
                await load(); onChanged(); message = "周期支出已保存"
            } catch {
                guard generation == session.generation, !session.isLocked else { return }
                message = LedgerUserError(error).message
            }
            busy = false
        }
    }

    @MainActor private func clearForm() {
        editingRule = nil; name = ""; amount = ""; note = ""; budgetIDs = []; categoryID = ""
        cadence = .monthly; postingMode = .automatic; startDate = now()
    }

    @MainActor private func edit(_ rule: RecurringTemplate) {
        editingRule = rule; name = rule.name; amount = rule.amount.decimalString
        cadence = rule.cadence; postingMode = rule.postingMode; startDate = rule.startDate.startOfDay
        categoryID = rule.categoryID ?? ""; budgetIDs = Set(rule.budgetIDs); note = rule.note; message = nil
    }

    @MainActor private func toggle(_ rule: RecurringTemplate) {
        busy = true
        let generation = session.generation
        Task {
            defer { if generation == session.generation { busy = false } }
            do {
                var updated = rule; updated.enabled.toggle()
                try await service.save(updated, now: now())
                guard generation == session.generation, !session.isLocked else { return }
                if editingRule?.id == rule.id { editingRule = updated }
                await load(); onChanged()
            } catch {
                guard generation == session.generation, !session.isLocked else { return }
                message = LedgerUserError(error).message
            }
        }
    }

    @MainActor private func remove(_ id: String) {
        busy = true
        let generation = session.generation
        Task {
            do {
                try await service.delete(ruleID: id)
                guard generation == session.generation, !session.isLocked else { return }
                if editingRule?.id == id { clearForm() }
                await load(); onChanged()
            }
            catch {
                if generation == session.generation, !session.isLocked { message = LedgerUserError(error).message }
            }
            busy = false
        }
    }
}
