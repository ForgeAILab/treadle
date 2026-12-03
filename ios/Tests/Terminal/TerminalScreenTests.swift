import SwiftUI
import UIKit
import XCTest
@testable import Treadle

@MainActor final class TerminalScreenTests: XCTestCase {
    func testScreenWatchTypeAndRemoval() async throws {
        let fixture = try TerminalFixture()
        fixture.acknowledgeResize = true
        let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)
        let controller = UIHostingController(rootView: AnyView(NavigationStack { TerminalScreen(session: session) }))
        window.rootViewController = controller; window.makeKeyAndVisible()
        defer { session.stop(); window.isHidden = true }
        session.start()
        await eventually { session.hasExport }
        try await Task.sleep(for: .milliseconds(200))
        let view = try XCTUnwrap(session.renderer)
        let viewport = try XCTUnwrap(view.superview as? TerminalViewport)
        viewport.layoutIfNeeded()
        XCTAssertEqual(view.getTerminal().getDims().cols, 20)
        XCTAssertEqual(view.getTerminal().getDims().rows, 6)
        viewport.setZoomScale(1.5, animated: false)
        viewport.layoutIfNeeded()
        XCTAssertEqual(view.getTerminal().getDims().cols, 20)
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty, "Watch pan/zoom cannot resize or type")
        try marker("terminal-watch-ready")
        try await Task.sleep(for: .seconds(4))
        await session.showKeyboard()
        await eventually { session.isTyping && session.renderer?.isFirstResponder == true }
        try await Task.sleep(for: .milliseconds(400))
        let typingView = try XCTUnwrap(session.renderer)
        let typingViewport = try XCTUnwrap(typingView.superview as? TerminalViewport)
        XCTAssertEqual(typingViewport.zoomScale, 1)
        XCTAssertTrue(typingView.transform.isIdentity)
        XCTAssertEqual(typingView.frame.minX, 0, accuracy: 0.5)
        XCTAssertEqual(typingView.getTerminal().getDims().cols, session.control.size.cols)
        XCTAssertTrue((20...300).contains(session.control.size.cols))
        XCTAssertTrue((6...200).contains(session.control.size.rows))
        typingView.insertText("x")
        session.accessoryKey("esc")
        session.controlArmed = true; typingView.insertText("c")
        try marker("terminal-type-ready")
        try await Task.sleep(for: .seconds(10))
        session.requestPaste("first\nsecond")
        XCTAssertNotNil(session.pendingPaste)
        try await Task.sleep(for: .milliseconds(200))
        session.cancelPaste()
        try await Task.sleep(for: .seconds(1))
        controller.rootView = AnyView(EmptyView())
        await eventually { TerminalResources.views == 0 && TerminalResources.subscriptions == 0 }
        XCTAssertNil(session.renderer)
    }
    private func marker(_ name: String) throws {
        let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent(name)
        try Data().write(to: url)
    }
}
