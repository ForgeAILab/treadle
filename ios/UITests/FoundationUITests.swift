import XCTest

@MainActor
final class FoundationUITests: XCTestCase {
    func testAppIconOnHomeScreen() {
        let app = XCUIApplication()
        app.launch()
        XCUIDevice.shared.press(.home)
        let home = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let icons = home.icons.matching(identifier: "Treadle")
        for _ in 0..<3 {
            if icons.allElementsBoundByIndex.contains(where: { $0.isHittable }) { return }
            home.swipeLeft()
        }
        XCTFail(home.debugDescription)
    }

    private func scanSample(_ app: XCUIApplication) {
        XCTAssertTrue(app.navigationBars["Treadle"].waitForExistence(timeout: 10))
        let scan = app.buttons["Scan sample QR"]
        for _ in 0..<4 {
            if scan.exists && scan.isHittable { break }
            app.swipeUp()
        }
        XCTAssertTrue(scan.waitForExistence(timeout: 5)); scan.tap()
    }
    func testLaunch() {
        let app = XCUIApplication()
        app.launch()
        XCTAssertTrue(app.navigationBars["Treadle"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["Pair a Mac"].exists)
    }

    func testFixtureRowsControlsAndForget() {
        let app = XCUIApplication(); app.launchArguments = ["--fixtures"]; app.launch()
        let connection = app.buttons["board-project-switcher"]
        XCTAssertTrue(connection.waitForExistence(timeout: 10))
        XCTAssertEqual(connection.value as? String, "Sample data · Connected · Fixture Mac")
        app.buttons["board-mac-settings"].tap()
        app.swipeUp()
        app.buttons["Shared rows"].tap()
        XCTAssertTrue(app.navigationBars["Shared rows"].waitForExistence(timeout: 5))
        app.buttons["Retry"].tap(); XCTAssertTrue(app.staticTexts["Retries: 1"].exists)
        app.segmentedControls.buttons["Changes"].tap(); XCTAssertTrue(app.staticTexts["Selected: Changes"].exists)
        app.swipeUp()
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Shared fixture workspace")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5)); row.tap()
        XCTAssertTrue(app.navigationBars["Task status"].waitForExistence(timeout: 5))
        app.buttons["Done"].tap(); app.navigationBars.buttons.element(boundBy: 0).tap()
        app.swipeUp()
        let forget = app.buttons["forget-mac"]
        XCTAssertTrue(forget.isHittable); forget.tap()
        let confirm = app.buttons["forget-confirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5)); confirm.tap()
        XCTAssertTrue(app.buttons["Pair a Mac"].waitForExistence(timeout: 5))
    }

    func testScanPairsWithoutAnotherConfirmationAndOpensWork() {
        let app = XCUIApplication(); app.launchArguments = ["--fixtures", "--pairing-test"]; app.launch()
        scanSample(app)
        XCTAssertTrue(app.descendants(matching: .any)["pairing-connecting"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["https://100.101.102.103:57420"].exists)
        let loading = XCTAttachment(screenshot: app.screenshot()); loading.name = "pairing-connecting"; loading.lifetime = .keepAlways; add(loading)
        XCTAssertTrue(app.tabBars.buttons["Workspaces"].waitForExistence(timeout: 10))
        let connection = app.buttons["board-project-switcher"]
        XCTAssertTrue(connection.waitForExistence(timeout: 10))
        XCTAssertTrue((connection.value as? String ?? "").contains("Connected · "))
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t42"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Connect to this Mac"].exists)
        XCTAssertFalse(app.staticTexts["Confirm on your Mac"].exists)
        let connected = XCTAttachment(screenshot: app.screenshot()); connected.name = "pairing-connected"; connected.lifetime = .keepAlways; add(connected)
    }
    func testExpiredScanOffersRetryWithoutConnecting() {
        let app = XCUIApplication(); app.launchArguments = ["--fixtures", "--pairing-test", "--pairing-expired"]; app.launch()
        scanSample(app)
        XCTAssertTrue(app.descendants(matching: .any)["pairing-connecting"].firstMatch.waitForExistence(timeout: 5))
        let retry = app.buttons["Retry"]
        if !retry.waitForExistence(timeout: 5) {
            for _ in 0..<4 {
                if retry.exists && retry.isHittable { break }
                app.swipeUp()
            }
        }
        XCTAssertTrue(retry.waitForExistence(timeout: 5))
        XCTAssertFalse(app.tabBars.buttons["Workspaces"].exists)
        XCTAssertFalse(app.staticTexts["Connected"].exists)
        let error = XCTAttachment(screenshot: app.screenshot()); error.name = "pairing-expired"; error.lifetime = .keepAlways; add(error)
    }
    func testUnreachableMacDoesNotShowConnected() {
        let app = XCUIApplication(); app.launchArguments = ["--fixtures", "--offline"]; app.launch()
        XCTAssertTrue(app.buttons["board-mac-settings"].waitForExistence(timeout: 10))
        app.buttons["board-mac-settings"].tap()
        XCTAssertTrue(app.buttons["Retry"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.staticTexts["Connected"].exists)
        XCTAssertFalse(app.staticTexts["Nothing needs you"].exists)
    }
}
