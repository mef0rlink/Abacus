// P3 UI test entry point for the real Xcode UI test bundle.
//
// XCUITest needs the Xcode test host (`TEST_TARGET_NAME = Abacus`), so these
// tests are built and executed only by the Abacus Xcode scheme
// (`xcodebuild ... test`), never by SwiftPM.
//
// `XCUIApplication` is main-actor isolated under Swift 6, so test methods are
// annotated `@MainActor` instead of weakening concurrency checking.
#if canImport(XCTest)
import XCTest

/// Shared launch helpers for the P3 XCUITest suite.
enum UITestSupport {
    /// Launches the app against the DEBUG-only isolated fixture.
    @MainActor
    static func launch(
        fixture: String,
        size: String = "1280x800",
        reduceMotion: Bool = false,
        disableAnimation: Bool = true,
        extraEnvironment: [String: String] = [:]
    ) -> XCUIApplication {
        let app = XCUIApplication()
        var environment: [String: String] = [
            "ABACUS_UI_FIXTURE": fixture,
            "ABACUS_WINDOW_SIZE": size,
            "ABACUS_RESET_DEFAULTS": "1",
        ]
        if disableAnimation {
            environment["ABACUS_DISABLE_ANIMATION"] = "1"
        }
        if reduceMotion {
            environment["ABACUS_REDUCE_MOTION"] = "1"
        }
        environment.merge(extraEnvironment) { _, new in new }
        app.launchEnvironment = environment
        app.launch()
        // Foreground focus is not guaranteed across suites: in the full run the
        // smoke cases occasionally failed while a separate retry passed 2/2. An
        // explicit `activate()` brings the app to front without touching the
        // real interactions the assertions below exercise.
        app.activate()
        return app
    }

    @MainActor
    static func waitForRootWindow(_ app: XCUIApplication, timeout: TimeInterval = 40) -> XCUIElement {
        let window = app.windows.firstMatch
        XCTAssertTrue(window.waitForExistence(timeout: timeout), "root window did not appear")
        return window
    }

