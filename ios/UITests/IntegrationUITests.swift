import XCTest

@MainActor final class IntegrationUITests: XCTestCase {
    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["--fixtures", "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"]
        app.launch()
        XCTAssertTrue(app.buttons["board-mac-settings"].waitForExistence(timeout: 10))
        XCTAssertTrue((app.buttons["board-project-switcher"].value as? String ?? "").hasPrefix("Sample data"))
        return app
    }

    private func capture(_ name: String) {
        FileHandle.standardOutput.write(Data("I4_CAPTURE \(name)\n".utf8))
        Thread.sleep(forTimeInterval: 4)
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name; attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testIntegratedAreasLight() { areas("Light") }
    func testIntegratedAreasDark() { areas("Dark") }

    func testProjectFilterAndNeedEntry() {
        let app = XCUIApplication(); app.launchArguments = ["--fixtures"]; app.launch()
        let filter = app.buttons["board-project-switcher"]
        XCTAssertTrue(filter.waitForExistence(timeout: 10)); filter.tap()
        app.buttons["board-switch-1111222233334444"].tap()
        XCTAssertTrue(filter.label.contains("Fixture Alpha"))
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t42"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["board-task-aaaabbbbccccdddd-t42"].exists)
        app.buttons["board-inbox"].tap()
        let permission = app.buttons["need-1111222233334444-need:t43:1"]
        XCTAssertTrue(permission.waitForExistence(timeout: 5))
        for _ in 0..<6 where !permission.isHittable { app.swipeUp() }
        XCTAssertTrue(permission.isHittable); permission.tap()
        XCTAssertTrue(app.navigationBars["Shared fixture workspace"].waitForExistence(timeout: 5))
        let prompt = app.buttons["Allow the fixture adapter to read the selected file?"]
        XCTAssertTrue(prompt.waitForExistence(timeout: 5)); prompt.tap()
        XCTAssertTrue(app.navigationBars["Permission"].waitForExistence(timeout: 5))
    }

    private func areas(_ appearance: String) {
        let app = launch()
        let name = appearance.lowercased()
        XCTAssertEqual(app.tabBars.buttons.count, 2)
        XCTAssertTrue(app.tabBars.buttons["Workspaces"].exists)
        XCTAssertTrue(app.tabBars.buttons["Merge"].exists)
        XCTAssertTrue((app.buttons["board-project-switcher"].value as? String ?? "").contains("Fixture Mac"))
        capture("workspaces-\(name)-large")
        app.buttons["board-inbox"].tap()
        XCTAssertTrue(app.navigationBars["Needs you"].waitForExistence(timeout: 5))
        capture("inbox-\(name)-large")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        app.tabBars.buttons["Merge"].tap()
        XCTAssertTrue(app.navigationBars["Merge"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["mac-settings"].label.contains("Fixture Mac"))
        app.swipeUp()
        capture("merge-\(name)-large")
        app.tabBars.buttons["Workspaces"].tap()
        let saved = app.buttons["board-task-1111222233334444-t50"]
        for _ in 0..<14 where !saved.isHittable { app.collectionViews.firstMatch.swipeUp(velocity: .slow) }
        XCTAssertTrue(saved.isHittable)
        saved.tap()
        XCTAssertTrue(app.staticTexts["Saved screen"].waitForExistence(timeout: 8))
        XCTAssertFalse(app.tabBars.firstMatch.isHittable)
        capture("terminal-\(name)-large")
        XCTAssertFalse(app.segmentedControls.buttons["Type"].exists)
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.staticTexts["Saved screen"].waitForExistence(timeout: 8))
        XCTAssertFalse(app.buttons["Control for next key"].exists)
        app.buttons["board-terminal-back"].tap()
        XCTAssertTrue(app.tabBars.buttons["Workspaces"].waitForExistence(timeout: 5))
        app.buttons["board-mac-settings"].tap()
        let foregroundOnly = app.staticTexts["New alerts require Treadle to be open on your iPhone."]
        for _ in 0..<6 where !foregroundOnly.exists { app.swipeUp() }
        XCTAssertTrue(foregroundOnly.exists)
        app.buttons["Done"].tap()
    }
}
