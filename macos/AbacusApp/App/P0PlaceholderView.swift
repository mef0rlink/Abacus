import AbacusCore
import SwiftUI

/// P0 placeholder that surfaces the frozen deterministic fixture dimensions.
///
/// It is intentionally not a product page: P3 owns the first real vertical slice.
struct P0PlaceholderView: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Abacus")
                .font(.largeTitle.bold())
            Text("P0 工程骨架与技术可行性 — 尚未实现业务页面")
                .foregroundStyle(.secondary)
            Divider()
            Text("账本时区：\(FixtureContract.timeZoneIdentifier)")
            Text("界面语言：\(FixtureContract.localeIdentifier)")
            Text("货币：\(FixtureContract.currencyCode)")
            Text("固定时钟：\(FixtureContract.fixedClockISO8601)")
            Text("基准窗口：\(FixtureContract.windowSizes.map { "\($0.width)×\($0.height)" }.joined(separator: " / "))")
        }
        .padding(24)
        .frame(minWidth: 420, minHeight: 260, alignment: .topLeading)
    }
}
