import SwiftUI
import UIKit
import XCTest
@testable import Treadle

@MainActor final class BoardTerminalContentTests: XCTestCase {
    override func setUp() async throws {
        UserDefaults.standard.removeObject(forKey: TerminalInputModel.hiddenKey)
    }

    func testSavedSurfaceRendersWithoutTypeControlsOrInputAndReleasesResources() async throws {
        let fixture = try TerminalFixture()
        let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let previous = scene.windows.first { $0.isKeyWindow }
        let window = UIWindow(windowScene: scene)
        let host = UIHostingController(rootView: AnyView(BoardTerminalContent(session: session, savedScreen: true)
            .environment(\.scenePhase, .active)))
        window.rootViewController = host; window.makeKeyAndVisible()
        defer { session.stop(); window.isHidden = true; previous?.makeKeyAndVisible() }
        await eventually { session.hasExport }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(containsPicker(window))
        XCTAssertFalse(containsTextInput(window), "A saved screen shows no input area")
        XCTAssertFalse(session.isTyping)
        XCTAssertEqual(session.renderer?.getTerminal().getLine(row: 0)?.translateToString(trimRight: true), "Treadle")
        session.renderer?.insertText("must not type")
        session.accessoryKey("esc")
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(fixture.requests.contains { $0.httpMethod == "POST" })
        XCTAssertTrue(fixture.sockets.allSatisfy { $0.sent.isEmpty })
        host.rootView = AnyView(EmptyView())
        await eventually { session.renderer == nil && fixture.sockets.allSatisfy(\.closed) }
    }

    func testTerminalTapNeverTakesControlAndTheKeyboardKeyDoes() async throws {
        let fixture = try TerminalFixture()
        fixture.acknowledgeResize = true
        let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let previous = scene.windows.first { $0.isKeyWindow }
        let window = UIWindow(windowScene: scene)
        let host = UIHostingController(rootView: BoardTerminalContent(session: session, savedScreen: false)
            .environment(\.scenePhase, .active))
        window.rootViewController = host; window.makeKeyAndVisible()
        defer { session.stop(); window.isHidden = true; previous?.makeKeyAndVisible() }
        await eventually { session.hasExport }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(containsPicker(window))
        XCTAssertTrue(containsTextInput(window), "The message box shows under a live terminal")
        let view = try XCTUnwrap(session.renderer)
        let viewport = try XCTUnwrap(view.superview as? TerminalViewport)
        XCTAssertFalse(viewport.gestureRecognizers?.contains { $0 is UITapGestureRecognizer } ?? false,
                       "Tapping the terminal no longer takes control")
        XCTAssertFalse(view.becomeFirstResponder())
        XCTAssertFalse(session.isTyping)
        await session.pressKey("esc")
        XCTAssertTrue(session.isTyping)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(view.isFirstResponder, "A key takes control without raising the keyboard")
        XCTAssertFalse(view.becomeFirstResponder(), "A tap on the terminal doesn't raise the keyboard")
        await session.showKeyboard()
        await eventually { session.renderer?.isFirstResponder == true }
        XCTAssertEqual(session.renderer?.getTerminal().getLine(row: 0)?.translateToString(trimRight: true), "Treadle")
        view.insertText("x")
        await eventually { fixture.sockets.contains { $0.sent.contains { $0.contains("\"input\"") && $0.contains("\"x\"") } } }
        session.controlArmed = true; view.insertText("c")
        await eventually { fixture.requests.filter { $0.url?.path.hasSuffix("/input") == true }.count == 2 }
        let input = try XCTUnwrap(fixture.requests.last { $0.url?.path.hasSuffix("/input") == true }?.httpBody)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: input) as? [String: Any])
        XCTAssertEqual(object["keys"] as? [String], ["ctrl-c"])
    }

    func testCaptureTerminalKeysInVerifiedLightDarkAndLargestText() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let previous = scene.windows.first { $0.isKeyWindow }
        for (style, size, name) in [(UIUserInterfaceStyle.light, DynamicTypeSize.large, "light"),
                                   (.dark, .large, "dark"), (.light, .accessibility5, "light-largest-text"),
                                   (.dark, .accessibility5, "dark-largest-text")] {
            let fixture = try TerminalFixture()
            let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal)
            let window = UIWindow(windowScene: scene)
            window.frame = scene.coordinateSpace.bounds
            window.overrideUserInterfaceStyle = style
            window.rootViewController = UIHostingController(rootView: NavigationStack {
                BoardTerminalContent(session: session, savedScreen: false, workspaceName: "t42")
                    .navigationTitle("Sample terminal").navigationBarTitleDisplayMode(.inline)
            }
                .environment(\.scenePhase, .active).environment(\.dynamicTypeSize, size)
                .preferredColorScheme(style == .dark ? .dark : .light))
            window.makeKeyAndVisible()
            defer {
                session.stop(); window.isHidden = true; window.rootViewController = nil; window.windowScene = nil
                previous?.makeKeyAndVisible()
            }
            await eventually { session.hasExport && self.arrowPad(in: window) != nil }
            window.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(200))
            let pad = try XCTUnwrap(arrowPad(in: window))
            XCTAssertEqual(pad.traitCollection.userInterfaceStyle, style, "Capture the actual appearance, independent of simulator preferences")
            XCTAssertEqual(pad.bounds.width, 44, accuracy: 0.01)
            XCTAssertEqual(pad.bounds.height, 44, accuracy: 0.01)
            try capture(window, name: "terminal-keys-\(name)")
            let row = try XCTUnwrap(keyScroll(for: pad))
            row.setContentOffset(CGPoint(x: max(0, row.contentSize.width - row.bounds.width), y: 0), animated: false)
            window.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(100))
            XCTAssertGreaterThan(row.contentOffset.x, 0)
            try capture(window, name: "terminal-keys-\(name)-scrolled")
        }
    }

    private func arrowPad(in view: UIView) -> TerminalArrowPadView? {
        if let pad = view as? TerminalArrowPadView { return pad }
        return view.subviews.lazy.compactMap { self.arrowPad(in: $0) }.first
    }
    private func keyScroll(for pad: UIView) -> UIScrollView? {
        var ancestor = pad.superview
        while let view = ancestor {
            if let scroll = view as? UIScrollView { return scroll }
            ancestor = view.superview
        }
        return nil
    }
    private func capture(_ window: UIWindow, name: String) throws {
        let image = UIGraphicsImageRenderer(bounds: window.bounds).image {
            _ in window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        let attachment = XCTAttachment(image: image)
        attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("terminal-key-captures")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("\(name).png"))
    }

    private func containsPicker(_ view: UIView) -> Bool {
        view is UISegmentedControl || view.subviews.contains { containsPicker($0) }
    }
    private func containsTextInput(_ view: UIView) -> Bool {
        view is UITextView || view is UITextField || view.subviews.contains { containsTextInput($0) }
    }
}
