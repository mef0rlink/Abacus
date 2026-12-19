import AbacusCore
import Foundation
import Observation

/// Overview screen model.
///
/// It only ever publishes a committed ``OverviewSnapshot``; it never mutates a
/// balance locally and it drops any async result whose session generation is no
/// longer current, so a lock cannot leak a late query (architecture §14).
@MainActor
@Observable
public final class OverviewViewModel {
    public private(set) var state: ViewState<OverviewSnapshot> = .loading

    private let queries: any LedgerQuerying
    private let session: LedgerSession
    private let now: @MainActor () -> Date
    private var loadToken = 0

    public init(
        queries: any LedgerQuerying,
        session: LedgerSession,
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.queries = queries
        self.session = session
        self.now = now
    }

    /// Hour of the resolved clock, used for the greeting so the fixture is stable.
    public var greetingHour: Int {
        LedgerTimeZone.calendar.component(.hour, from: now())
    }

    /// Today in the ledger calendar, available even before the first snapshot.
    public var today: LocalDate {
        (try? LocalDate(date: now())) ?? LocalDate(year: 2000, month: 1, day: 1)!
    }

    public func load() async {
        loadToken += 1
        let token = loadToken
        let generation = session.generation
        if state.content == nil {
            state = .loading
        }
        await refresh(token: token, generation: generation)
    }

    private func refresh(token: Int, generation: Int) async {
        do {
            let snapshot = try await queries.overview()
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            state = snapshot.isEmpty ? .empty : .content(snapshot)
        } catch {
            guard token == loadToken, generation == session.generation, !session.isLocked else { return }
            if let coordinatorError = error as? LedgerCoordinatorError, coordinatorError == .databaseLocked {
                state = .locked
            } else {
                state = .error(LedgerUserError(error))
            }
        }
    }

    /// Drops any in-flight result and shows the locked state.
    public func resetForLock() {
        loadToken += 1
        state = .locked
    }
}
