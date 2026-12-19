#if canImport(XCTest)
import XCTest

/// P3 visual structure evidence: real XCUITest screenshots of the overview and
/// quick entry at the three frozen window sizes, plus the three themes. The PNGs
/// are attached to the test result (`.xcresult`) as keep-always `XCTAttachment`s
/// named `overview-1440x900.png`, `quick-entry-1440x900.png`, `theme-*.png` …;
/// the sandboxed UI runner never writes them to the repository or `/tmp`.
///
/// Every size screenshot is gated on an assertion over the *real* window frame
/// (`app.windows.firstMatch.frame`) measured just before capture: the DEBUG
/// fixture pins the window frame (SwiftUI `.defaultSize` alone lost to window
/// state restoration and produced three copies of one size).
final class P3ScreenshotUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testOverviewAndQuickEntryScreenshotsAcrossWindowSizes() throws {
        var measuredSizes: [String] = []

        for size in ["1440x900", "1280x800", "1024x700"] {
            let app = UITestSupport.launch(fixture: "demo", size: size)
            let window = UITestSupport.waitForRootWindow(app)

            XCTAssertTrue(
                app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 40),
                "overview did not render at \(size)"
            )
            let frame = assertWindowFrame(window, requested: size)
            measuredSizes.append("\(Int(frame.width.rounded()))x\(Int(frame.height.rounded()))")

            UITestSupport.saveScreenshot(app, name: "overview-\(size)", measuredSize: frame)
            let add = app.descendants(matching: .any)["overview.addEntry"]
            XCTAssertTrue(add.waitForExistence(timeout: 20))
            add.click()
            XCTAssertTrue(app.textFields["quickEntry.amount"].waitForExistence(timeout: 20))
            XCTAssertTrue(app.buttons["quickEntry.save"].waitForExistence(timeout: 20))
            UITestSupport.saveScreenshot(app, name: "quick-entry-\(size)", measuredSize: frame)

            app.typeKey(.escape, modifierFlags: [])
            app.terminate()
        }

        // The whole point of the fixture sizing is that the three runs are three
        // genuinely different windows, not three names for one restored frame.
        XCTAssertEqual(
            Set(measuredSizes).count, 3,
            "fixture window sizes collapsed to \(measuredSizes)"
        )
    }

    @MainActor
    func testThreeThemeScreenshots() throws {
        let app = UITestSupport.launch(fixture: "demo", size: "1280x800")
        let window = UITestSupport.waitForRootWindow(app)
        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 40))
        let frame = assertWindowFrame(window, requested: "1280x800")

        let themes: [(title: String, name: String)] = [
            ("macOS 原生简洁", "systemNative"),
            ("温暖记账本", "warmLedger"),
            ("深色数据面板", "darkData"),
        ]
        for theme in themes {
            selectTheme(theme.title, in: app)
            XCTAssertTrue(
                app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 20),
                "overview did not stay rendered for theme \(theme.name)"
            )
            UITestSupport.saveScreenshot(app, name: "theme-\(theme.name)", measuredSize: frame)
        }
        app.terminate()
    }

    /// Asserts the real window frame before any screenshot is taken.
    ///
    /// Width is expected to be exact (±2 pt). Height is exact (±2 pt) for sizes
    /// that fit the usable display; a request taller than the usable screen area
    /// (menu bar / Dock) is clamped *downward* by macOS, which is why `1440x900`
    /// on the 1440x900 acceptance display legitimately measures 875 pt. Only
    /// that one size carries the documented work-area shrink (`heightSlack`,
    /// ~25 pt) and only on the lower bound: the upper bound stays strict (+2 pt)
    /// so a window taller than requested is still a failure. All three measured
    /// sizes must remain mutually distinct.
    @MainActor
    private func assertWindowFrame(_ window: XCUIElement, requested size: String) -> CGRect {
        let parts = size.lowercased().split(separator: "x")
        let width = CGFloat(Double(parts.first ?? "") ?? 0)
        let height = CGFloat(Double(parts.last ?? "") ?? 0)
        XCTAssertGreaterThan(width, 0, "unparsable size \(size)")
        XCTAssertGreaterThan(height, 0, "unparsable size \(size)")

        // 1440x900 on the 1440x900 acceptance display is clamped downward by the
        // menu bar / Dock work area (900 -> ~875 pt); every other size is exact.
        let heightSlack: CGFloat = size == "1440x900" ? 25 : 0
        let frame = UITestSupport.waitForWindowFrame(
            window,
            width: width,
            height: height,
            heightSlack: heightSlack
        )

        XCTAssertLessThanOrEqual(
            abs(frame.width - width), 2,
            "\(size): real window width was \(frame.width) pt"
        )
        XCTAssertGreaterThanOrEqual(
            frame.height, height - heightSlack - 2,
            "\(size): real window height was \(frame.height) pt"
        )
        XCTAssertLessThanOrEqual(
            frame.height, height + 2,
            "\(size): real window height was \(frame.height) pt"
        )
        return frame
    }

    @MainActor
    private func selectTheme(_ title: String, in app: XCUIApplication) {
        let picker = app.popUpButtons["sidebar.theme"]
        if picker.waitForExistence(timeout: 15) {
            picker.click()
        } else {
            let fallback = app.descendants(matching: .any)["sidebar.theme"]
            XCTAssertTrue(fallback.waitForExistence(timeout: 15), "theme picker missing")
            fallback.click()
        }

        let item = app.menuItems[title].firstMatch
        if item.waitForExistence(timeout: 10) {
            item.click()
        } else {
            let button = app.buttons[title].firstMatch
            XCTAssertTrue(button.waitForExistence(timeout: 10), "theme option \(title) missing")
            button.click()
        }
    }
}
#endif
