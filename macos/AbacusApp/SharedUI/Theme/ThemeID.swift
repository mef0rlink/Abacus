import Foundation

/// The three switchable appearances (requirements §14.1).
///
/// All three are token swaps over one page tree; they never change layout,
/// focus order or operation semantics (architecture §14).
public enum ThemeID: String, Sendable, Hashable, Codable, CaseIterable, Identifiable {
    case systemNative
    case warmLedger
    case darkData

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .systemNative: return "macOS 原生简洁"
        case .warmLedger: return "温暖记账本"
        case .darkData: return "深色数据面板"
        }
    }

    public var subtitle: String {
        switch self {
        case .systemNative: return "清爽、中性 · 跟随系统浅色/深色"
        case .warmLedger: return "米白、绿色 · 柔和个人化"
        case .darkData: return "深色、高对比 · 夜间清晰"
        }
    }
}
