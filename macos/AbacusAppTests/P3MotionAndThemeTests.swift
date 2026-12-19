import Foundation
import AppKit
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusUI
#endif
import AbacusCore

/// P3 motion + theme determinism tests. They never read or change the real macOS
/// Reduce Motion setting.
@Suite("P3 动效与主题 token")
struct P3MotionAndThemeTests {
    @Test("默认动效：切页 220ms、中间态 120ms、位移 12pt、更新 180ms")
    func defaultMotionTokens() {
        let policy = MotionPolicy.standard
        #expect(policy.pageDuration == MotionTokens.pageDuration)
        #expect(policy.pageDuration == 0.220)
        #expect(policy.intermediateDuration == 0.120)
        #expect(policy.horizontalOffset == 12)
        #expect(policy.updateDuration == 0.180)
        #expect(!policy.usesSpring)
        #expect(policy.allowsTranslation)
    }

    @Test("Reduce Motion 下无位移、无弹簧，淡入不超过 120ms")
    func reduceMotionPolicy() {
        let policy = MotionPolicy(reduceMotion: true)
        #expect(policy.horizontalOffset == 0)
        #expect(!policy.usesSpring)
        #expect(!policy.allowsTranslation)
        #expect(policy.pageDuration <= 0.120)
        #expect(policy.updateDuration <= 0.120)
        #expect(policy.intermediateDuration <= 0.120)
    }

    @Test("测试可确定性关闭动画")
    func disabledAnimation() {
        let policy = MotionPolicy(reduceMotion: true, animationsDisabled: true)
        #expect(policy.pageDuration == 0)
        #expect(policy.updateDuration == 0)
        #expect(policy.pageAnimation == nil)
        #expect(policy.updateAnimation == nil)
    }

    @Test("三主题只换颜色，共享布局/间距/圆角/无障碍 token")
    func themesShareLayoutTokens() {
        #expect(ThemeID.allCases.count == 3)
        let reference = ThemeRegistry.palette(for: .systemNative)
        for id in ThemeID.allCases {
            let palette = ThemeRegistry.palette(for: id)
            #expect(palette.layout == LayoutMetrics.standard)
            #expect(palette.spacing == SpacingTokens.standard)
            #expect(palette.radius == RadiusTokens.standard)
            #expect(palette.shadow == ShadowTokens.standard)
            #expect(palette.accessibility == AccessibilityPolicy.standard)
            #expect(palette.layout == reference.layout)
            #expect(palette.spacing == reference.spacing)
            #expect(palette.radius == reference.radius)
        }
        let dark = ThemeRegistry.palette(for: .darkData)
        #expect(String(describing: dark.background) != String(describing: reference.background))
        #expect(String(describing: dark.primaryText) != String(describing: reference.primaryText))
    }

    @Test("金额显示为整数分格式化，带千分位且无浮点")
    func moneyFormatting() {
        #expect(MoneyFormat.yuan(Money(cents: 326_000)) == "¥3,260.00")
        #expect(MoneyFormat.yuan(Money(cents: -3_000)) == "-¥30.00")
        #expect(MoneyFormat.yuan(Money(cents: 0)) == "¥0.00")
        #expect(MoneyFormat.ledger(.expense, amount: Money(cents: 3_800)) == "-¥38.00")
        #expect(MoneyFormat.ledger(.income, amount: Money(cents: 1_000_000)) == "+¥10,000.00")
        #expect(MoneyFormat.ledger(.refund, amount: Money(cents: 1_000)) == "+¥10.00")
    }

    @Test("zh-Hans 日期标题使用固定账本日历")
    func dateFormatting() {
        let date = P3.date(2026, 9, 22)
        #expect(DateFormat.fullChinese(date) == "2026 年 9 月 22 日 · 星期二")
        #expect(DateFormat.weekdayName(date) == "二")
        #expect(DateFormat.slashDate(date) == "2026/9/22")
    }
}

