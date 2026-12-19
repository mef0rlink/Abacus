import SwiftUI

/// Spacing scale shared by every feature (architecture §14).
public struct SpacingTokens: Sendable, Equatable {
    public let xxs: CGFloat
    public let xs: CGFloat
    public let sm: CGFloat
    public let md: CGFloat
    public let lg: CGFloat
    public let xl: CGFloat
    public let xxl: CGFloat

    public static let standard = SpacingTokens(
        xxs: 2, xs: 4, sm: 8, md: 12, lg: 16, xl: 24, xxl: 32
    )
}

/// Corner-radius scale.
public struct RadiusTokens: Sendable, Equatable {
    public let sm: CGFloat
    public let md: CGFloat
    public let lg: CGFloat
    public let pill: CGFloat

    public static let standard = RadiusTokens(sm: 8, md: 12, lg: 16, pill: 999)
}

/// Momentum/typography-independent layout metrics.
///
/// The three themes share these values; only the ``ThemePalette`` changes.
public struct LayoutMetrics: Sendable, Equatable {
    public let sidebarMinWidth: CGFloat
    public let sidebarIdealWidth: CGFloat
    public let contentMaxWidth: CGFloat
    public let pagePadding: CGFloat
    public let cardPadding: CGFloat
    public let cardSpacing: CGFloat
    public let statCardMinWidth: CGFloat
    public let chartHeight: CGFloat
    public let progressBarHeight: CGFloat
    public let rowMinHeight: CGFloat

    public static let standard = LayoutMetrics(
        sidebarMinWidth: 200,
        sidebarIdealWidth: 230,
        contentMaxWidth: 900,
        pagePadding: 24,
        cardPadding: 16,
        cardSpacing: 16,
        statCardMinWidth: 160,
        chartHeight: 160,
        progressBarHeight: 8,
        rowMinHeight: 32
    )
}

/// Font roles. A single shared instance keeps every theme on the same type
/// scale (主题不改布局).
public struct TypographyTokens: Sendable {
    public let pageTitle: Font
    public let pageSubtitle: Font
    public let sectionTitle: Font
    public let cardTitle: Font
    public let body: Font
    public let caption: Font
    public let amountLarge: Font
    public let amountMedium: Font
    public let formLabel: Font
    public let formField: Font

    public static let standard = TypographyTokens(
        pageTitle: .system(size: 28, weight: .bold),
        pageSubtitle: .system(size: 13),
        sectionTitle: .system(size: 16, weight: .semibold),
        cardTitle: .system(size: 14, weight: .semibold),
        body: .system(size: 14),
        caption: .system(size: 12),
        amountLarge: .system(size: 30, weight: .bold, design: .rounded),
        amountMedium: .system(size: 20, weight: .semibold, design: .rounded),
        formLabel: .system(size: 12),
        formField: .system(size: 14)
    )
}

/// Shadow roles kept subtle and theme-neutral.
public struct ShadowTokens: Sendable, Equatable {
    public let radius: CGFloat
    public let y: CGFloat
    public let opacity: Double

    public static let standard = ShadowTokens(radius: 12, y: 4, opacity: 0.08)
}

/// Accessibility constants applied uniformly across themes.
public struct AccessibilityPolicy: Sendable, Equatable {
    public let minimumHitTarget: CGFloat
    public let supportsKeyboardNavigation: Bool
    public let supportsVoiceOver: Bool
    public let honoursReduceMotion: Bool

    public static let standard = AccessibilityPolicy(
        minimumHitTarget: 32,
        supportsKeyboardNavigation: true,
        supportsVoiceOver: true,
        honoursReduceMotion: true
    )
}
