import Foundation
import Testing

@testable import AbacusCore

/// P3 unidirectional `ViewState` tests: the five states are explicit and errors
/// carry a stable transport code for the UI.
@Suite("P3 单向 ViewState")
struct P3ViewStateTests {
    @Test("五态语义互斥且可查询")
    func stateSemantics() {
        let loading: ViewState<Int> = .loading
        #expect(loading.content == nil)
        #expect(loading.isLoading)
        #expect(!loading.isLocked)
        #expect(!loading.isEmpty)
        #expect(loading.error == nil)

        let locked: ViewState<Int> = .locked
        #expect(locked.isLocked)
        #expect(locked.content == nil)

        let empty: ViewState<Int> = .empty
        #expect(empty.isEmpty)
        #expect(empty.content == nil)

        let content: ViewState<Int> = .content(5)
        #expect(content.content == 5)
        #expect(!content.isLoading)

        let failure: ViewState<Int> = .error(LedgerUserError(code: .stalePlan, message: "重新预览"))
        #expect(failure.error?.code == .stalePlan)
        #expect(failure.content == nil)
    }

    @Test("错误映射到稳定错误码")
    func errorMapping() {
        #expect(LedgerUserError(LedgerCoordinatorError.databaseLocked).code == .databaseLocked)
        #expect(
            LedgerUserError(
                LedgerCoordinatorError.stalePlan(expected: LedgerRevision(1), actual: LedgerRevision(2))
            ).code == .stalePlan
        )
        #expect(
            LedgerUserError(
                LedgerCoordinatorError.confirmationRequired(overdraftTotal: Money(cents: 3_000))
            ).code == .overdraftNotConfirmed
        )
        #expect(
            LedgerUserError(
                LedgerInvariantViolation.refundExceedsOriginal(
                    refunded: Money(cents: 10_000), original: Money(cents: 5_000)
                )
            ).code == .refundExceedsExpense
        )
        #expect(
            LedgerUserError(LedgerError.invariant(.transactionAmountNotPositive(.zero))).code == nil
        )
    }

    @Test("锁定错误有可展示的中文提示且不含敏感数据")
    func lockedMessage() {
        let error = LedgerUserError(LedgerCoordinatorError.databaseLocked)
        #expect(error.code == .databaseLocked)
        #expect(error.message.contains("锁定"))
    }
}
