#if canImport(XCTest)
import XCTest
import AppKit

final class P7SystemUITests: XCTestCase {
    override func setUpWithError() throws { continueAfterFailure = false }

    @MainActor func testStaleRecurringBudgetReferencesCanBeExplicitlyRemovedBeforeSaving() throws {
        let app = UITestSupport.launch(fixture: "p7StaleRecurring", size: "1024x700")
        _ = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
        app.descendants(matching: .any)["sidebar.recurring"].click()
        let first = app.buttons["recurring.confirm.recurring-p7-stale-reference-2026-08-22"]
        XCTAssertTrue(first.waitForExistence(timeout: 20)); first.click()
        let expired = app.buttons["quickEntry.removeUnavailableBudget.budget-demo-0002"]
        let removed = app.buttons["quickEntry.removeUnavailableBudget.removed-budget"]
        XCTAssertTrue(expired.waitForExistence(timeout: 20))
        XCTAssertTrue(removed.exists)
        UITestSupport.saveScreenshot(app, name: "p7-stale-recurring-budget-removal")
        expired.click(); removed.click()
        XCTAssertTrue(UITestSupport.waitForDisappearance(expired))
        XCTAssertTrue(UITestSupport.waitForDisappearance(removed))
        app.typeKey(.return, modifierFlags: .command)
        XCTAssertTrue(UITestSupport.waitForDisappearance(app.windows["Abacus 快速记账"], timeout: 20))
        app.descendants(matching: .any)["sidebar.ledger"].click()
        XCTAssertTrue(app.scrollViews["ledger.content"].waitForExistence(timeout: 20))
        app.scrollViews["ledger.content"].scroll(byDeltaX: 0, deltaY: -1200)
        XCTAssertTrue(app.descendants(matching: .any)["ledger.entry.recurring-p7-stale-reference-2026-08-22"].waitForExistence(timeout: 20))
        app.terminate()
    }

    /// Real M1 rendering workload for a separately attached Instruments capture.
    /// The fixture contains 10,000 synthetic read-only rows; it must never save.
    @MainActor func testTenThousandRowsScrollChartsAndNormalMotionRemainOperable() throws {
        let app = UITestSupport.launch(fixture: "p7Performance", disableAnimation: false,
                                      extraEnvironment: ["ABACUS_P7_DIAGNOSTICS": "1"])
        _ = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
        let policy = app.descendants(matching: .any)["diagnostics.policy"]
        XCTAssertTrue(policy.waitForExistence(timeout: 20))
        let text = (policy.value as? String) ?? policy.label
        XCTAssertTrue(text.contains("reduceMotion=false") && text.contains("translation=12"), text)
        let deadline = Date().addingTimeInterval(75)
        var cycles = 0
        repeat {
            app.descendants(matching: .any)["sidebar.ledger"].click()
            let ledger = app.scrollViews["ledger.content"]
            XCTAssertTrue(ledger.waitForExistence(timeout: 30))
            let sample = app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier BEGINSWITH %@", "ledger.entry.p7-perf-")).firstMatch
            XCTAssertTrue(sample.waitForExistence(timeout: 20))
            ledger.scroll(byDeltaX: 0, deltaY: -600)
            ledger.scroll(byDeltaX: 0, deltaY: 600)
            app.descendants(matching: .any)["sidebar.statistics"].click()
            XCTAssertTrue(app.descendants(matching: .any)["statistics.content"].waitForExistence(timeout: 30))
            app.descendants(matching: .any)["sidebar.overview"].click()
            XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
            cycles += 1
        } while Date() < deadline
        XCTAssertGreaterThanOrEqual(cycles, 2)
        print("P7_M1_NORMAL_MOTION cycles=\(cycles) fixtureRows=10000 finalRoute=overview")
        UITestSupport.saveScreenshot(app, name: "p7-m1-10000-normal-motion-final")
        app.terminate()
    }

