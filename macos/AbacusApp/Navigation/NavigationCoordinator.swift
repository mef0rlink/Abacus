import Observation

/// Pure UI routing. It never touches the ledger and never blocks input: every
/// selection simply replaces the current route, so a rapid sequence always ends
/// on the last route the user chose (architecture §14).
@MainActor
@Observable
public final class NavigationCoordinator {
    public private(set) var route: AppRoute
    /// Monotonic count of accepted route changes, used by tests to prove that
    /// rapid switching does not lose the final selection.
    public private(set) var transitionCount = 0

    public init(route: AppRoute = .overview) {
        self.route = route
    }

    public func select(_ route: AppRoute) {
        guard route != self.route else { return }
        self.route = route
        transitionCount += 1
    }
}
