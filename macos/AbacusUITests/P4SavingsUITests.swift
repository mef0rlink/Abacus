import XCTest

/// P4 savings UI test: drives a real transfer from the savings page and asserts
/// both pool balances move by the transferred amount while the derived statistics
/// stay untouched (a transfer is neither income nor expense).
///
/// The expected amounts mirror `MoneyFormat.yuan`: ASCII thousands separators
/// plus two fixed decimals (`¥1,234.50`), so the assertions match the product's
/// committed display exactly instead of an ungrouped value.
///
/// Built and executed only by the Abacus Xcode scheme; the SwiftPM suites cover
/// the same economics without a GUI host.
final class P4SavingsUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testSavingsTransferUpdatesBothBalancesAndKeepsStatistics() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)

        // Capture the committed month expense before the transfer.
        UITestSupport.clickSidebar("sidebar.overview", in: app, expecting: "overview.content")
        let monthExpense = app.descendants(matching: .any)["overview.monthExpense"]
        XCTAssertTrue(monthExpense.waitForExistence(timeout: 20))
        let monthExpenseBefore = monthExpense.label

        UITestSupport.clickSidebar("sidebar.savings", in: app, expecting: "savings.content")
        let savings = app.descendants(matching: .any)["savings.balance"]
        let unallocated = app.descendants(matching: .any)["savings.unallocated"]
        XCTAssertTrue(savings.waitForExistence(timeout: 20))
        let savingsBefore = savings.label
        let unallocatedBefore = unallocated.label
        XCTAssertTrue(savingsBefore.contains("2,000.00"), "demo savings was \(savingsBefore)")
        XCTAssertTrue(unallocatedBefore.contains("5,000.00"), "demo unallocated was \(unallocatedBefore)")

        selectOption(title: "储蓄 · ¥2,000.00", in: "savings.transfer.source", app: app)
        selectOption(title: "未分配资金 · ¥5,000.00", in: "savings.transfer.destination", app: app)

        let amount = app.textFields["savings.transfer.amount"]
        XCTAssertTrue(amount.waitForExistence(timeout: 10))
        amount.click()
        amount.typeText("100")

        // Real pre-transfer evidence of the savings page: both selectors are
        // chosen and the amount is typed, but nothing is submitted yet.
        UITestSupport.saveScreenshot(app, name: "p4-savings-before-transfer")

        let submit = app.buttons["savings.transfer.submit"]
        XCTAssertTrue(submit.isEnabled)
        submit.click()

        // Both committed balances move by exactly 100.
        let savingsMoved = NSPredicate(format: "label CONTAINS %@", "1,900.00")
        expectation(for: savingsMoved, evaluatedWith: savings)
        waitForExpectations(timeout: 30)
        XCTAssertTrue(unallocated.label.contains("5,100.00"), "unallocated was \(unallocated.label)")

        // Real post-transfer evidence on the same page showing the moved balances.
        UITestSupport.saveScreenshot(app, name: "p4-savings-after-transfer")

        // Statistics are unchanged: the transfer is not income or expense.
        UITestSupport.clickSidebar("sidebar.overview", in: app, expecting: "overview.content")
        let monthExpenseAfter = app.descendants(matching: .any)["overview.monthExpense"]
        XCTAssertTrue(monthExpenseAfter.waitForExistence(timeout: 20))
        XCTAssertEqual(monthExpenseAfter.label, monthExpenseBefore, "a transfer must not change statistics")
    }

    @MainActor
    private func selectOption(title: String, in identifier: String, app: XCUIApplication) {
        let picker = app.popUpButtons[identifier].firstMatch
        let target = picker.exists ? picker : app.descendants(matching: .any)[identifier].firstMatch
        XCTAssertTrue(target.waitForExistence(timeout: 10), "picker \(identifier) missing")
        target.click()

        // The open picker's options are menu items that expose only an
        // accessibility `title` (e.g. "储蓄 · ¥2,000.00"); their `label` is empty,
        // so the old `label BEGINSWITH` predicate never matched. Select by the
        // exact title, as P3ScreenshotUITests.selectTheme does.
        let option = app.menuItems
            .matching(NSPredicate(format: "title == %@", title))
            .firstMatch
        XCTAssertTrue(option.waitForExistence(timeout: 10), "option \(title) missing")
        option.click()

        // The selection only counts once the picker itself commits the chosen title.
        expectation(for: NSPredicate(format: "value == %@", title), evaluatedWith: target)
        waitForExpectations(timeout: 10)
        XCTAssertEqual(target.value as? String, title, "picker \(identifier) did not commit \(title)")
    }
}

