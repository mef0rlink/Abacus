import AbacusCore
import SwiftUI

/// Shared state placeholders. They never show ledger facts, so an error or empty
/// state can never leak locked data (architecture §14).
public struct LoadingStateView: View {
    @Environment(\.abacusTheme) private var theme

    public init() {}

    public var body: some View {
        VStack(spacing: theme.spacing.md) {
            ProgressView()
                .controlSize(.small)
            Text("正在读取账本…")
                .font(theme.typography.body)
                .foregroundStyle(theme.secondaryText)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityIdentifier("state.loading")
    }
}

public struct EmptyStateView: View {
    @Environment(\.abacusTheme) private var theme
    private let title: String
    private let message: String
    private let systemImage: String
    private let actionTitle: String?
    private let action: (() -> Void)?

    public init(
        title: String,
        message: String,
        systemImage: String = "tray",
        actionTitle: String? = nil,
        action: (() -> Void)? = nil
    ) {
        self.title = title
        self.message = message
        self.systemImage = systemImage
        self.actionTitle = actionTitle
        self.action = action
    }

    public var body: some View {
        VStack(spacing: theme.spacing.sm) {
            Image(systemName: systemImage)
                .font(.system(size: 28))
                .foregroundStyle(theme.tertiaryText)
            Text(title)
                .font(theme.typography.sectionTitle)
                .foregroundStyle(theme.primaryText)
            Text(message)
                .font(theme.typography.body)
                .foregroundStyle(theme.secondaryText)
                .multilineTextAlignment(.center)
            if let actionTitle, let action {
                Button(actionTitle, action: action)
                    .buttonStyle(.borderedProminent)
                    .padding(.top, theme.spacing.sm)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(theme.spacing.xl)
        .accessibilityIdentifier("state.empty")
    }
}

public struct ErrorStateView: View {
    @Environment(\.abacusTheme) private var theme
    private let error: LedgerUserError
    private let retry: () -> Void

    public init(error: LedgerUserError, retry: @escaping () -> Void) {
        self.error = error
        self.retry = retry
    }

    public var body: some View {
        VStack(spacing: theme.spacing.sm) {
            Image(systemName: "exclamationmark.triangle")
                .font(.system(size: 28))
                .foregroundStyle(theme.warning)
            Text(error.message)
                .font(theme.typography.body)
                .foregroundStyle(theme.primaryText)
                .multilineTextAlignment(.center)
            Button("重试", action: retry)
                .buttonStyle(.bordered)
                .padding(.top, theme.spacing.sm)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(theme.spacing.xl)
        .accessibilityIdentifier("state.error")
    }
}

public struct LockedStateView: View {
    @Environment(\.abacusTheme) private var theme
    private let onUnlock: () -> Void

    public init(onUnlock: @escaping () -> Void) {
        self.onUnlock = onUnlock
    }

    public var body: some View {
        VStack(spacing: theme.spacing.sm) {
            Image(systemName: "lock.fill")
                .font(.system(size: 28))
                .foregroundStyle(theme.secondaryText)
            Text("账本已锁定")
                .font(theme.typography.sectionTitle)
                .foregroundStyle(theme.primaryText)
            Text("解锁后才能查看账目与预算")
                .font(theme.typography.body)
                .foregroundStyle(theme.secondaryText)
            Button("解锁", action: onUnlock)
                .buttonStyle(.borderedProminent)
                .padding(.top, theme.spacing.sm)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(theme.spacing.xl)
        .accessibilityIdentifier("state.locked")
    }
}
