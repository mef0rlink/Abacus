import AbacusCore
import Foundation
import Observation

/// Category screen model: preset categories, add, rename and soft delete. History
/// keeps the frozen snapshot by construction (architecture §6).
@MainActor
@Observable
public final class CategoriesViewModel {
    public private(set) var state: ViewState<[CategoryRow]> = .loading
    public private(set) var isSaving = false
    public private(set) var errorMessage: String?

    public var newCategoryName = ""

    private let queries: any LedgerQuerying
    private let writer: any LedgerWriting
    private let session: LedgerSession
    private let now: @MainActor () -> Date
    private var loadToken = 0

    public init(
        queries: any LedgerQuerying,
        writer: any LedgerWriting,
        session: LedgerSession,
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.queries = queries
        self.writer = writer
        self.session = session
        self.now = now
    }

    public func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        if state.content == nil {
            state = .loading
        }
        do {
            let rows = try await queries.categoryRows().filter { !$0.isDeleted }
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            state = rows.isEmpty ? .empty : .content(rows)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    public func addCategory() async {
        guard !isSaving else { return }
        errorMessage = nil
        let name = newCategoryName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else {
            errorMessage = "请输入分类名称"
            return
        }
        let command = LedgerCommand.createCategory(
            CreateCategoryCommand(
                id: "cat-\(UUID().uuidString)",
                name: name,
                icon: "tag",
                occurredAt: now(),
                recordedAt: now()
            )
        )
        if await run(command) {
            newCategoryName = ""
        }
    }

    public func rename(categoryID: String, to newName: String) async {
        guard !isSaving else { return }
        errorMessage = nil
        let name = newName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else {
            errorMessage = "分类名称不能为空"
            return
        }
        let command = LedgerCommand.renameCategory(
            RenameCategoryCommand(
                id: "rename-\(UUID().uuidString)",
                categoryID: categoryID,
                newName: name,
                occurredAt: now(),
                recordedAt: now()
            )
        )
        _ = await run(command)
    }

    public func delete(categoryID: String) async {
        guard !isSaving else { return }
        errorMessage = nil
        let command = LedgerCommand.deleteCategory(
            DeleteCategoryCommand(
                id: "delete-\(UUID().uuidString)",
                categoryID: categoryID,
                occurredAt: now(),
                recordedAt: now()
            )
        )
        _ = await run(command)
    }

    public func resetForLock() {
        loadToken += 1
        errorMessage = nil
        isSaving = false
        state = .locked
    }

    // MARK: - Internals

    @discardableResult
    private func run(_ command: LedgerCommand) async -> Bool {
        // Capture the unlocked-session generation before the first await so a lock
        // that lands mid-write drops the late continuation instead of repainting
        // locked state or clearing the form with an old session's result.
        let generation = session.generation
        isSaving = true
        defer { if generation == session.generation { isSaving = false } }
        do {
            let plan = try await writer.prepare(command: command, idempotencyKey: command.commandID)
            guard generation == session.generation, !session.isLocked else { return false }
            _ = try await writer.commit(plan, confirmation: .notConfirmed)
            guard generation == session.generation, !session.isLocked else { return false }
            await load()
            return true
        } catch {
            guard generation == session.generation else { return false }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                resetForLock()
            } else {
                errorMessage = LedgerUserError(error).message
            }
            return false
        }
    }
}
