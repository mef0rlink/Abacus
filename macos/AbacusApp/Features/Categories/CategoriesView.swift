import AbacusCore
import SwiftUI

/// Categories screen: the ten presets plus user-defined categories, with add,
/// rename and soft delete. History keeps its frozen snapshot.
public struct CategoriesView: View {
    @Environment(\.abacusTheme) private var theme
    @Bindable var model: CategoriesViewModel
    @State private var renameTarget: CategoryRow?
    @State private var renameText = ""

    public init(model: CategoriesViewModel) {
        self.model = model
    }

    public var body: some View {
        Group {
            switch model.state {
            case .locked:
                EmptyStateView(title: "账本已锁定", message: "解锁后可查看分类", systemImage: "lock.fill")
            case .loading:
                LoadingStateView()
            case .error(let error):
                ErrorStateView(error: error) { Task { await model.load() } }
            case .empty, .content:
                content
            }
        }
        .task { await model.load() }
        .sheet(item: $renameTarget) { category in
            renameSheet(category)
        }
    }

    private var content: some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: theme.layout.cardSpacing) {
                addCard
                if let categories = model.state.content {
                    AbacusCard(padding: 0) {
                        VStack(spacing: 0) {
                            ForEach(categories) { category in
                                row(category)
                                if category.id != categories.last?.id {
                                    Divider().overlay(theme.divider)
                                }
                            }
                        }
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
        .accessibilityIdentifier("categories.content")
    }

    private var addCard: some View {
        SectionCard("新增分类") {
            HStack(spacing: theme.spacing.sm) {
                TextField("分类名称", text: $model.newCategoryName)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("categories.newName")
                Button("添加") { Task { await model.addCategory() } }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(model.isSaving)
                    .accessibilityIdentifier("categories.add")
            }
        }
    }

    private func row(_ category: CategoryRow) -> some View {
        HStack(spacing: theme.spacing.sm) {
            Image(systemName: category.icon ?? "tag")
                .font(.system(size: 13))
                .foregroundStyle(theme.accent)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: theme.spacing.xxs) {
                Text(category.name)
                    .font(theme.typography.body)
                    .foregroundStyle(theme.primaryText)
                Text("\(category.transactionCount) 笔历史账目")
                    .font(theme.typography.caption)
                    .foregroundStyle(theme.secondaryText)
            }
            Spacer(minLength: theme.spacing.sm)
            Button("改名") {
                renameText = category.name
                renameTarget = category
            }
            .controlSize(.large)
            .accessibilityIdentifier("categories.rename.\(category.id)")
            Button("删除", role: .destructive) {
                Task { await model.delete(categoryID: category.id) }
            }
            .controlSize(.large)
            .accessibilityIdentifier("categories.delete.\(category.id)")
        }
        .padding(theme.layout.cardPadding)
        // Keep the row anchor on the row itself; without `.contain` the row
        // identifier is pushed down and overwrites `categories.rename.<id>` /
        // `categories.delete.<id>` (same fix as QuickEntryView).
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("categories.row.\(category.id)")
    }

    private func renameSheet(_ category: CategoryRow) -> some View {
        VStack(alignment: .leading, spacing: theme.spacing.md) {
            Text("重命名分类")
                .font(theme.typography.sectionTitle)
                .foregroundStyle(theme.primaryText)
            TextField("分类名称", text: $renameText)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("categories.renameField")
            Text("历史账目会保留旧名称快照。")
                .font(theme.typography.caption)
                .foregroundStyle(theme.secondaryText)
            HStack {
                Spacer()
                Button("取消") { renameTarget = nil }
                    .keyboardShortcut(.cancelAction)
                Button("保存") {
                    let newName = renameText
                    let id = category.id
                    Task {
                        await model.rename(categoryID: id, to: newName)
                        if model.errorMessage == nil {
                            renameTarget = nil
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .accessibilityIdentifier("categories.renameSave")
            }
            .controlSize(.large)
        }
        .padding(theme.layout.pagePadding)
        .frame(minWidth: 340)
        .background(theme.background)
    }
}