    @MainActor func testReturningFromDarkThemeRestoresSystemAppearance() throws {
        let app = UITestSupport.launch(fixture: "demo", size: "1024x700")
        let window = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
        func backgroundColor() throws -> NSColor {
            let bitmap = try XCTUnwrap(NSBitmapImageRep(data: window.screenshot().pngRepresentation))
            return try XCTUnwrap(bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 10)?.usingColorSpace(.sRGB))
        }
        func select(_ title: String) {
            app.popUpButtons["sidebar.theme"].click(); app.menuItems[title].firstMatch.click()
        }
        select("macOS 原生简洁")
        let before = try backgroundColor()
        select("深色数据面板")
        select("macOS 原生简洁")
        let returned = try backgroundColor()
        UITestSupport.saveScreenshot(app, name: "p7-native-appearance-return-regression")
        XCTAssertEqual(before.redComponent, returned.redComponent, accuracy: 0.06)
        XCTAssertEqual(before.greenComponent, returned.greenComponent, accuracy: 0.06)
        XCTAssertEqual(before.blueComponent, returned.blueComponent, accuracy: 0.06)
        app.terminate()
    }

    @MainActor func testGlobalHotkeyWorksFromFinderAfterClosingMainWindowAndExplicitQuitEndsProcess() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
        app.typeKey("w", modifierFlags: .command)
        XCTAssertNotEqual(app.state, .notRunning)
        let finder = XCUIApplication(bundleIdentifier: "com.apple.finder")
        finder.activate()
        finder.typeKey("k", modifierFlags: [.option, .command])
        let panel = app.windows["Abacus 快速记账"]
        XCTAssertTrue(panel.waitForExistence(timeout: 20), "global Carbon hotkey did not open the panel from Finder")
        XCTAssertTrue(app.textFields["quickEntry.amount"].waitForExistence(timeout: 20))
        UITestSupport.saveScreenshot(app, name: "p7-global-hotkey-after-close")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(UITestSupport.waitForDisappearance(panel))
        app.activate()
        app.typeKey("q", modifierFlags: .command)
        let stopped = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in app.state == .notRunning }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [stopped], timeout: 15), .completed)
    }

    @MainActor func testRecurringTemplateOpensEditableDraftAndOnlyConfirmationCommits() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
        let before = app.descendants(matching: .any)["overview.todayExpense"].label
        app.descendants(matching: .any)["sidebar.recurring"].click()
        XCTAssertTrue(app.textFields["recurring.name"].waitForExistence(timeout: 20))
        app.popUpButtons["recurring.mode"].click(); app.menuItems["提醒后确认"].firstMatch.click()
        app.textFields["recurring.name"].click(); app.textFields["recurring.name"].typeText("P7 订阅")
        app.textFields["recurring.amount"].click(); app.textFields["recurring.amount"].typeText("50.00")
        app.textFields["recurring.note"].click(); app.textFields["recurring.note"].typeText("P7-confirmed-note")
        app.buttons["recurring.save"].click()
        let confirm = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "recurring.confirm.")).firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 20))
        confirm.click()
        let panel = app.windows["Abacus 快速记账"]
        XCTAssertTrue(panel.waitForExistence(timeout: 20))
        XCTAssertEqual(app.textFields["quickEntry.amount"].value as? String, "50.00")
        UITestSupport.saveScreenshot(app, name: "p7-recurring-draft")
        // Closing an unconfirmed draft performs zero ledger writes.
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(UITestSupport.waitForDisappearance(panel))
        app.descendants(matching: .any)["sidebar.overview"].click()
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 20))
        XCTAssertEqual(app.descendants(matching: .any)["overview.todayExpense"].label, before)
        app.descendants(matching: .any)["sidebar.recurring"].click()
        XCTAssertTrue(confirm.waitForExistence(timeout: 20)); confirm.click()
        XCTAssertTrue(app.textFields["quickEntry.amount"].waitForExistence(timeout: 20))
        app.typeKey(.return, modifierFlags: .command)
        XCTAssertTrue(UITestSupport.waitForDisappearance(panel, timeout: 20))
        XCTAssertTrue(UITestSupport.waitForDisappearance(confirm, timeout: 20))
        app.descendants(matching: .any)["sidebar.ledger"].click()
        XCTAssertTrue(app.staticTexts["P7-confirmed-note"].waitForExistence(timeout: 20))
        app.terminate()
    }

    @MainActor func testAutomaticRecurringEntryNeedsNoConfirmationAndCanBeEditedAndPaused() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))
        let before = app.descendants(matching: .any)["overview.todayExpense"].label
        app.descendants(matching: .any)["sidebar.recurring"].click()
        XCTAssertTrue(app.textFields["recurring.name"].waitForExistence(timeout: 20))
        XCTAssertTrue(app.popUpButtons["recurring.mode"].label.contains("自动入账") ||
                      (app.popUpButtons["recurring.mode"].value as? String)?.contains("自动入账") == true)
        app.textFields["recurring.name"].click(); app.textFields["recurring.name"].typeText("自动订阅")
        app.textFields["recurring.amount"].click(); app.textFields["recurring.amount"].typeText("50.00")
        app.textFields["recurring.note"].click(); app.textFields["recurring.note"].typeText("automatic-fixed-expense")
        app.buttons["recurring.save"].click()
        let toggle = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "recurring.toggle.")).firstMatch
        XCTAssertTrue(toggle.waitForExistence(timeout: 20))
        XCTAssertFalse(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "recurring.confirm.")).firstMatch.exists)
        toggle.click()
        let paused = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in toggle.label == "启用" }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [paused], timeout: 15), .completed)
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "recurring.edit.")).firstMatch.click()
        XCTAssertEqual(app.textFields["recurring.amount"].value as? String, "50.00")
        app.textFields["recurring.amount"].click(); app.typeKey("a", modifierFlags: .command)
        app.textFields["recurring.amount"].typeText("60.00")
        app.buttons["recurring.save"].click()
        XCTAssertTrue(app.staticTexts["每月 · ¥60.00 · 自动入账 · 已暂停"].waitForExistence(timeout: 20))
        UITestSupport.saveScreenshot(app, name: "improvements-recurring-paused")
        app.descendants(matching: .any)["sidebar.overview"].click()
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 20))
        XCTAssertNotEqual(app.descendants(matching: .any)["overview.todayExpense"].label, before)
        app.descendants(matching: .any)["sidebar.ledger"].click()
        XCTAssertTrue(app.staticTexts["automatic-fixed-expense"].waitForExistence(timeout: 20))
        UITestSupport.saveScreenshot(app, name: "improvements-automatic-entry-ledger")
        app.terminate()
    }

    @MainActor func testLockedHotkeyPanelRequiresAuthenticationAndShowsNoDraft() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.buttons["sidebar.lock"].waitForExistence(timeout: 30))
        app.buttons["sidebar.lock"].click()
        XCTAssertTrue(app.descendants(matching: .any)["unlock.root"].waitForExistence(timeout: 20))
        app.typeKey("w", modifierFlags: .command)
        let finder = XCUIApplication(bundleIdentifier: "com.apple.finder")
        finder.activate(); finder.typeKey("k", modifierFlags: [.option, .command])
        XCTAssertTrue(app.windows["Abacus 快速记账"].waitForExistence(timeout: 20))
        XCTAssertTrue(app.secureTextFields["unlock.password"].waitForExistence(timeout: 20))
        XCTAssertFalse(app.textFields["quickEntry.amount"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["overview.todayExpense"].exists)
        UITestSupport.saveScreenshot(app, name: "p7-locked-hotkey-panel")
        app.terminate()
    }

    @MainActor func testReduceMotionRapidNavigationAndKeyboardSave() throws {
        let app = UITestSupport.launch(fixture: "demo", reduceMotion: true, disableAnimation: false,
                                      extraEnvironment: ["ABACUS_P7_DIAGNOSTICS": "1"])
        _ = UITestSupport.waitForRootWindow(app)
        for route in ["budgets", "savings", "statistics", "ledger", "overview", "savings", "overview"] {
            let item = app.descendants(matching: .any)["sidebar." + route]
            XCTAssertTrue(item.waitForExistence(timeout: 15)); item.click()
        }
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 20))
        let policy = app.descendants(matching: .any)["diagnostics.policy"]
        XCTAssertTrue(policy.waitForExistence(timeout: 20))
        let policyText = (policy.value as? String) ?? policy.label
        XCTAssertTrue(policyText.contains("reduceMotion=true") && policyText.contains("translation=0"), policyText)
        let before = app.descendants(matching: .any)["overview.todayExpense"].label
        app.typeKey("n", modifierFlags: .command)
        XCTAssertTrue(app.textFields["quickEntry.amount"].waitForExistence(timeout: 20))
        app.textFields["quickEntry.amount"].click(); app.textFields["quickEntry.amount"].typeText("12.34")
        XCTAssertEqual(app.buttons["quickEntry.save"].label, "保存账目")
        app.typeKey(.return, modifierFlags: .command)
        XCTAssertTrue(UITestSupport.waitForDisappearance(app.windows["Abacus 快速记账"], timeout: 20))
        let changed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            app.descendants(matching: .any)["overview.todayExpense"].label != before
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [changed], timeout: 15), .completed)
        UITestSupport.saveScreenshot(app, name: "p7-reduce-motion-keyboard-save")
        app.terminate()
    }
}