@Suite("主题关联应用图标", .serialized)
@MainActor
struct ApplicationIconTests {
    @Test("三个主题有同一轮廓、透明外缘和不同配色")
    func themeArtwork() throws {
        var images = Set<Data>()
        for theme in ThemeID.allCases {
            let bitmap = try #require(ApplicationIcon.bitmap(for: theme, systemAppearance: NSAppearance(named: .aqua)))
            #expect(bitmap.pixelsWide == 1024 && bitmap.pixelsHigh == 1024)
            #expect(bitmap.hasAlpha)
            for point in [(0, 0), (70, 70), (1023, 1023)] {
                #expect(try #require(bitmap.colorAt(x: point.0, y: point.1)).alphaComponent == 0)
            }
            for point in [(512, 512), (512, 200), (850, 512)] {
                #expect(try #require(bitmap.colorAt(x: point.0, y: point.1)).alphaComponent > 0.99)
            }
            images.insert(try #require(bitmap.representation(using: .png, properties: [:])))
        }
        #expect(images.count == 3)
    }

    @Test("原生图标跟随系统明暗，固定主题不受系统明暗影响")
    func systemAppearance() throws {
        func png(_ theme: ThemeID, _ name: NSAppearance.Name) throws -> Data {
            let bitmap = try #require(ApplicationIcon.bitmap(for: theme, systemAppearance: NSAppearance(named: name)))
            return try #require(bitmap.representation(using: .png, properties: [:]))
        }
        #expect(try png(.systemNative, .aqua) != png(.systemNative, .darkAqua))
        #expect(try png(.warmLedger, .aqua) == png(.warmLedger, .darkAqua))
        #expect(try png(.darkData, .aqua) == png(.darkData, .darkAqua))
    }

    @Test("主题切换通知使用实际选择，并保留重启后的选择")
    func selectionNotificationAndPersistence() throws {
        let suite = "abacus.icon-tests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        var received: [ThemeID] = []
        let store = ThemeStore(defaults: defaults, onSelection: { received.append($0) })
        for theme in [ThemeID.warmLedger, .darkData, .systemNative, .warmLedger] {
            store.select(theme)
            #expect(store.theme == theme)
            #expect(received.last == theme)
            #expect(defaults.string(forKey: ThemeStore.storageKey) == theme.rawValue)
        }
        #expect(received == [.warmLedger, .darkData, .systemNative, .warmLedger])
        let restored = ThemeStore(defaults: defaults)
        #expect(restored.theme == .warmLedger)
        #expect(ApplicationIcon.image(for: restored.theme) != nil)
    }

    @Test("支持所有标准 icns 位图尺寸，拒绝异常尺寸")
    func iconSizes() throws {
        for size in [16, 32, 64, 128, 256, 512, 1024] {
            let bitmap = try #require(ApplicationIcon.bitmap(for: .systemNative, pixelSize: size))
            #expect(bitmap.pixelsWide == size && bitmap.pixelsHigh == size)
        }
        #expect(ApplicationIcon.bitmap(for: .systemNative, pixelSize: 15) == nil)
        #expect(ApplicationIcon.bitmap(for: .systemNative, pixelSize: 2048) == nil)
    }

    #if canImport(Abacus)
    @Test("原生应用实际接收三主题 Dock 图标")
    func applicationReceivesThemeIcons() throws {
        let app = try #require(NSApp)
        let previous = app.applicationIconImage
        defer { app.applicationIconImage = previous }
        let suite = "abacus.icon-native-tests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = ThemeStore(defaults: defaults, onSelection: ApplicationIcon.apply)
        var images = Set<Data>()
        for theme in ThemeID.allCases {
            store.select(theme)
            let image = try #require(app.applicationIconImage)
            images.insert(try #require(image.tiffRepresentation))
            #expect(image.size == NSSize(width: 512, height: 512))
        }
        #expect(images.count == 3)
    }
    #endif
}
