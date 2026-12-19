import Foundation

/// Parsed launch options.
///
/// The fixture and window-size switches only take effect in DEBUG builds; a
/// release build ignores them and always opens the production ledger.
public struct AppLaunchOptions: Sendable, Equatable {
    public enum FixtureMode: String, Sendable, Equatable {
        case demo
        case empty
        case p5Direct
        case p5D
        case p5E
        case p6Security
        case p7Performance
        case p7StaleRecurring
    }

    public let useFixture: Bool
    public let fixtureMode: FixtureMode
    public let windowWidth: Double?
    public let windowHeight: Double?
    public let resetDefaults: Bool

    public init(
        useFixture: Bool,
        fixtureMode: FixtureMode,
        windowWidth: Double?,
        windowHeight: Double?,
        resetDefaults: Bool
    ) {
        self.useFixture = useFixture
        self.fixtureMode = fixtureMode
        self.windowWidth = windowWidth
        self.windowHeight = windowHeight
        self.resetDefaults = resetDefaults
    }

    public static func current(
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> AppLaunchOptions {
        #if !DEBUG
        return AppLaunchOptions(useFixture: false, fixtureMode: .demo, windowWidth: nil, windowHeight: nil, resetDefaults: false)
        #else
        let fixtureValue = environment["ABACUS_UI_FIXTURE"]
        let useFixture = fixtureValue != nil && fixtureValue != "0" && fixtureValue != "false"
        let mode = FixtureMode(rawValue: fixtureValue ?? "") ?? .demo

        var width: Double?
        var height: Double?
        if let size = environment["ABACUS_WINDOW_SIZE"] {
            let parts = size.lowercased().split(separator: "x")
            if parts.count == 2, let parsedWidth = Double(parts[0]), let parsedHeight = Double(parts[1]) {
                width = parsedWidth
                height = parsedHeight
            }
        }

        return AppLaunchOptions(
            useFixture: useFixture,
            fixtureMode: mode,
            windowWidth: width,
            windowHeight: height,
            resetDefaults: environment["ABACUS_RESET_DEFAULTS"] == "1"
        )
        #endif
    }
}