final class P7VisualMatrixUITests: XCTestCase {
    override func setUpWithError() throws { continueAfterFailure = false }

    @MainActor func testOnboardingAcrossThreeThemesAndThreeSizes() throws {
        for size in ["1440x900", "1280x800", "1024x700"] {
            let app = UITestSupport.launch(fixture: "p6Security", size: size)
            _ = UITestSupport.waitForRootWindow(app)
            let next = app.buttons["setup.next"], back = app.buttons["setup.back"]
            XCTAssertTrue(next.waitForExistence(timeout: 20)); next.click()
            app.secureTextFields["setup.password"].click(); app.secureTextFields["setup.password"].typeText("P7-fixture-password")
            app.secureTextFields["setup.confirm"].click(); app.secureTextFields["setup.confirm"].typeText("P7-fixture-password")
            next.click(); next.click()
            app.checkBoxes["security.recoveryConfirmed"].click(); next.click()
            for (title, themeID) in [("macOS 原生简洁", "systemNative"), ("温暖记账本", "warmLedger"), ("深色数据面板", "darkData")] {
                app.popUpButtons["setup.theme"].click(); app.menuItems[title].firstMatch.click()
                UITestSupport.saveScreenshot(app, name: "p7-setup-preferences-\(themeID)-\(size)")
                for step in ["recovery", "touchID", "password", "welcome"] {
                    back.click(); UITestSupport.saveScreenshot(app, name: "p7-setup-\(step)-\(themeID)-\(size)")
                }
                for _ in 0..<4 { next.click() }
                next.click(); UITestSupport.saveScreenshot(app, name: "p7-setup-budget-\(themeID)-\(size)")
                next.click()
                XCTAssertTrue(app.buttons["setup.create"].isHittable)
                UITestSupport.saveScreenshot(app, name: "p7-setup-finish-\(themeID)-\(size)")
                back.click(); back.click()
            }
            app.terminate()
        }
    }