    /// Waits until `element` no longer exists (e.g. an alert button after the
    /// alert was dismissed). Kept as an explicit polling helper because macOS
    /// XCUITest does not expose `waitForNonExistence` on every runner.
    @MainActor
    static func waitForDisappearance(_ element: XCUIElement, timeout: TimeInterval = 10) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if !element.exists { return true }
            Thread.sleep(forTimeInterval: 0.1)
        }
        return !element.exists
    }

    /// Waits until the real window frame settles near the requested fixture size
    /// and returns the measured frame.
    ///
    /// `heightSlack` documents the downward system work-area tolerance only:
    /// macOS refuses to place a window taller than the usable screen area, so a
    /// 900 pt request on a 1440x900 display is legitimately clamped downward
    /// (menu bar / Dock). The lower bound is therefore
    /// `height - heightSlack - 2`; the upper bound stays strict (`height + 2`)
    /// because a window taller than requested is never expected. Width is
    /// expected to be exact; the caller still asserts the returned frame.
    @MainActor
    static func waitForWindowFrame(
        _ window: XCUIElement,
        width: CGFloat,
        height: CGFloat,
        heightSlack: CGFloat = 0,
        timeout: TimeInterval = 15
    ) -> CGRect {
        let deadline = Date().addingTimeInterval(timeout)
        var frame = window.frame
        while Date() < deadline {
            frame = window.frame
            if abs(frame.width - width) <= 2,
               frame.height >= height - heightSlack - 2,
               frame.height <= height + 2 {
                return frame
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
        return window.frame
    }

    /// Clicks a sidebar route and proves the navigation actually landed by
    /// waiting for that route's content container. The first click can land
    /// before the freshly launched window is key, so it retries the *real*
    /// interaction once instead of weakening the assertion.
    @MainActor
    static func clickSidebar(
        _ navIdentifier: String,
        in app: XCUIApplication,
        expecting contentIdentifier: String,
        timeout: TimeInterval = 30
    ) {
        let nav = app.descendants(matching: .any)[navIdentifier]
        XCTAssertTrue(nav.waitForExistence(timeout: timeout), "\(navIdentifier) missing")
        nav.click()
        if !app.descendants(matching: .any)[contentIdentifier].waitForExistence(timeout: 5) {
            nav.click()
        }
        XCTAssertTrue(
            app.descendants(matching: .any)[contentIdentifier].waitForExistence(timeout: timeout),
            "\(contentIdentifier) did not render after clicking \(navIdentifier)"
        )
    }

    @MainActor
    static func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    /// Repository root computed from this file's path (`AbacusUITests/...`).
    static var repositoryRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusUITests
            .deletingLastPathComponent() // repository root
    }

    /// Captures the real app window and stores it as an `XCTAttachment` on the
    /// current XCTest activity.
    ///
    /// The XCUITest runner is sandboxed and cannot write into the repository's
    /// `docs/` tree, and the hard-coded `/tmp` target was rejected as well. No
    /// file is written here: the PNG lives in the `.xcresult` bundle, is named
    /// with the original filename (`overview-1440x900.png`, …) and is kept with
    /// `.keepAlways` so Codex can export it from the result bundle.
    ///
    /// `measuredSize` is the frame actually asserted by the caller; it is
    /// recorded in the activity name so the evidence shows the real size rather
    /// than only the requested label.
    @MainActor
    static func saveScreenshot(_ app: XCUIApplication, name: String, measuredSize: CGRect? = nil) {
        let screenshot = app.windows.firstMatch.screenshot()
        let detail = measuredSize.map {
            " [actual \(Int($0.width.rounded()))x\(Int($0.height.rounded())) pt]"
        } ?? ""
        XCTContext.runActivity(named: "Screenshot \(name)\(detail)") { activity in
            let attachment = XCTAttachment(screenshot: screenshot)
            attachment.name = "\(name).png"
            attachment.lifetime = .keepAlways
            activity.add(attachment)
        }
    }
}

final class AbacusSmokeUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testAppLaunchesToRealRootWindow() throws {
        let app = UITestSupport.launch(fixture: "demo")
        let window = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(window.exists, "root window did not appear")

        // The P3 shell is a `NavigationSplitView`. Verify the real shell
        // through the controls it actually publishes: the sidebar overview
        // route, the overview detail, and the 记一笔 entry.
        let overviewRoute = app.descendants(matching: .any)["sidebar.overview"]
        XCTAssertTrue(overviewRoute.waitForExistence(timeout: 20), "sidebar overview route missing")
        XCTAssertTrue(
            app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 20),
            "overview detail did not render for the demo fixture"
        )

        let add = app.descendants(matching: .any)["overview.addEntry"]
        XCTAssertTrue(add.waitForExistence(timeout: 20), "overview 记一笔 entry missing")
        XCTAssertTrue(add.isEnabled, "overview 记一笔 entry is not enabled")

        // Real interaction: the entry point opens the quick-entry form, and
        // dismissing it returns to the overview.
        add.click()
        XCTAssertTrue(
            app.textFields["quickEntry.amount"].waitForExistence(timeout: 20),
            "记一笔 did not open the quick-entry form"
        )
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(add.waitForExistence(timeout: 20), "overview did not return after dismissing quick entry")
    }

    @MainActor
    func testLockedFixtureStillHidesFacts() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)
        // The demo fixture is unlocked on launch; lock via the sidebar and assert
        // the sensitive overview is replaced by the locked placeholder.
        let lock = app.descendants(matching: .any)["sidebar.lock"]
        XCTAssertTrue(lock.waitForExistence(timeout: 20))
        lock.click()
        XCTAssertTrue(app.descendants(matching: .any)["unlock.root"].waitForExistence(timeout: 20))
        XCTAssertFalse(app.descendants(matching: .any)["overview.addEntry"].exists)
    }
}
#endif