/// P5 acceptance uses real views and commits against an isolated encrypted fixture.
final class P5HistoryUITests: XCTestCase {
    override func setUpWithError() throws { continueAfterFailure = false }

    @MainActor
    func testDDirectSavingsReturnAndExplicitMissingPeriodLink() throws {
        try runExtension(fixture: "p5Direct", chooseSources: false)
    }

    @MainActor
    func testDMovedFundsRequireSourceChoicesThenExtendAtomically() throws {
        try runExtension(fixture: "p5D", chooseSources: true)
    }

    @MainActor
    private func runExtension(fixture: String, chooseSources: Bool) throws {
        let app = UITestSupport.launch(fixture: fixture)
        _ = UITestSupport.waitForRootWindow(app)
        UITestSupport.clickSidebar("sidebar.overview", in: app, expecting: "overview.content")
        let expenseElement = app.descendants(matching: .any)["overview.monthExpense"]
        waitLabel(expenseElement, contains: "30.00")
        let expenseBefore = displayedText(expenseElement)
        UITestSupport.clickSidebar("sidebar.budgets", in: app, expecting: "budgets.content")
        app.buttons["budgets.extend.p5-a"].click()
        let sheet = app.descendants(matching: .any)["budgets.extension.sheet"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 20))
        let end = app.textFields["budgets.extension.endText"]
        replace("2026-09-30", in: end)
        if chooseSources {
            // With no selection the action is rejected and the same draft remains.
            let submit = app.buttons["budgets.extension.submit"]
            submit.click()
            let error = app.descendants(matching: .any)["budgets.extension.error"]
            XCTAssertTrue(error.waitForExistence(timeout: 20))
            XCTAssertTrue(sheet.exists)
            replace("1000", in: app.textFields["budgets.extension.source.pool-budget-p5-b"].firstMatch)
            replace("500", in: app.textFields["budgets.extension.source.pool-budget-p5-c"].firstMatch)
        }
        UITestSupport.saveScreenshot(app, name: "p5-D-\(fixture)-source-preview")
        app.buttons["budgets.extension.submit"].click()
        let missing = app.checkBoxes["budgets.missing.p5-missed"]
        XCTAssertTrue(missing.waitForExistence(timeout: 25))
        XCTAssertEqual(missing.value as? Int, 0, "missing entries must start unchecked")
        UITestSupport.saveScreenshot(app, name: "p5-D-\(fixture)-missing-unchecked")
        missing.click()
        app.buttons["budgets.missing.submit"].click()
        XCTAssertTrue(UITestSupport.waitForDisappearance(missing, timeout: 20))
        app.buttons["完成"].click()
        XCTAssertTrue(UITestSupport.waitForDisappearance(sheet, timeout: 15))
        let remaining = app.descendants(matching: .any)["budgets.remaining.p5-a"]
        waitLabel(remaining, contains: "1,470.00")
        let status = app.descendants(matching: .any)["budgets.status.p5-a"]
        XCTAssertEqual(displayedText(status), "进行中")
        let period = app.descendants(matching: .any)["budgets.row.p5-a"].staticTexts
            .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", "2026/9/30", "2026/9/30")).firstMatch
        XCTAssertTrue(period.exists, "the typed extension date must be persisted")
        UITestSupport.saveScreenshot(app, name: "p5-D-\(fixture)-extended-linked")
        UITestSupport.clickSidebar("sidebar.overview", in: app, expecting: "overview.content")
        waitLabel(app.descendants(matching: .any)["overview.monthExpense"], contains: "30.00")
        XCTAssertEqual(displayedText(app.descendants(matching: .any)["overview.monthExpense"]), expenseBefore,
            "linking an existing expense must not count it twice")
    }

    @MainActor
    func testEMultiHopBackdateFromSavingsAndAnotherBudget() throws {
        let app = UITestSupport.launch(fixture: "p5E")
        _ = UITestSupport.waitForRootWindow(app)
        UITestSupport.clickSidebar("sidebar.budgets", in: app, expecting: "budgets.content")
        app.buttons["budgets.link.p5-a"].click()
        XCTAssertTrue(app.descendants(matching: .any)["quickEntry.root"].waitForExistence(timeout: 20))
        replace("300", in: app.textFields["quickEntry.amount"])
        replace("2026-02-30", in: app.textFields["quickEntry.dateText"])
        XCTAssertFalse(app.buttons["quickEntry.save"].isEnabled)
        app.textFields["quickEntry.amount"].click()
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(app.descendants(matching: .any)["quickEntry.root"].exists, "Return must not bypass an invalid date")
        replace("2026-09-10", in: app.textFields["quickEntry.dateText"])
        XCTAssertTrue(app.buttons["quickEntry.budget.p5-a"].waitForExistence(timeout: 15))
        app.buttons["quickEntry.recovery.load"].click()
        replace("200", in: app.textFields["quickEntry.recovery.source.pool-savings"].firstMatch)
        replace("100", in: app.textFields["quickEntry.recovery.source.pool-budget-p5-c"].firstMatch)
        UITestSupport.saveScreenshot(app, name: "p5-E-multihop-chosen-sources")
        app.buttons["quickEntry.save"].click()
        XCTAssertTrue(UITestSupport.waitForDisappearance(app.descendants(matching: .any)["quickEntry.root"], timeout: 30))
        waitLabel(app.descendants(matching: .any)["budgets.remaining.p5-c"], contains: "400.01")
        UITestSupport.clickSidebar("sidebar.savings", in: app, expecting: "savings.content")
        waitLabel(app.descendants(matching: .any)["savings.balance"], contains: "800.01")
        UITestSupport.saveScreenshot(app, name: "p5-E-corrected-savings")
        UITestSupport.clickSidebar("sidebar.overview", in: app, expecting: "overview.content")
        waitLabel(app.descendants(matching: .any)["overview.monthExpense"], contains: "300.00")
        UITestSupport.clickSidebar("sidebar.statistics", in: app, expecting: "statistics.page")
        XCTAssertTrue(app.descendants(matching: .any)["statistics.dailyChart"].waitForExistence(timeout: 20))
        UITestSupport.saveScreenshot(app, name: "p5-E-statistics")
    }

    @MainActor
    func testExpenseRefundGroupDeleteAndRestoreThroughTrash() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)
        UITestSupport.clickSidebar("sidebar.ledger", in: app, expecting: "ledger.content")
        app.buttons["ledger.delete.txn-demo-orig"].click()
        XCTAssertTrue(app.buttons["history.prepare"].waitForExistence(timeout: 20))
        app.buttons["history.prepare"].click()
        let preview = app.descendants(matching: .any)["history.preview"]
        XCTAssertTrue(preview.waitForExistence(timeout: 20))
        XCTAssertTrue(displayedText(preview).contains("2 笔"))
        UITestSupport.saveScreenshot(app, name: "p5-trash-expense-refund-preview")
        app.buttons["history.confirm"].click()
        XCTAssertTrue(UITestSupport.waitForDisappearance(app.descendants(matching: .any)["history.sheet"], timeout: 25))
        XCTAssertFalse(app.descendants(matching: .any)["ledger.entry.txn-demo-orig"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["ledger.entry.txn-demo-0004"].exists)
        UITestSupport.clickSidebar("sidebar.trash", in: app, expecting: "trash.page")
        let restore = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'trash.restore.'")).firstMatch
        XCTAssertTrue(restore.waitForExistence(timeout: 20))
        restore.click()
        app.buttons["history.prepare"].click()
        XCTAssertTrue(app.buttons["history.confirm"].waitForExistence(timeout: 20))
        app.buttons["history.confirm"].click()
        XCTAssertTrue(UITestSupport.waitForDisappearance(app.descendants(matching: .any)["history.sheet"], timeout: 25))
        UITestSupport.clickSidebar("sidebar.ledger", in: app, expecting: "ledger.content")
        XCTAssertTrue(app.descendants(matching: .any)["ledger.entry.txn-demo-orig"].waitForExistence(timeout: 20))
        XCTAssertTrue(app.descendants(matching: .any)["ledger.entry.txn-demo-0004"].exists)
        UITestSupport.saveScreenshot(app, name: "p5-trash-restored-group")
    }

    @MainActor
    private func replace(_ text: String, in field: XCUIElement) {
        XCTAssertTrue(field.waitForExistence(timeout: 20))
        field.click()
        field.typeKey("a", modifierFlags: .command)
        field.typeText(text)
        XCTAssertEqual(field.value as? String, text)
    }

    @MainActor
    private func waitLabel(_ element: XCUIElement, contains text: String) {
        XCTAssertTrue(element.waitForExistence(timeout: 20))
        let predicate = NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", text, text)
        let result = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: 25)
        XCTAssertEqual(result, .completed, "expected \(text); actual \(displayedText(element))")
    }

    @MainActor
    private func displayedText(_ element: XCUIElement) -> String {
        if let value = element.value as? String, !value.isEmpty { return value }
        return element.label
    }
}
