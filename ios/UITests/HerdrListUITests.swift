import XCTest

@MainActor final class HerdrListUITests: XCTestCase {
    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["--fixtures", "--steady-terminal-cursor"]
        app.launch()
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t42"].waitForExistence(timeout: 10))
        return app
    }

    func testAttentionSectionsAndChatTitle() {
        let app = launch()
        let needs = app.staticTexts["Needs you"].firstMatch
        XCTAssertTrue(needs.exists)
        let row = app.buttons["board-task-1111222233334444-t42"]
        XCTAssertTrue(row.label.contains("Fix lease expiry"), row.label)
        XCTAssertLessThan(needs.frame.minY, row.frame.minY)
        let rest = app.staticTexts["Everything else"]
        for _ in 0..<6 where !rest.isHittable { app.collectionViews.firstMatch.swipeUp(velocity: .slow) }
        XCTAssertTrue(rest.isHittable)
        app.buttons["board-project-switcher"].tap()
        app.buttons["board-switch-aaaabbbbccccdddd"].tap()
        XCTAssertTrue(app.buttons["board-task-aaaabbbbccccdddd-t42"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.staticTexts["Everything else"].exists)
        XCTAssertFalse(app.staticTexts["Needs you"].exists)
    }

    func testSearchWorkspacesThenTerminalsAndOpenTheSelectedGuest() {
        let app = launch()
        let search = app.searchFields["Search workspaces and terminals"]
        XCTAssertTrue(search.exists)
        search.tap(); search.typeText("t42")
        let guest = app.buttons["board-search-terminal-1111222233334444-t43"]
        let workspace = app.buttons["board-task-1111222233334444-t42"]
        XCTAssertTrue(workspace.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["board-search-terminal-1111222233334444-t42"].exists)
        XCTAssertFalse(app.staticTexts["Everything else"].exists)
        let terminals = app.staticTexts["Terminals"]
        XCTAssertLessThan(workspace.frame.minY, terminals.frame.minY)
        for _ in 0..<10 where !guest.isHittable { app.collectionViews.firstMatch.swipeUp(velocity: .slow) }
        XCTAssertTrue(guest.isHittable)
        XCTAssertTrue(guest.label.contains("Needs you · t42 · Fixture Alpha"), guest.label)
        XCTAssertLessThan(terminals.frame.minY, guest.frame.minY)
        guest.tap()
        let picker = app.buttons["board-terminal-picker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 5))
        XCTAssertEqual(picker.value as? String, "Fixture guest")
        picker.tap()
        let selected = app.descendants(matching: .any)["board-terminal-1111222233334444-t43"].firstMatch
        XCTAssertTrue(selected.waitForExistence(timeout: 3))
        XCTAssertTrue(selected.isSelected)
    }

    func testTerminalOnlySearchAndNoResults() {
        let app = launch()
        let search = app.searchFields["Search workspaces and terminals"]
        search.tap(); search.typeText("guest")
        XCTAssertTrue(app.buttons["board-search-terminal-1111222233334444-t43"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["board-task-1111222233334444-t42"].exists)
        search.buttons["Clear text"].tap(); search.typeText("does-not-exist")
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label BEGINSWITH 'No Results'")).firstMatch.waitForExistence(timeout: 3))
        XCTAssertFalse(app.staticTexts["Terminals"].exists)
    }
}
