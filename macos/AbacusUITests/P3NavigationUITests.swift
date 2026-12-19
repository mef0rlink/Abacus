#if canImport(XCTest)
import XCTest

/// P3 navigation / motion UI tests: rapid route switching always settles on the
/// last route, and the app stays operable with the Reduce Motion override.
final class P3NavigationUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testRapidRouteSwitchingEndsCorrectly() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)

        for id in [
            "sidebar.budgets",
            "sidebar.categories",
            "sidebar.ledger",
            "sidebar.overview",
            "sidebar.budgets",
        ] {
            let element = app.descendants(matching: .any)[id]
            XCTAssertTrue(element.waitForExistence(timeout: 20), "\(id) missing")
            element.click()
        }

        XCTAssertTrue(
            app.descendants(matching: .any)["budgets.content"].waitForExistence(timeout: 20),
            "rapid switching did not settle on the budgets route"
        )
    }

    @MainActor
    func testAllRoutesRenderStableContainers() throws {
        let app = UITestSupport.launch(fixture: "demo")
        _ = UITestSupport.waitForRootWindow(app)

        XCTAssertTrue(app.descendants(matching: .any)["overview.content"].waitForExistence(timeout: 30))

        let routes: [(nav: String, content: String)] = [
            ("sidebar.ledger", "ledger.content"),
            ("sidebar.budgets", "budgets.content"),
            ("sidebar.categories", "categories.content"),
            ("sidebar.overview", "overview.content"),
        ]
        for route in routes {
            let nav = app.descendants(matching: .any)[route.nav]
            XCTAssertTrue(nav.waitForExistence(timeout: 20))
            nav.click()
            XCTAssertTrue(
                app.descendants(matching: .any)[route.content].waitForExistence(timeout: 30),
                "\(route.content) did not render"
            )
        }
    }

    @MainActor
    func testReduceMotionOverrideStillNavigates() throws {
        let app = UITestSupport.launch(fixture: "demo", reduceMotion: true, disableAnimation: false)
        _ = UITestSupport.waitForRootWindow(app)

        let budgetsNav = app.descendants(matching: .any)["sidebar.budgets"]
        XCTAssertTrue(budgetsNav.waitForExistence(timeout: 30))
        budgetsNav.click()
        XCTAssertTrue(app.descendants(matching: .any)["budgets.content"].waitForExistence(timeout: 30))

        // The app remains operable and interactive under the reduced policy.
        let add = app.descendants(matching: .any)["overview.addEntry"]
        app.descendants(matching: .any)["sidebar.overview"].click()
        XCTAssertTrue(add.waitForExistence(timeout: 30))
    }
}
#endif
