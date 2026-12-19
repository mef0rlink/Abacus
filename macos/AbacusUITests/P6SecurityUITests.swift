#if canImport(XCTest)
import XCTest
import AppKit

final class P6SecurityUITests: XCTestCase {
    @MainActor
    func testOnboardingRequiresRecoveryAndBothFallbacksUnlock() throws {
        continueAfterFailure = false
        let root = "/tmp/abacus-p6-ui-" + UUID().uuidString
        let app = UITestSupport.launch(fixture: "p6Security", extraEnvironment: ["ABACUS_P6_FIXTURE_ROOT": root])
        _ = UITestSupport.waitForRootWindow(app)
        capture(app, name: "p6-welcome")
        let next = app.buttons["setup.next"]
        XCTAssertTrue(next.waitForExistence(timeout: 20))
        next.click()
        let password = app.secureTextFields["setup.password"]
        XCTAssertTrue(password.waitForExistence(timeout: 20))
        password.click(); password.typeText("P6-test-password")
        let confirmation = app.secureTextFields["setup.confirm"]
        confirmation.click(); confirmation.typeText("P6-test-password")
        XCTAssertTrue(next.isEnabled)
        next.click()
        next.click()
        XCTAssertFalse(next.isEnabled)
        let keyElement = app.staticTexts["security.recoveryKey"]
        let recovery = (keyElement.value as? String) ?? keyElement.label
        XCTAssertGreaterThan(recovery.count, 58)
        app.checkBoxes["security.recoveryConfirmed"].click()
        next.click()
        next.click()
        next.click()
        let create = app.buttons["setup.create"]
        XCTAssertTrue(create.waitForExistence(timeout: 10))
        XCTAssertTrue(create.isEnabled)
        create.click()
        let lock = app.buttons["sidebar.lock"]
        XCTAssertTrue(lock.waitForExistence(timeout: 30))
        lock.click()
        let unlockPassword = app.secureTextFields["unlock.password"]
        XCTAssertTrue(unlockPassword.waitForExistence(timeout: 20))
        XCTAssertFalse(app.descendants(matching: .any)["overview.todayExpense"].exists)
        capture(app, name: "p6-locked")
        unlockPassword.click(); unlockPassword.typeText("wrong-password")
        app.buttons["unlock.submit"].click()
        XCTAssertTrue(app.staticTexts["unlock.error"].waitForExistence(timeout: 20))
        unlockPassword.click(); unlockPassword.typeText("P6-test-password")
        app.buttons["unlock.submit"].click()
        XCTAssertTrue(lock.waitForExistence(timeout: 30))
        lock.click()
        XCTAssertTrue(unlockPassword.waitForExistence(timeout: 20))
        app.radioButtons["恢复密钥"].click()
        let recoveryField = app.secureTextFields["unlock.recovery"]
        XCTAssertTrue(recoveryField.waitForExistence(timeout: 10))
        recoveryField.click(); recoveryField.typeText(recovery)
        app.buttons["unlock.submit"].click()
        XCTAssertTrue(lock.waitForExistence(timeout: 30))
        let settings = app.descendants(matching: .any)["sidebar.settings"]
        settings.click()
        XCTAssertTrue(app.buttons["settings.exportCSV"].waitForExistence(timeout: 20))
        capture(app, name: "p6-security-settings")
        let launchAuthentication = app.switches["settings.launchAuthentication"]
        XCTAssertTrue(launchAuthentication.waitForExistence(timeout: 20))
        XCTAssertEqual(launchAuthentication.value as? Int, 1)
        launchAuthentication.click()
        app.buttons["settings.saveLock"].click()
        XCTAssertTrue(app.staticTexts["settings.status"].waitForExistence(timeout: 20))
        XCTAssertEqual(launchAuthentication.value as? Int, 0)
        lock.click()
        XCTAssertTrue(unlockPassword.waitForExistence(timeout: 20))
        XCTAssertFalse(lock.exists)
        app.terminate()
        app.launch(); app.activate()
        XCTAssertTrue(lock.waitForExistence(timeout: 30), "cold launch must use explicitly authorized machine Keychain")
        settings.click()
        XCTAssertTrue(launchAuthentication.waitForExistence(timeout: 20))
        XCTAssertEqual(launchAuthentication.value as? Int, 0)
        launchAuthentication.click()
        app.buttons["settings.saveLock"].click()
        XCTAssertTrue(app.staticTexts["settings.status"].waitForExistence(timeout: 20))
        XCTAssertEqual(launchAuthentication.value as? Int, 1)
        app.terminate()
        app.launch(); app.activate()
        XCTAssertTrue(unlockPassword.waitForExistence(timeout: 30), "protected cold launch must remain locked")
        XCTAssertFalse(lock.exists)
        capture(app, name: "p6-protected-cold-start")
    }

