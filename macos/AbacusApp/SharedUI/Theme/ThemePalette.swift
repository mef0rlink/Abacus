import AppKit
import SwiftUI

/// The semantic color + token set for one appearance.
///
/// Features read colors exclusively from here (architecture §14); a theme change
/// only swaps this value, never the page structure.
public struct ThemePalette: Sendable {
    public let id: ThemeID
    public let isDark: Bool

    // Surfaces
    public let background: Color
    public let surface: Color
    public let elevatedSurface: Color
    public let sidebarBackground: Color
    public let sidebarSelection: Color

    // Text
    public let primaryText: Color
    public let secondaryText: Color
    public let tertiaryText: Color

    // Semantic
    public let accent: Color
    public let income: Color
    public let expense: Color
    public let warning: Color
    public let divider: Color
    public let focusRing: Color
    public let chartSeries: [Color]

    // Shared tokens (identical across themes)
    public let layout: LayoutMetrics
    public let spacing: SpacingTokens
    public let radius: RadiusTokens
    public let typography: TypographyTokens
    public let shadow: ShadowTokens
    public let accessibility: AccessibilityPolicy

    /// The window appearance this theme should present.
    ///
    /// `nil` keeps the system appearance, so ``ThemeID/systemNative`` still
    /// follows the user's light/dark setting. The two fixed themes pin the
    /// appearance their palette is built for; without this, native sidebar
    /// controls resolve their label color from the *system* appearance and
    /// become unreadable on `darkData`'s dark-blue sidebar.
    public var preferredColorScheme: ColorScheme? {
        switch id {
        case .systemNative: return nil
        case .warmLedger: return .light
        case .darkData: return .dark
        }
    }

    public init(
        id: ThemeID,
        isDark: Bool,
        background: Color,
        surface: Color,
        elevatedSurface: Color,
        sidebarBackground: Color,
        sidebarSelection: Color,
        primaryText: Color,
        secondaryText: Color,
        tertiaryText: Color,
        accent: Color,
        income: Color,
        expense: Color,
        warning: Color,
        divider: Color,
        focusRing: Color,
        chartSeries: [Color],
        layout: LayoutMetrics = .standard,
        spacing: SpacingTokens = .standard,
        radius: RadiusTokens = .standard,
        typography: TypographyTokens = .standard,
        shadow: ShadowTokens = .standard,
        accessibility: AccessibilityPolicy = .standard
    ) {
        self.id = id
        self.isDark = isDark
        self.background = background
        self.surface = surface
        self.elevatedSurface = elevatedSurface
        self.sidebarBackground = sidebarBackground
        self.sidebarSelection = sidebarSelection
        self.primaryText = primaryText
        self.secondaryText = secondaryText
        self.tertiaryText = tertiaryText
        self.accent = accent
        self.income = income
        self.expense = expense
        self.warning = warning
        self.divider = divider
        self.focusRing = focusRing
        self.chartSeries = chartSeries
        self.layout = layout
        self.spacing = spacing
        self.radius = radius
        self.typography = typography
        self.shadow = shadow
        self.accessibility = accessibility
    }
}

/// Builds the three palettes. Only colors differ between them.
public enum ThemeRegistry {
    public static func palette(for id: ThemeID) -> ThemePalette {
        switch id {
        case .systemNative: return systemNative
        case .warmLedger: return warmLedger
        case .darkData: return darkData
        }
    }

    /// macOS-native neutral appearance that follows the system light/dark mode.
    public static let systemNative = ThemePalette(
        id: .systemNative,
        isDark: false,
        background: Color(nsColor: .windowBackgroundColor),
        surface: Color(nsColor: .controlBackgroundColor),
        elevatedSurface: Color(nsColor: .textBackgroundColor),
        sidebarBackground: Color(nsColor: .underPageBackgroundColor),
        sidebarSelection: Color(nsColor: .selectedContentBackgroundColor).opacity(0.22),
        primaryText: Color(nsColor: .labelColor),
        secondaryText: Color(nsColor: .secondaryLabelColor),
        tertiaryText: Color(nsColor: .tertiaryLabelColor),
        accent: Color(red: 0.204, green: 0.471, blue: 0.965),
        income: Color(red: 0.184, green: 0.549, blue: 0.353),
        expense: Color(red: 0.820, green: 0.318, blue: 0.318),
        warning: Color(red: 0.949, green: 0.639, blue: 0.227),
        divider: Color(nsColor: .separatorColor),
        focusRing: Color(red: 0.204, green: 0.471, blue: 0.965),
        chartSeries: [Color(red: 0.204, green: 0.471, blue: 0.965), Color(red: 0.510, green: 0.675, blue: 1.0)]
    )

    /// Warm ledger: cream background with muted green accents.
    public static let warmLedger = ThemePalette(
        id: .warmLedger,
        isDark: false,
        background: Color(red: 0.969, green: 0.945, blue: 0.902),
        surface: Color(red: 1.0, green: 0.980, blue: 0.945),
        elevatedSurface: Color(red: 1.0, green: 0.992, blue: 0.973),
        sidebarBackground: Color(red: 0.910, green: 0.875, blue: 0.808),
        sidebarSelection: Color(red: 0.824, green: 0.882, blue: 0.827),
        primaryText: Color(red: 0.173, green: 0.200, blue: 0.173),
        secondaryText: Color(red: 0.369, green: 0.396, blue: 0.357),
        tertiaryText: Color(red: 0.478, green: 0.494, blue: 0.467),
        accent: Color(red: 0.302, green: 0.475, blue: 0.345),
        income: Color(red: 0.302, green: 0.475, blue: 0.345),
        expense: Color(red: 0.706, green: 0.341, blue: 0.310),
        warning: Color(red: 0.788, green: 0.541, blue: 0.180),
        divider: Color(red: 0.878, green: 0.851, blue: 0.796),
        focusRing: Color(red: 0.302, green: 0.475, blue: 0.345),
        chartSeries: [Color(red: 0.435, green: 0.616, blue: 0.475), Color(red: 0.302, green: 0.475, blue: 0.345)]
    )

    /// Fixed dark, high-contrast data panel.
    public static let darkData = ThemePalette(
        id: .darkData,
        isDark: true,
        background: Color(red: 0.067, green: 0.094, blue: 0.153),
        surface: Color(red: 0.114, green: 0.165, blue: 0.239),
        elevatedSurface: Color(red: 0.141, green: 0.200, blue: 0.286),
        sidebarBackground: Color(red: 0.090, green: 0.133, blue: 0.208),
        sidebarSelection: Color(red: 0.145, green: 0.263, blue: 0.247),
        primaryText: Color(red: 0.933, green: 0.957, blue: 0.973),
        secondaryText: Color(red: 0.678, green: 0.710, blue: 0.761),
        tertiaryText: Color(red: 0.612, green: 0.675, blue: 0.749),
        accent: Color(red: 0.259, green: 0.780, blue: 0.627),
        income: Color(red: 0.259, green: 0.780, blue: 0.627),
        expense: Color(red: 0.973, green: 0.443, blue: 0.443),
        warning: Color(red: 0.984, green: 0.749, blue: 0.141),
        divider: Color(red: 0.204, green: 0.255, blue: 0.341),
        focusRing: Color(red: 0.259, green: 0.780, blue: 0.627),
        chartSeries: [Color(red: 0.259, green: 0.780, blue: 0.627), Color(red: 0.302, green: 0.898, blue: 0.729)]
    )
}