    @MainActor func testAllPagesAndQuickEntryAcrossThreeThemesAndThreeSizes() throws {
        let themes = [("macOS 原生简洁", "systemNative"), ("温暖记账本", "warmLedger"), ("深色数据面板", "darkData")]
        let routes = [("overview", "overview.content"), ("ledger", "ledger.content"), ("budgets", "budgets.content"),
                      ("savings", "savings.content"), ("statistics", "statistics.content"), ("categories", "categories.content"),
                      ("recurring", "recurring.content"), ("trash", "trash.page"), ("settings", "settings.root")]
        for size in ["1440x900", "1280x800", "1024x700"] {
            let app = UITestSupport.launch(fixture: "demo", size: size)
            let window = UITestSupport.waitForRootWindow(app)
            let parts = size.split(separator: "x").map { CGFloat(Double($0)!) }
            let frame = UITestSupport.waitForWindowFrame(window, width: parts[0], height: parts[1], heightSlack: size == "1440x900" ? 25 : 0)
            XCTAssertLessThanOrEqual(abs(frame.width - parts[0]), 2)
            XCTAssertGreaterThanOrEqual(frame.height, parts[1] - (size == "1440x900" ? 27 : 2))
            var addFrames: [CGRect] = []
            for (title, themeID) in themes + [("macOS 原生简洁", "systemNativeReturned")] {
                let picker = app.popUpButtons["sidebar.theme"]
                XCTAssertTrue(picker.waitForExistence(timeout: 20)); picker.click()
                app.menuItems[title].firstMatch.click()
                for (route, anchor) in routes {
                    let item = app.descendants(matching: .any)["sidebar." + route]
                    XCTAssertTrue(item.waitForExistence(timeout: 20)); item.click()
                    XCTAssertTrue(app.descendants(matching: .any)[anchor].waitForExistence(timeout: 25), "\(route), \(themeID), \(size)")
                    UITestSupport.saveScreenshot(app, name: "p7-\(route)-\(themeID)-\(size)", measuredSize: frame)
                    if route == "overview" { addFrames.append(app.buttons["overview.addEntry"].frame) }
                }
                app.descendants(matching: .any)["sidebar.overview"].click()
                app.buttons["overview.addEntry"].click()
                XCTAssertTrue(app.textFields["quickEntry.amount"].waitForExistence(timeout: 20))
                let save = app.buttons["quickEntry.save"]
                XCTAssertTrue(save.waitForExistence(timeout: 20)); XCTAssertTrue(save.isHittable)
                UITestSupport.saveScreenshot(app, name: "p7-quick-entry-\(themeID)-\(size)", measuredSize: frame)
                app.typeKey(.escape, modifierFlags: [])
            }
            XCTAssertEqual(addFrames.count, 4)
            for rect in addFrames.dropFirst() {
                XCTAssertLessThanOrEqual(abs(rect.minX - addFrames[0].minX), 2)
                XCTAssertLessThanOrEqual(abs(rect.width - addFrames[0].width), 2)
            }
            app.terminate()
        }
    }
}
/// Runs separately against the unpacked Release app via a copied xctestrun.
/// The ordinary full regression uses the isolated DEBUG fixtures above.
final class P7ReleaseUITests: XCTestCase {
    @MainActor func testPackagedReleaseIgnoresFixturesAndKeepsRunningAfterClose() throws {
        guard ProcessInfo.processInfo.environment["ABACUS_P7_RELEASE_ACCEPTANCE"] == "1" else {
            throw XCTSkip("Release package acceptance is a separate run")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchEnvironment = ["ABACUS_UI_FIXTURE": "demo", "ABACUS_P7_SYSTEM_PROBE": "1", "ABACUS_P7_DIAGNOSTICS": "1"]
        app.launch(); app.activate()
        _ = UITestSupport.waitForRootWindow(app)
        // This acceptance machine has no production ledger; do not create one.
        XCTAssertTrue(app.descendants(matching: .any)["setup.root"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.descendants(matching: .any)["overview.content"].exists)
        XCTAssertFalse(app.buttons["p7.systemProbe"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["diagnostics.policy"].exists)
        UITestSupport.saveScreenshot(app, name: "p7-packaged-release-native-start")
        app.typeKey("w", modifierFlags: .command)
        XCTAssertNotEqual(app.state, .notRunning)
        let finder = XCUIApplication(bundleIdentifier: "com.apple.finder")
        finder.activate(); finder.typeKey("k", modifierFlags: [.option, .command])
        XCTAssertTrue(app.windows["Abacus 快速记账"].waitForExistence(timeout: 20))
        XCTAssertTrue(app.staticTexts["请在 Abacus 主窗口完成账本设置"].exists)
        XCTAssertFalse(app.textFields["quickEntry.amount"].exists)
        UITestSupport.saveScreenshot(app, name: "p7-packaged-release-setup-required")
        app.typeKey("q", modifierFlags: .command)
        let stopped = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in app.state == .notRunning }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [stopped], timeout: 15), .completed)
    }
}
#endif
