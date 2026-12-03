import XCTest

@MainActor final class BoardUITests: XCTestCase {
    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["--fixtures", "--steady-terminal-cursor"]
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Workspaces"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t42"].waitForExistence(timeout: 5))
        return app
    }
    private func element(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)[id].firstMatch
    }
    /// Opens t42's terminal with the keys and message box shown, whatever an earlier run left behind.
    @discardableResult private func openTerminal(_ app: XCUIApplication) -> XCUIElement {
        app.buttons["board-task-1111222233334444-t42"].tap()
        XCTAssertTrue(app.buttons["board-terminal-picker"].waitForExistence(timeout: 5))
        let show = app.buttons["terminal-input-show"]
        if show.waitForExistence(timeout: 2) { show.tap() }
        let esc = app.buttons["terminal-key-esc"]
        XCTAssertTrue(esc.waitForExistence(timeout: 3))
        wait(for: esc, "isEnabled == true")
        return element(app, "terminal.surface")
    }
    private func wait(for element: XCUIElement, _ format: String, timeout: TimeInterval = 5) {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: format), object: element)
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: timeout), .completed, format)
    }
    private func reveal(_ element: XCUIElement, in app: XCUIApplication) {
        for _ in 0..<10 where !element.isHittable { app.collectionViews.firstMatch.swipeUp(velocity: .slow) }
        XCTAssertTrue(element.isHittable)
    }

    func testTwoTabsAndTheWorkspacesBar() {
        let app = launch()
        XCTAssertEqual(app.tabBars.buttons.count, 2)
        XCTAssertTrue(app.tabBars.buttons["Merge"].exists)
        XCTAssertFalse(app.tabBars.buttons["Needs you"].exists)
        XCTAssertTrue(app.buttons["board-mac-settings"].exists)
        XCTAssertEqual(app.buttons["board-inbox"].value as? String, "6", "One count for every need in the snapshot")
        let title = app.buttons["board-project-switcher"]
        XCTAssertTrue(title.label.contains("All projects"))
        XCTAssertTrue((title.value as? String ?? "").contains("Connected · Fixture Mac"))
        XCTAssertTrue(app.searchFields["Search workspaces and terminals"].exists)
    }

    func testOneListFilteredLocallyByProjectAndSearch() {
        let app = launch()
        XCTAssertTrue(app.buttons["board-task-aaaabbbbccccdddd-t42"].exists, "Every project shares one list")
        XCTAssertFalse(app.buttons["board-task-1111222233334444-t43"].exists, "A guest has no row of its own")
        for project in ["1111222233334444", "aaaabbbbccccdddd"] {
            let main = app.buttons["board-task-\(project)-root"]
            reveal(main, in: app)
            XCTAssertTrue(main.label.hasPrefix("Default"), "A Default row follows the timed rows when it has no time")
        }
        app.collectionViews.firstMatch.swipeDown(velocity: .fast)
        let title = app.buttons["board-project-switcher"]
        title.tap(); app.buttons["board-switch-aaaabbbbccccdddd"].tap()
        XCTAssertTrue(title.label.contains("Fixture Beta"))
        XCTAssertTrue(app.buttons["board-task-aaaabbbbccccdddd-t42"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["board-task-1111222233334444-t42"].exists)
        XCTAssertEqual(app.buttons["board-inbox"].value as? String, "6", "The filter keeps the all-projects subscription")
        title.tap(); app.buttons["board-switch-all"].tap()
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t42"].waitForExistence(timeout: 3))
        let search = app.searchFields["Search workspaces and terminals"]
        search.tap(); search.typeText("UNSUPPORTED")
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t48"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["board-task-1111222233334444-t42"].exists)
    }

    func testRowOpensItsMainTerminalWithHeaderAndMenu() {
        let app = launch()
        app.buttons["board-task-1111222233334444-t42"].tap()
        let picker = app.buttons["board-terminal-picker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 5))
        XCTAssertEqual(picker.value as? String, "Shared fixture workspace")
        XCTAssertEqual(element(app, "board-terminal-title").label, "t42")
        let subtitle = element(app, "board-terminal-subtitle").label
        XCTAssertTrue(subtitle.contains("Shared fixture workspace") && subtitle.contains("Waiting"), subtitle)
        XCTAssertFalse(app.tabBars.firstMatch.isHittable)
        XCTAssertTrue(app.buttons["board-terminal-back"].label.contains("5"))
        XCTAssertTrue(element(app, "terminal.surface").waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Tap terminal to type"].exists, "The header subtitle carries the status now")
        picker.tap()
        let owner = element(app, "board-terminal-1111222233334444-t42")
        let guest = element(app, "board-terminal-1111222233334444-t43")
        XCTAssertTrue(guest.waitForExistence(timeout: 3))
        XCTAssertTrue(owner.isSelected, "The open terminal carries the checkmark")
        XCTAssertFalse(guest.isSelected)
        XCTAssertEqual(owner.label, "Shared fixture workspace")
        XCTAssertTrue(element(app, "board-terminal-details").exists)
        guest.tap()
        XCTAssertEqual(picker.value as? String, "Fixture guest")
        picker.tap(); element(app, "board-terminal-details").tap()
        XCTAssertTrue(app.navigationBars["Shared fixture workspace"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.tabBars.firstMatch.isHittable, "Workspace details open inside the terminal's navigation")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(picker.waitForExistence(timeout: 3))
        app.buttons["board-terminal-back"].tap()
        XCTAssertTrue(app.buttons["board-task-1111222233334444-t42"].waitForExistence(timeout: 3))
    }

    func testRowWithoutTerminalOpensStatusAndLongPressKeepsDetails() {
        let app = launch()
        let review = app.buttons["board-task-1111222233334444-t45"]
        reveal(review, in: app); review.tap()
        XCTAssertTrue(app.navigationBars["Fixture review"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["board-terminal-picker"].exists)
        XCTAssertTrue(app.tabBars.firstMatch.isHittable)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        let workspace = app.buttons["board-task-1111222233334444-t42"]
        XCTAssertTrue(workspace.waitForExistence(timeout: 3))
        workspace.press(forDuration: 1)
        XCTAssertTrue(app.buttons["Workspace details"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Copy branch"].exists)
        app.buttons["Workspace details"].tap()
        XCTAssertTrue(app.navigationBars["Shared fixture workspace"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Allow the fixture adapter to read the selected file?"].exists)
    }

    func testSavedWorkspaceOpensItsSavedScreen() {
        let app = launch()
        let saved = app.buttons["board-task-1111222233334444-t50"]
        reveal(saved, in: app); saved.tap()
        XCTAssertTrue(app.staticTexts["Saved screen"].waitForExistence(timeout: 5))
        let surface = element(app, "terminal.surface")
        XCTAssertTrue(surface.waitForExistence(timeout: 5))
        XCTAssertEqual(surface.value as? String, "Read-only")
        XCTAssertFalse(app.segmentedControls.buttons["Type"].exists)
        XCTAssertFalse(app.buttons["terminal-key-esc"].exists, "A saved screen shows no input area")
        XCTAssertFalse(app.buttons["terminal-input-show"].exists, "and no show button")
    }

    func testTappingTheTerminalLeavesControlAndTheKeyboardKeyTakesIt() {
        let app = launch()
        let surface = openTerminal(app)
        XCTAssertEqual(element(app, "terminal-message").placeholderValue, "Message t42")
        surface.tap()
        Thread.sleep(forTimeInterval: 1)
        XCTAssertFalse(app.keyboards.firstMatch.exists, "A tap doesn't raise the keyboard")
        XCTAssertEqual(surface.value as? String, "Watching", "A tap doesn't take control")
        app.buttons["terminal-key-keyboard"].tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        wait(for: surface, "value == 'You have control'")
        app.keyboards.keys["x"].tap()
        let ctrl = app.buttons["terminal-key-ctrl"]
        ctrl.tap(); XCTAssertEqual(ctrl.value as? String, "On")
        ctrl.tap(); XCTAssertEqual(ctrl.value as? String, "Off")
        XCTAssertEqual(surface.value as? String, "You have control", "Typing on the system keyboard keeps control")
    }

    func testHideReleasesControlKeepsTheDraftAndShowDoesNotTakeControl() {
        let app = launch()
        let surface = openTerminal(app)
        let message = element(app, "terminal-message")
        message.tap(); message.typeText("Keychain.")
        app.buttons["terminal-key-keyboard"].tap()
        wait(for: surface, "value == 'You have control'")
        let hide = app.buttons["terminal-input-hide"]
        XCTAssertTrue(hide.isHittable)
        app.buttons["terminal-input-hide"].tap()
        let show = app.buttons["terminal-input-show"]
        XCTAssertTrue(show.waitForExistence(timeout: 3))
        wait(for: app.keyboards.firstMatch, "exists == false")
        XCTAssertFalse(app.buttons["terminal-key-esc"].exists)
        XCTAssertFalse(message.exists)
        XCTAssertEqual(surface.value as? String, "Watching", "Hiding gives control back at once")
        show.tap()
        XCTAssertTrue(app.buttons["terminal-key-esc"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.keyboards.firstMatch.exists)
        XCTAssertEqual(surface.value as? String, "Watching", "Showing doesn't take control")
        XCTAssertEqual(message.value as? String, "Keychain.", "Hiding keeps the draft")
    }

    /// Sample mode has no input replies, so a key or Send takes control, fails, says why and keeps the text.
    func testKeysAndSendTakeControlAndAFailedSendKeepsTheText() {
        let app = launch()
        let surface = openTerminal(app)
        let line = element(app, "terminal-input-message")
        XCTAssertFalse(line.exists)
        let send = app.buttons["terminal-send"]
        XCTAssertFalse(send.isEnabled, "Send needs text")
        app.buttons["terminal-key-esc"].tap()
        XCTAssertTrue(line.waitForExistence(timeout: 5), "Esc took control, then its input was refused")
        XCTAssertEqual(surface.value as? String, "Watching")
        let message = element(app, "terminal-message")
        message.tap(); message.typeText("   ")
        XCTAssertFalse(send.isEnabled, "Whitespace can't be sent")
        message.typeText("Keychain.")
        XCTAssertTrue(send.isEnabled)
        send.tap()
        wait(for: send, "isEnabled == true")
        XCTAssertTrue(line.exists)
        XCTAssertEqual(message.value as? String, "   Keychain.", "A failed send keeps the text")
    }

    func testHiddenChoiceSurvivesRelaunch() {
        var app = launch()
        openTerminal(app)
        app.buttons["terminal-input-hide"].tap()
        XCTAssertTrue(app.buttons["terminal-input-show"].waitForExistence(timeout: 3))
        app.terminate()
        app = launch()
        app.buttons["board-task-1111222233334444-t42"].tap()
        let show = app.buttons["terminal-input-show"]
        XCTAssertTrue(show.waitForExistence(timeout: 5), "The hidden choice is remembered")
        XCTAssertFalse(app.buttons["terminal-key-esc"].exists)
        show.tap()
        XCTAssertTrue(app.buttons["terminal-key-esc"].waitForExistence(timeout: 3))
    }

    func testInboxListsNeedsOldestFirstAndOpensTheirStatus() {
        let app = launch()
        app.buttons["board-inbox"].tap()
        XCTAssertTrue(app.navigationBars["Needs you"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.navigationBars["Needs you"].buttons["Workspaces"].exists)
        XCTAssertTrue(app.staticTexts["All projects · oldest first"].exists)
        let oldest = app.buttons["need-1111222233334444-need:t48:1"]
        let guest = app.buttons["need-1111222233334444-need:t43:1"]
        XCTAssertTrue(oldest.waitForExistence(timeout: 3))
        reveal(guest, in: app)
        XCTAssertLessThan(oldest.frame.minY, guest.frame.minY)
        guest.tap()
        XCTAssertTrue(app.navigationBars["Shared fixture workspace"].waitForExistence(timeout: 5))
        app.buttons["Allow the fixture adapter to read the selected file?"].tap()
        XCTAssertTrue(app.navigationBars["Permission"].waitForExistence(timeout: 3))
    }

    /// Captures the flow in the simulator's appearance; unit captures and the check cover the other one.
    func testCaptureWorkspacesFlow() {
        let app = launch()
        capture("workspaces")
        app.buttons["board-project-switcher"].tap(); capture("workspaces-filter-menu")
        app.buttons["board-switch-1111222233334444"].tap(); capture("workspaces-alpha")
        app.buttons["board-inbox"].tap()
        XCTAssertTrue(app.navigationBars["Needs you"].waitForExistence(timeout: 5))
        capture("inbox")
        app.navigationBars["Needs you"].buttons.element(boundBy: 0).tap()
        openTerminal(app)
        let picker = app.buttons["board-terminal-picker"]
        capture("terminal")
        picker.tap()
        XCTAssertTrue(element(app, "board-terminal-details").waitForExistence(timeout: 3))
        capture("terminal-menu")
        element(app, "board-terminal-details").tap()
        XCTAssertTrue(app.navigationBars["Shared fixture workspace"].waitForExistence(timeout: 5))
        capture("terminal-details")
    }

    /// Captures the keys and message box shown, scrolled to the end, and hidden.
    func testCaptureTerminalInput() {
        let app = launch()
        openTerminal(app)
        let message = element(app, "terminal-message")
        message.tap(); message.typeText("Keychain. Keep the file store for tests only.")
        app.buttons["terminal-key-keyboard"].tap()
        wait(for: element(app, "terminal.surface"), "value == 'You have control'")
        app.buttons["terminal-input-hide"].tap()
        XCTAssertTrue(app.buttons["terminal-input-show"].waitForExistence(timeout: 3))
        app.buttons["terminal-input-show"].tap()
        XCTAssertTrue(app.buttons["terminal-key-esc"].waitForExistence(timeout: 3))
        capture("terminal-input")
        app.buttons["terminal-key-esc"].swipeLeft(velocity: .fast)
        XCTAssertTrue(app.buttons["terminal-input-hide"].isHittable, "The hide button stays in view while the keys scroll")
        capture("terminal-input-scrolled")
        app.buttons["terminal-input-hide"].tap()
        XCTAssertTrue(app.buttons["terminal-input-show"].waitForExistence(timeout: 3))
        capture("terminal-input-hidden")
        app.buttons["terminal-input-show"].tap()
    }

    private func capture(_ name: String) {
        Thread.sleep(forTimeInterval: 1)
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
    }
}
