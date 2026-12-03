import XCTest

@MainActor final class TerminalKeysUITests: XCTestCase {
    private func openTerminal(largeText: Bool = false) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["--fixtures", "--steady-terminal-cursor",
                               "-UIPreferredContentSizeCategoryName",
                               largeText ? "UICTContentSizeCategoryAccessibilityXXXL" : "UICTContentSizeCategoryL"]
        app.launch()
        let workspace = app.buttons["board-task-1111222233334444-t42"]
        XCTAssertTrue(workspace.waitForExistence(timeout: 10))
        workspace.tap()
        XCTAssertTrue(app.buttons["board-terminal-picker"].waitForExistence(timeout: 5))
        let show = app.buttons["terminal-input-show"]
        if show.waitForExistence(timeout: 1) { show.tap() }
        let esc = app.buttons["terminal-key-esc"]
        XCTAssertTrue(esc.waitForExistence(timeout: 5))
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "isEnabled == true"), object: esc)
        XCTAssertEqual(XCTWaiter().wait(for: [ready], timeout: 5), .completed)
        return app
    }

    private func element(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)[id].firstMatch
    }

    private func reveal(_ key: XCUIElement, in app: XCUIApplication) {
        let row = app.scrollViews["terminal-key-row"]
        for _ in 0..<12 where !key.isHittable {
            let bounds = row.frame
            // Start in a visible key outside the pad, which owns its drags.
            let start = row.buttons.allElementsBoundByIndex.last {
                $0.identifier != "terminal-key-arrows" && $0.isHittable && bounds.intersection($0.frame).width >= 16
            }
            guard let start else { break }
            let visible = bounds.intersection(start.frame)
            row.coordinate(withNormalizedOffset: CGVector(dx: (visible.midX - bounds.minX) / bounds.width, dy: 0.5))
                .press(forDuration: 0.05, thenDragTo: row.coordinate(withNormalizedOffset: CGVector(dx: 0.02, dy: 0.5)))
        }
        XCTAssertTrue(key.isHittable, key.identifier)
    }

    func testShiftTabTakesControlAndSends() {
        let app = openTerminal()
        XCTAssertEqual(element(app, "terminal.surface").value as? String, "Watching")
        app.buttons["terminal-key-shift-tab"].tap()
        XCTAssertTrue(element(app, "terminal-input-message").waitForExistence(timeout: 5),
                      "Sample mode refuses input after the key takes control")
        XCTAssertEqual(element(app, "terminal.surface").value as? String, "Watching")
    }

    func testControlCTakesControlAndSends() {
        let app = openTerminal()
        let interrupt = app.buttons["terminal-key-ctrl-c"]
        reveal(interrupt, in: app)
        interrupt.tap()
        XCTAssertTrue(element(app, "terminal-input-message").waitForExistence(timeout: 5))
        XCTAssertEqual(element(app, "terminal.surface").value as? String, "Watching")
    }

    func testPadTapSendsNothingAndDragSendsWithoutScrollingTheRow() {
        let app = openTerminal()
        let pad = app.buttons["terminal-key-arrows"]
        reveal(pad, in: app)
        XCTAssertEqual(pad.label, "Arrow keys")
        pad.tap()
        XCTAssertFalse(element(app, "terminal-input-message").exists)
        XCTAssertEqual(element(app, "terminal.surface").value as? String, "Watching")
        let original = pad.frame
        let start = pad.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: -50, dy: 0)))
        XCTAssertTrue(element(app, "terminal-input-message").waitForExistence(timeout: 5), "The pad sent arrow input")
        XCTAssertEqual(pad.frame.minX, original.minX, accuracy: 1, "Dragging the pad must not scroll its row")
        XCTAssertTrue(app.buttons["terminal-input-hide"].isHittable)
    }

    func testKeyOrderTargetsAndLargestTextCaptures() {
        for large in [false, true] {
            let app = openTerminal(largeText: large)
            let row = app.scrollViews["terminal-key-row"]
            let expected = ["keyboard", "esc", "shift-tab", "tab", "arrows", "ctrl-c", "ctrl", "opt", "enter", "paste"]
                .map { "terminal-key-\($0)" }
            XCTAssertEqual(row.buttons.allElementsBoundByIndex.map(\.identifier), expected)
            for id in expected {
                let key = app.buttons[id]
                XCTAssertGreaterThanOrEqual(key.frame.width + 0.01, 44, id)
                XCTAssertGreaterThanOrEqual(key.frame.height + 0.01, 44, id)
            }
            for id in ["up", "down", "left", "right"] { XCTAssertFalse(app.buttons["terminal-key-\(id)"].exists) }
            capture("terminal-keys-ui\(large ? "-largest-text" : "")")
            reveal(app.buttons["terminal-key-paste"], in: app)
            XCTAssertTrue(app.buttons["terminal-input-hide"].isHittable)
            capture("terminal-keys-ui\(large ? "-largest-text" : "")-scrolled")
            app.terminate()
        }
    }

    private func capture(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
    }
}
