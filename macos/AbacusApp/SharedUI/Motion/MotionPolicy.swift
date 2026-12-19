import SwiftUI

/// Central motion constants (architecture §13/§14).
///
/// Defaults: page switch 220 ms, intermediate state 120 ms, horizontal offset
/// 12 pt, list/card/value update 180 ms. No page copies these numbers.
public enum MotionTokens {
    public static let pageDuration: TimeInterval = 0.220
    public static let intermediateDuration: TimeInterval = 0.120
    public static let horizontalOffset: CGFloat = 12
    public static let updateDuration: TimeInterval = 0.180
    /// Reduce Motion keeps a fade, but no more than 120 ms.
    public static let reducedFadeDuration: TimeInterval = 0.120
}

/// The resolved motion behavior for the current environment.
///
/// It is value-scoped: views attach `pageAnimation`/`updateAnimation` to a single
/// changed value, so a new navigation can interrupt the old one and input is
/// never locked.
public struct MotionPolicy: Equatable, Sendable {
    /// macOS "Reduce Motion" is on (or overridden for tests).
    public let reduceMotion: Bool
    /// Deterministic test hook: all animations are off.
    public let animationsDisabled: Bool

    public init(reduceMotion: Bool, animationsDisabled: Bool = false) {
        self.reduceMotion = reduceMotion
        self.animationsDisabled = animationsDisabled
    }

    public static let standard = MotionPolicy(reduceMotion: false)

    /// Resolves the effective policy from the system setting plus DEBUG-only
    /// launch overrides (`ABACUS_REDUCE_MOTION`, `ABACUS_DISABLE_ANIMATION`).
    ///
    /// Tests never touch the real system setting (architecture §14).
    public static func resolved(systemReduceMotion: Bool) -> MotionPolicy {
        #if DEBUG
        let environment = ProcessInfo.processInfo.environment
        if environment["ABACUS_DISABLE_ANIMATION"] == "1" {
            return MotionPolicy(reduceMotion: true, animationsDisabled: true)
        }
        if environment["ABACUS_REDUCE_MOTION"] == "1" {
            return MotionPolicy(reduceMotion: true)
        }
        #endif
        return MotionPolicy(reduceMotion: systemReduceMotion)
    }

    public var pageDuration: TimeInterval {
        if animationsDisabled { return 0 }
        return reduceMotion ? MotionTokens.reducedFadeDuration : MotionTokens.pageDuration
    }

    public var intermediateDuration: TimeInterval {
        if animationsDisabled { return 0 }
        return reduceMotion ? MotionTokens.reducedFadeDuration : MotionTokens.intermediateDuration
    }

    public var updateDuration: TimeInterval {
        if animationsDisabled { return 0 }
        return reduceMotion ? MotionTokens.reducedFadeDuration : MotionTokens.updateDuration
    }

    /// Horizontal content offset used for a page transition (0 under Reduce Motion).
    public var horizontalOffset: CGFloat {
        (reduceMotion || animationsDisabled) ? 0 : MotionTokens.horizontalOffset
    }

    /// This build never uses springs; reduce motion only removes motion.
    public var usesSpring: Bool { false }

    public var allowsTranslation: Bool { !reduceMotion && !animationsDisabled }

    public var pageAnimation: Animation? {
        guard !animationsDisabled else { return nil }
        return .easeOut(duration: pageDuration)
    }

    public var updateAnimation: Animation? {
        guard !animationsDisabled else { return nil }
        return .easeOut(duration: updateDuration)
    }
}

private struct MotionPolicyKey: EnvironmentKey {
    static let defaultValue: MotionPolicy = .standard
}

extension EnvironmentValues {
    /// The active motion policy. Views must use this rather than hard-coded times.
    public var abacusMotion: MotionPolicy {
        get { self[MotionPolicyKey.self] }
        set { self[MotionPolicyKey.self] = newValue }
    }
}
