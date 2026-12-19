#if canImport(XCTest)
import XCTest

/// P3 quick-entry UI tests: they actually drive the form and save through the
/// interface (never a launch/text-existence proxy).
final class P3QuickEntryUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    // MARK: - Scenario A

    @MainActor
    func testQuickEntryExpenseSavesThroughUI() throws {
        let app = UITestSupport.launch(fixture: "empty")
        _ = UITestSupport.waitForRootWindow(app)

        openQuickEntry(app)
        type("38", into: app.textFields["quickEntry.amount"])

        // Manually link both overlapping budgets.
        for id in ["budget-demo-0001", "budget-demo-0002"] {
            let chip = app.buttons["quickEntry.budget.\(id)"]
            XCTAssertTrue(chip.waitForExistence(timeout: 10), "budget chip \(id) missing")
            chip.click()
        }

        let save = app.buttons["quickEntry.save"]
        XCTAssertTrue(save.isEnabled)
        save.click()

        let todayCard = app.descendants(matching: .any)["overview.todayExpense"]
        XCTAssertTrue(todayCard.waitForExistence(timeout: 30))
        XCTAssertTrue(todayCard.label.contains("38.00"), "today expense label was \(todayCard.label)")

        // The recent list gained the committed entry.
        let recent = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'recent.entry.'"))
            .firstMatch
        XCTAssertTrue(recent.waitForExistence(timeout: 20))
    }

    // MARK: - Scenario F (income split)

    @MainActor
    func testIncomeSplitValidatesSumThenSaves() throws {
        let app = UITestSupport.launch(fixture: "empty")
        _ = UITestSupport.waitForRootWindow(app)

        openQuickEntry(app)
        selectKind("收入", in: app)

        type("100", into: app.textFields["quickEntry.amount"])
        let splitAmount = app.textFields["quickEntry.splitAmount"].firstMatch
        XCTAssertTrue(splitAmount.waitForExistence(timeout: 10))
        type("50", into: splitAmount)

        let save = app.buttons["quickEntry.save"]
        XCTAssertFalse(save.isEnabled, "an income split that does not sum to the income must not be savable")

        clearAndType("100", into: splitAmount)
        XCTAssertTrue(save.isEnabled)
        save.click()

        XCTAssertTrue(
            app.descendants(matching: .any)
                .matching(NSPredicate(format: "identifier BEGINSWITH 'recent.entry.'"))
                .firstMatch
                .waitForExistence(timeout: 30)
        )
    }

    // MARK: - Scenario G (refund links an original expense)

    @MainActor
    func testRefundThroughLedger() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)

        let ledgerNav = app.descendants(matching: .any)["sidebar.ledger"]
        XCTAssertTrue(ledgerNav.waitForExistence(timeout: 20))
        ledgerNav.click()

        let refund = app.buttons["ledger.refund.txn-demo-orig"]
        XCTAssertTrue(refund.waitForExistence(timeout: 20), "refund entry point missing")
        refund.click()

        type("10", into: app.textFields["quickEntry.amount"])
        app.buttons["quickEntry.save"].click()

        // Scope the assertion to the original expense row (`ledger.entry.<id>`):
        // the refund creates a second entry, so a global text match could hit the
        // wrong row. The SwiftUI `Text` publishes its string as the AX *value*
        // (the AX label is empty), which is why the query uses `value`.
        let originalRow = app.descendants(matching: .any)["ledger.entry.txn-demo-orig"]
        XCTAssertTrue(originalRow.waitForExistence(timeout: 30), "original expense row missing")
        let refunded = originalRow.staticTexts
            .matching(NSPredicate(format: "value CONTAINS %@", "已退 ¥20.00"))
            .firstMatch
        XCTAssertTrue(refunded.waitForExistence(timeout: 30), "refund was not persisted")
    }

    // MARK: - Scenario C (overdraft)

    @MainActor
    func testOverdraftCancelThenConfirm() throws {
        let app = UITestSupport.launch(fixture: "empty")
        _ = UITestSupport.waitForRootWindow(app)

        // Create a 20.00 budget through the UI.
        UITestSupport.clickSidebar("sidebar.budgets", in: app, expecting: "budgets.content")

        // Type the pure-ASCII name, then navigate with Tab and type into the
        // amount field without clicking it: `typeText` fails unless focus really
        // moved, avoiding the click that previously hit a transient dialog.
        let nameField = app.textFields["budgets.newName"]
        type("P3SmallBudget", into: nameField)
        XCTAssertEqual(nameField.value as? String, "P3SmallBudget")
        nameField.typeKey(.tab, modifierFlags: [])
        let budgetAmountField = app.textFields["budgets.newAmount"]
        budgetAmountField.typeText("20")
        XCTAssertEqual(budgetAmountField.value as? String, "20")
        XCTAssertEqual(nameField.value as? String, "P3SmallBudget")
        app.buttons["budgets.create"].click()

        let link = app.buttons
            .matching(NSPredicate(
                format: "identifier BEGINSWITH 'budgets.link.' AND label CONTAINS %@",
                "P3SmallBudget"
            ))
            .firstMatch
        XCTAssertTrue(link.waitForExistence(timeout: 20), "new budget did not appear")
        // Derive the created budget's real id from its link control so every
        // balance assertion below is scoped to exactly this row. A global text
        // query can pass vacuously against an unrelated budget.
        let budgetID = link.identifier.replacingOccurrences(of: "budgets.link.", with: "")
        XCTAssertFalse(budgetID.isEmpty, "could not derive a budget id from \(link.identifier)")
        let budgetRow = app.descendants(matching: .any)["budgets.row.\(budgetID)"]
        link.click()

        type("50", into: app.textFields["quickEntry.amount"])
        app.buttons["quickEntry.save"].click()

        // Cancel: nothing written, the form stays open with its draft intact.
        let cancelOverdraft = overdraftAlertButton("返回修改", in: app)
        XCTAssertTrue(cancelOverdraft.waitForExistence(timeout: 20), "overdraft preview did not appear")
        cancelOverdraft.click()

        XCTAssertTrue(
            UITestSupport.waitForDisappearance(cancelOverdraft),
            "cancel did not dismiss the overdraft alert"
        )
        // The form was not dismissed and kept the 50 amount: a cancel that had
        // committed would have closed the sheet.
        let amountField = app.textFields["quickEntry.amount"]
        XCTAssertTrue(amountField.exists, "cancel dismissed the quick-entry form; a write may have occurred")
        XCTAssertTrue(
            (amountField.value as? String)?.contains("50") == true,
            "cancel lost the amount draft (value was \(String(describing: amountField.value)))"
        )
        // Scoped zero-write proof: exactly this budget row still reports its
        // untouched ¥20.00. SwiftUI publishes `StaticText` content as the AX
        // *value* (its AX label is empty), so the row query must match `value`.
        XCTAssertTrue(budgetRow.waitForExistence(timeout: 10), "budget row \(budgetID) missing")
        XCTAssertTrue(
            budgetRow.staticTexts
                .matching(NSPredicate(format: "value == %@", "剩余 ¥20.00"))
                .firstMatch
                .waitForExistence(timeout: 10),
            "cancel wrote to budget \(budgetID); expected its row to still read 剩余 ¥20.00"
        )

        // Confirm: the overdrawn budget is persisted exactly once and the sheet
        // closes on the committed result.
        app.buttons["quickEntry.save"].click()
        let confirm = overdraftAlertButton("确认超支并保存", in: app)
        XCTAssertTrue(confirm.waitForExistence(timeout: 20), "overdraft confirmation did not appear")
        confirm.click()

        XCTAssertTrue(
            UITestSupport.waitForDisappearance(app.descendants(matching: .any)["quickEntry.root"], timeout: 20),
            "confirm did not close the quick-entry sheet; the commit likely did not happen"
        )
        XCTAssertTrue(
            budgetRow.staticTexts
                .matching(NSPredicate(format: "value == %@", "已超支 ¥30.00"))
                .firstMatch
                .waitForExistence(timeout: 30),
            "overdraft was not persisted to budget \(budgetID)"
        )
    }

    /// The overdraft alert lives inside the quick-entry sheet, but macOS also
    /// mirrors the focused button into the Touch Bar. Looking the label up from
    /// the app root is therefore ambiguous (full2 log line 188: "Multiple
    /// matching elements found"). Scope the lookup to the sheets of the root
    /// window so only the real alert button matches; the production alert keeps
    /// its label and role.
    @MainActor
    private func overdraftAlertButton(_ label: String, in app: XCUIApplication) -> XCUIElement {
        app.windows.firstMatch.sheets.buttons
            .matching(NSPredicate(format: "label == %@", label))
            .firstMatch
    }

    // MARK: - Helpers

    @MainActor
    private func openQuickEntry(_ app: XCUIApplication) {
        let add = app.descendants(matching: .any)["overview.addEntry"]
        XCTAssertTrue(add.waitForExistence(timeout: 20), "记一笔 entry missing")
        add.click()
        XCTAssertTrue(app.textFields["quickEntry.amount"].waitForExistence(timeout: 15))
    }

    /// Selects the quick-entry ledger kind.
    ///
    /// On macOS SwiftUI exposes the segmented `Picker("账目类型")` as an
    /// `AXRadioGroup` whose children are `AXRadioButton`s labelled
    /// 支出/收入/退款 (see the P3 retry AX attachment). There is no
    /// `segmentedControl` and no plain `button` fallback: the option is looked
    /// up directly among the app's radio buttons by its label.
    @MainActor
    private func selectKind(_ title: String, in app: XCUIApplication) {
        let option = app.radioButtons
            .matching(NSPredicate(format: "label == %@", title))
            .firstMatch
        XCTAssertTrue(option.waitForExistence(timeout: 10), "type selector \(title) missing")
        option.click()
        // A system interruption can consume the first click. Wait for the real
        // AX selection, then retry the same interaction once if it did not land.
        let deadline = Date().addingTimeInterval(3)
        while !radioIsOn(option) && Date() < deadline { Thread.sleep(forTimeInterval: 0.1) }
        if !radioIsOn(option) {
            option.click()
            let retryDeadline = Date().addingTimeInterval(3)
            while !radioIsOn(option) && Date() < retryDeadline { Thread.sleep(forTimeInterval: 0.1) }
        }
        // The selection assertion remains exact: the radio button reports 1.
        XCTAssertTrue(radioIsOn(option), "type selector \(title) did not become selected")
    }

    /// `AXRadioButton` reports its state through `AXValue` (1 = on), which
    /// XCUITest surfaces as either a number or a string, or through `AXSelected`.
    @MainActor
    private func radioIsOn(_ element: XCUIElement) -> Bool {
        if element.isSelected { return true }
        if let number = element.value as? NSNumber { return number.intValue == 1 }
        if let text = element.value as? String {
            return text == "1" || text.caseInsensitiveCompare("true") == .orderedSame
        }
        return false
    }

    @MainActor
    private func type(_ text: String, into element: XCUIElement) {
        XCTAssertTrue(element.waitForExistence(timeout: 10), "field missing")
        element.click()
        element.typeText(text)
    }

    @MainActor
    private func clearAndType(_ text: String, into element: XCUIElement) {
        element.click()
        element.typeKey("a", modifierFlags: .command)
        element.typeText(text)
    }
}
#endif
