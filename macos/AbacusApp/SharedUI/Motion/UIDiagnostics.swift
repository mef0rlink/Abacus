import Foundation
import os

extension Notification.Name {
    public static let abacusLedgerCommitted = Notification.Name("com.abacus.ledgerCommitted")
}

/// Fixed UI metadata only. Never log amounts, account names, notes, or keys.
enum UIDiagnostics {
    static let logger = Logger(subsystem: "com.abacus.app", category: "UI")
    static let signposter = OSSignposter(subsystem: "com.abacus.app", category: "UI")

    static func begin(route: AppRoute, transition: Int, policy: MotionPolicy) -> OSSignpostIntervalState {
        logger.debug("route=\(route.rawValue, privacy: .public) transition=\(transition, privacy: .public) reduced=\(policy.reduceMotion, privacy: .public)")
        return signposter.beginInterval("Navigation", "route=\(route.rawValue, privacy: .public) transition=\(transition, privacy: .public)")
    }

    static func end(_ state: OSSignpostIntervalState, cancelled: Bool) {
        signposter.endInterval("Navigation", state, "cancelled=\(cancelled, privacy: .public)")
    }

    static func chart(points: Int) { signposter.emitEvent("ChartData", "points=\(points, privacy: .public)") }
}
