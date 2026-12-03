import XCTest
import UIKit

@MainActor final class PhotoAttachUITests: XCTestCase {
    private func openTerminal(style: String = "Light", large: Bool = false, capture: Bool = false) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["--fixtures", "--photo-attach-fixture", "--steady-terminal-cursor",
                               "-UIPreferredContentSizeCategoryName",
                               large ? "UICTContentSizeCategoryAccessibilityXXXL" : "UICTContentSizeCategoryL"]
        if capture { app.launchArguments.append("--photo-attach-capture") }
        if capture && style == "Dark" { app.launchArguments.append("--photo-attach-dark") }
        app.launch()
        let workspace = app.buttons["board-task-1111222233334444-t42"]
        XCTAssertTrue(workspace.waitForExistence(timeout: 10)); workspace.tap()
        XCTAssertTrue(app.buttons["board-terminal-picker"].waitForExistence(timeout: 5))
        let show = app.buttons["terminal-input-show"]
        if show.waitForExistence(timeout: 1) { show.tap() }
        let send = app.buttons["terminal-send"]
        XCTAssertTrue(send.waitForExistence(timeout: 5))
        let live = XCTNSPredicateExpectation(predicate: NSPredicate(format: "isEnabled == true"), object: app.buttons["terminal-key-esc"])
        XCTAssertEqual(XCTWaiter().wait(for: [live], timeout: 5), .completed)
        return app
    }
    private func element(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)[id].firstMatch
    }
    private func pasteImage(_ app: XCUIApplication, count: Int) {
        let field = element(app, "terminal-message")
        field.tap(); field.press(forDuration: 1.2)
        let paste = app.buttons.matching(NSPredicate(format: "label == 'Paste' AND identifier != 'terminal-key-paste'")).firstMatch
        if paste.waitForExistence(timeout: 2) { paste.tap() }
        else {
            let menuPaste = app.menuItems["Paste"].firstMatch
            XCTAssertTrue(menuPaste.waitForExistence(timeout: 3)); menuPaste.tap()
        }
        XCTAssertTrue(element(app, "terminal-image-\(count)").waitForExistence(timeout: 5))
    }

    func testPasteTwoImagesAndSendThroughFixtureTransport() {
        let app = openTerminal()
        let field = element(app, "terminal-message")
        XCTAssertFalse(app.buttons["terminal-send"].isEnabled)
        pasteImage(app, count: 1)
        XCTAssertTrue(app.buttons["terminal-send"].isEnabled, "Images alone can be sent")
        pasteImage(app, count: 2)
        field.tap(); field.typeText("Signed out again.\nScreenshot attached.")
        app.buttons["terminal-send"].tap()
        let cleared = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element(app, "terminal-image-1"))
        XCTAssertEqual(XCTWaiter().wait(for: [cleared], timeout: 5), .completed,
                       "The fixture accepts only uploads followed by one paste with their paths and Return")
        XCTAssertFalse(app.buttons["terminal-send"].isEnabled)
        XCTAssertFalse(element(app, "terminal-input-message").exists)
    }

    func testPickerOpensAndCancels() {
        let app = openTerminal()
        app.buttons["terminal-photo"].tap()
        let cancel = app.buttons["Cancel"].firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 5)); cancel.tap()
        XCTAssertTrue(app.buttons["terminal-photo"].waitForExistence(timeout: 3))
    }

    func testFourImageLimitRemoveAndHideKeepDraft() {
        let app = openTerminal()
        for count in 1...4 { pasteImage(app, count: count) }
        XCTAssertFalse(app.buttons["terminal-photo"].isEnabled)
        let remove = app.buttons["terminal-remove-image-1"]
        XCTAssertGreaterThanOrEqual(remove.frame.width, 44)
        XCTAssertGreaterThanOrEqual(remove.frame.height, 44)
        remove.tap()
        XCTAssertTrue(app.buttons["terminal-photo"].isEnabled)
        app.buttons["terminal-input-hide"].tap()
        XCTAssertFalse(element(app, "terminal-image-1").exists)
        app.buttons["terminal-input-show"].tap()
        XCTAssertTrue(element(app, "terminal-image-3").waitForExistence(timeout: 3))
        XCTAssertFalse(element(app, "terminal-image-4").exists)
    }

    func testCaptureLightDarkAndLargestText() throws {
        for style in ["Light", "Dark"] {
            for large in [false, true] {
                let app = openTerminal(style: style, large: large, capture: true)
                let photo = app.buttons["terminal-photo"], remove = app.buttons["terminal-remove-image-1"]
                XCTAssertTrue(remove.waitForExistence(timeout: 5))
                for control in [photo, remove, app.buttons["terminal-dictate"], app.buttons["terminal-send"]] {
                    XCTAssertTrue(control.isHittable)
                    XCTAssertGreaterThanOrEqual(control.frame.width, 44)
                    XCTAssertGreaterThanOrEqual(control.frame.height, 44)
                    XCTAssertGreaterThanOrEqual(control.frame.minX, 0)
                    XCTAssertLessThanOrEqual(control.frame.maxX, app.frame.width)
                }
                let thumbnail = element(app, "terminal-image-1")
                XCTAssertEqual(thumbnail.frame.width, 52, accuracy: 1)
                XCTAssertEqual(thumbnail.frame.height, 76, accuracy: 1)
                XCTAssertTrue(thumbnail.label.hasPrefix("Image 1 of 1, "))
                let screen = XCUIScreen.main.screenshot()
                try assertAppearance(screen.image, dark: style == "Dark")
                let screenshot = XCTAttachment(screenshot: screen)
                screenshot.name = "photo-attach-\(style.lowercased())\(large ? "-largest-text" : "")"
                screenshot.lifetime = .keepAlways; add(screenshot)
                app.terminate()
            }
        }
    }

    private func assertAppearance(_ image: UIImage, dark: Bool) throws {
        let source = try XCTUnwrap(image.cgImage)
        // Blank status-bar background, away from the clock and Dynamic Island.
        let sample = try XCTUnwrap(source.cropping(to: CGRect(x: 8 * image.scale, y: 15 * image.scale, width: 1, height: 1)))
        var pixel = [UInt8](repeating: 0, count: 4)
        try pixel.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(data: buffer.baseAddress, width: 1, height: 1, bitsPerComponent: 8,
                                                bytesPerRow: 4, space: CGColorSpaceCreateDeviceRGB(),
                                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.draw(sample, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        }
        let brightness = pixel.prefix(3).map { Int($0) }.reduce(0, +) / 3
        if dark { XCTAssertLessThan(brightness, 64, "The dark capture must actually render dark") }
        else { XCTAssertGreaterThan(brightness, 200, "The light capture must actually render light") }
    }
}