    @MainActor
    func testAutomaticRelockOnReturnAndQuickEntryFallbacks() throws {
        continueAfterFailure = false
        let root = "/tmp/abacus-p6-ui-" + UUID().uuidString
        let app = UITestSupport.launch(fixture: "p6Security", extraEnvironment: ["ABACUS_P6_FIXTURE_ROOT": root])
        _ = UITestSupport.waitForRootWindow(app)
        let next = app.buttons["setup.next"]
        XCTAssertTrue(next.waitForExistence(timeout: 20)); next.click()
        app.secureTextFields["setup.password"].click(); app.secureTextFields["setup.password"].typeText("P6-resume-password")
        app.typeKey(.tab, modifierFlags: [])
        app.typeText("P6-resume-password")
        XCTAssertTrue(next.isEnabled)
        next.click(); next.click()
        let keyElement = app.staticTexts["security.recoveryKey"]
        let recovery = (keyElement.value as? String) ?? keyElement.label
        XCTAssertGreaterThan(recovery.count, 58)
        app.checkBoxes["security.recoveryConfirmed"].click()
        next.click(); next.click(); next.click()
        app.buttons["setup.create"].click()
        XCTAssertTrue(app.buttons["sidebar.lock"].waitForExistence(timeout: 30))
        app.descendants(matching: .any)["sidebar.settings"].click()
        let interval = app.popUpButtons["settings.autoLock"]
        XCTAssertTrue(interval.waitForExistence(timeout: 20)); interval.click()
        app.menuItems["立即"].firstMatch.click()
        app.buttons["settings.saveLock"].click()
        XCTAssertTrue(app.staticTexts["settings.status"].waitForExistence(timeout: 20))

        let finder = XCUIApplication(bundleIdentifier: "com.apple.finder")
        finder.activate()
        XCTAssertTrue(app.descendants(matching: .any)["unlock.root"].waitForExistence(timeout: 20))
        XCTAssertFalse(app.secureTextFields["unlock.password"].exists, "background mounting must leave the automatic request pending")
        XCTAssertFalse(app.descendants(matching: .any)["overview.todayExpense"].exists)
        app.activate()
        let password = app.secureTextFields["unlock.password"]
        XCTAssertTrue(password.waitForExistence(timeout: 20), "unavailable Touch ID must fall back on foreground presentation")
        password.click(); password.typeText("P6-resume-password")
        app.buttons["unlock.submit"].click()
        XCTAssertTrue(app.buttons["sidebar.lock"].waitForExistence(timeout: 30))

        // Close the main window and enter through the actual menu-bar item.
        // No draft is available before authentication.
        app.typeKey("w", modifierFlags: .command)
        finder.activate()
        let statusItem = app.descendants(matching: .statusItem).firstMatch
        statusItem.click()
        statusItem.menuItems["快速记账"].click()
        let panel = app.windows["Abacus 快速记账"]
        XCTAssertTrue(panel.waitForExistence(timeout: 20))
        XCTAssertTrue(panel.secureTextFields["unlock.password"].waitForExistence(timeout: 20))
        XCTAssertFalse(app.textFields["quickEntry.amount"].exists)
        panel.radioButtons["恢复密钥"].click()
        let recoveryField = panel.secureTextFields["unlock.recovery"]
        XCTAssertTrue(recoveryField.waitForExistence(timeout: 10))
        recoveryField.click(); recoveryField.typeText(recovery)
        panel.buttons["unlock.submit"].click()
        XCTAssertTrue(panel.textFields["quickEntry.amount"].waitForExistence(timeout: 30))
        capture(app, name: "unlock-resume-quick-entry-after-recovery")
        app.terminate()
    }

    @MainActor
    private func capture(_ app: XCUIApplication, name: String) {
        let attachment = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
#endif
