import Observation
import SwiftUI
import AppKit

private struct ThemePaletteKey: EnvironmentKey {
    static let defaultValue: ThemePalette = ThemeRegistry.systemNative
}

extension EnvironmentValues {
    /// The active appearance tokens. Features read colors from here only.
    public var abacusTheme: ThemePalette {
        get { self[ThemePaletteKey.self] }
        set { self[ThemePaletteKey.self] = newValue }
    }
}

/// Remembers the user's chosen appearance (requirements §14.1).
@MainActor
@Observable
public final class ThemeStore {
    public static let storageKey = "abacus.theme"

    public private(set) var theme: ThemeID
    private let defaults: UserDefaults
    private let onSelection: @MainActor (ThemeID) -> Void

    public init(defaults: UserDefaults = .standard, onSelection: @escaping @MainActor (ThemeID) -> Void = { _ in }) {
        self.defaults = defaults
        self.onSelection = onSelection
        let stored = defaults.string(forKey: Self.storageKey)
        self.theme = stored.flatMap(ThemeID.init(rawValue:)) ?? .systemNative
    }

    public var palette: ThemePalette { ThemeRegistry.palette(for: theme) }

    public func select(_ id: ThemeID) {
        theme = id
        defaults.set(id.rawValue, forKey: Self.storageKey)
        onSelection(id)
    }
}

/// Explicitly clear the AppKit window override when returning to systemNative.
/// On macOS 15 a hosting controller can retain its previous fixed appearance
/// after preferredColorScheme becomes nil, while native controls follow macOS.
public struct ThemeWindowAppearance: NSViewRepresentable {
    public let scheme: ColorScheme?
    private let systemChanged: @MainActor (ColorScheme) -> Void
    public init(scheme: ColorScheme?, systemChanged: @escaping @MainActor (ColorScheme) -> Void = { _ in }) {
        self.scheme = scheme; self.systemChanged = systemChanged
    }
    @MainActor public static var currentSystemScheme: ColorScheme {
        NSApp.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? .dark : .light
    }
    public func makeNSView(context: Context) -> NSView { AppearanceView() }
    public func updateNSView(_ view: NSView, context: Context) {
        guard let view = view as? AppearanceView else { return }
        view.scheme = scheme; view.systemChanged = systemChanged; view.apply()
    }
    private final class AppearanceView: NSView {
        var scheme: ColorScheme?
        var systemChanged: @MainActor (ColorScheme) -> Void = { _ in }
        override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); apply() }
        override func viewDidChangeEffectiveAppearance() { super.viewDidChangeEffectiveAppearance(); publishSystemScheme() }
        private func publishSystemScheme() {
            let value = ThemeWindowAppearance.currentSystemScheme
            DispatchQueue.main.async { [weak self] in self?.systemChanged(value) }
        }
        func apply() {
            guard let window else { return }
            let appearance = scheme.map { NSAppearance(named: $0 == .dark ? .darkAqua : .aqua) } ?? nil
            if window.appearance?.name != appearance?.name { window.appearance = appearance }
            publishSystemScheme()
        }
    }
}

/// SwiftUI on macOS 15 can retain the last fixed colorScheme even after its
/// preference becomes nil. Resolve the system scheme independently of that
/// window, while keeping native AppKit controls free of a fixed override.
private struct ThemeAppearanceModifier: ViewModifier {
    let scheme: ColorScheme?
    @State private var systemScheme = ThemeWindowAppearance.currentSystemScheme
    func body(content: Content) -> some View {
        content
            .environment(\.colorScheme, scheme ?? systemScheme)
            .preferredColorScheme(scheme)
            .background(ThemeWindowAppearance(scheme: scheme) { value in
                if systemScheme != value { systemScheme = value }
            })
    }
}

extension View {
    public func abacusAppearance(scheme: ColorScheme?) -> some View {
        modifier(ThemeAppearanceModifier(scheme: scheme))
    }
}
