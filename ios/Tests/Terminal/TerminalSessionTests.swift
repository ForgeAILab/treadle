import SwiftTerm
import UIKit
import XCTest
@testable import Treadle

@MainActor final class TerminalSessionTests: XCTestCase {
    private func start(_ fixture: TerminalFixture, now: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }) async throws -> TerminalSession {
        let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal, now: now,
                                      retryDelay: { _ in .milliseconds(1) })
        session.start()
        await eventually { session.hasExport }
        return session
    }
    private func inputs(_ fixture: TerminalFixture) throws -> [[String: Any]] {
        try fixture.requests.filter { $0.url!.path.hasSuffix("/input") }.map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap($0.httpBody)) as? [String: Any])
        }
    }
    private func sent(_ socket: TerminalFixtureSocket) throws -> [[String: Any]] {
        try socket.sent.map { try XCTUnwrap(JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any]) }
    }

    func testEscOneShotControlTabAndEveryArrowUseGuardedNamedKeys() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        session.sendKey("esc"); session.renderer?.insertText("ignored")
        XCTAssertTrue(try inputs(fixture).isEmpty)
        await session.takeControl()
        session.accessoryKey("esc")
        session.controlArmed = true
        session.renderer?.insertText("c")
        XCTAssertFalse(session.controlArmed)
        session.accessoryKey("tab")
        for key in ["up", "down", "left", "right"] { session.accessoryKey(key) }
        session.controlArmed = true; session.accessoryKey("up")
        await eventually { (try? self.inputs(fixture).flatMap { $0["keys"] as? [String] ?? [] }.count) == 8 }
        XCTAssertEqual(try inputs(fixture).flatMap { $0["keys"] as? [String] ?? [] },
                       ["esc", "ctrl-c", "tab", "up", "down", "left", "right", "ctrl-up"])
        XCTAssertTrue(try inputs(fixture).allSatisfy { $0["force"] == nil && $0["typed"] == nil })
        for request in fixture.requests {
            XCTAssertEqual(request.value(forHTTPHeaderField: "X-Treadle-Project"), fixture.terminal.projectId)
            XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer \(fixture.credential.token)")
            XCTAssertFalse(request.url!.absoluteString.contains(fixture.credential.token))
        }
    }

    func testKeyboardUsesCurrentModeAndNeverEchoes() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        await session.takeControl()
        let view = try XCTUnwrap(session.renderer)
        view.feed(text: "\u{1b}[?1h")
        XCTAssertTrue(view.getTerminal().applicationCursor)
        let cursor = view.getTerminal().getCursorLocation()
        view.insertText("café 界")
        view.insertText("\n")
        await eventually { fixture.sockets[0].sent.count == 2 }
        XCTAssertEqual(try sent(fixture.sockets[0]).compactMap { $0["data"] as? String }, ["café 界", "\r"])
        XCTAssertEqual(view.getTerminal().getCursorLocation().x, cursor.x)
        XCTAssertEqual(view.getTerminal().getCursorLocation().y, cursor.y)
        XCTAssertEqual(view.autocorrectionType, .no)
        XCTAssertEqual(view.smartQuotesType, .no)
        XCTAssertEqual(view.smartDashesType, .no)
    }

    func testMultilinePasteNeedsConfirmationAndDoesNotAppendEnter() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        await session.takeControl()
        session.requestPaste("first\nsecond")
        XCTAssertEqual(session.pendingPaste, "first\nsecond")
        XCTAssertTrue(try inputs(fixture).isEmpty)
        session.cancelPaste()
        XCTAssertTrue(try inputs(fixture).isEmpty)
        session.requestPaste("first\nsecond"); session.confirmPaste()
        await eventually { fixture.requests.filter { $0.url!.path.hasSuffix("/input") }.count == 1 }
        let input = try XCTUnwrap(inputs(fixture).first)
        XCTAssertEqual(input["text"] as? String, "first\nsecond")
        XCTAssertEqual(input["paste"] as? Bool, true)
        XCTAssertEqual(input["enter"] as? Bool, false)
        XCTAssertNil(session.pendingPaste)
        session.requestPaste(String(repeating: "x", count: 65537))
        XCTAssertEqual(try inputs(fixture).count, 1)
    }

    func testIMECompositionSendsOnlyTheCommittedUnicodeText() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        await session.takeControl()
        let view = try XCTUnwrap(session.renderer)
        let cursor = view.getTerminal().getCursorLocation()
        view.setMarkedText("に", selectedRange: NSRange(location: 1, length: 0))
        view.setMarkedText("日本", selectedRange: NSRange(location: 2, length: 0))
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
        XCTAssertEqual(view.getTerminal().getCursorLocation().x, cursor.x)
        view.unmarkText()
        await eventually { fixture.sockets[0].sent.count == 1 }
        XCTAssertEqual(try sent(fixture.sockets[0]).first?["data"] as? String, "日本")
        XCTAssertEqual(view.getTerminal().getCursorLocation().x, cursor.x)
    }

    func testReplayCannotReadOrWriteClipboardOrSendQueries() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        await session.takeControl()
        let view = try XCTUnwrap(session.renderer)
        let previous = UIPasteboard.general.items
        defer { UIPasteboard.general.items = previous }
        UIPasteboard.general.string = "local clipboard sentinel"
        view.feed(byteArray: Array(try fixture.fixtures.data("terminal/queries.vt"))[...])
        view.feed(text: "\u{1b}]52;c;cmVtb3Rl\u{7}\u{1b}]52;c;?\u{7}\u{7}\u{1b}]777;notify;title;body\u{7}")
        XCTAssertGreaterThan(view.suppressedReplyBytes, 0)
        XCTAssertEqual(UIPasteboard.general.string, "local clipboard sentinel")
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
        XCTAssertTrue(try inputs(fixture).isEmpty)
        view.paste(nil)
        await eventually { fixture.requests.filter { $0.url!.path.hasSuffix("/input") }.count == 1 }
        XCTAssertEqual(try inputs(fixture).first?["text"] as? String, "local clipboard sentinel")
    }

    func testMacTypingTakesControlAndClearsPendingInputState() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        await session.takeControl()
        session.controlArmed = true; session.requestPaste("one\ntwo")
        fixture.sockets[0].push(try fixture.controlFrame("mac_typing_takes_back"))
        await eventually { !session.isTyping }
        XCTAssertFalse(session.controlArmed); XCTAssertNil(session.pendingPaste)
        session.confirmPaste(); session.sendKey("esc"); session.renderer?.insertText("x")
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
        XCTAssertTrue(try inputs(fixture).isEmpty)
        XCTAssertEqual(session.control.controller?.kind, "mac")
    }

    func testSixtySecondIdleReleaseOnlyHumanInputRenewsIt() async throws {
        var clock: Int64 = 0
        let fixture = try TerminalFixture(), session = try await start(fixture, now: { clock })
        defer { session.stop() }
        await session.takeControl()
        clock = 59_999; session.expireIdle(); XCTAssertTrue(session.isTyping)
        session.renderer?.insertText("x")
        await eventually { fixture.sockets[0].sent.count == 1 }
        clock = 119_998
        session.fit(cols: 80, rows: 24)
        session.renderer?.feed(text: "output does not renew control")
        session.expireIdle(); XCTAssertTrue(session.isTyping)
        clock = 119_999; session.expireIdle(); XCTAssertFalse(session.isTyping)
        await eventually { fixture.requests.contains { $0.httpMethod == "DELETE" } }
    }

    func testWatchNeverFitsAndTypeDebouncesAndClamps() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        session.fit(cols: 100, rows: 40)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
        await session.takeControl()
        session.fit(cols: 100, rows: 40); session.fit(cols: 500, rows: 2)
        await eventually { fixture.sockets[0].sent.count == 1 }
        let resize = try XCTUnwrap(sent(fixture.sockets[0]).first)
        XCTAssertEqual(resize["type"] as? String, "resize")
        XCTAssertEqual(resize["cols"] as? Int, 300)
        XCTAssertEqual(resize["rows"] as? Int, 6)
        session.fit(cols: 80, rows: 24)
        session.watch()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(fixture.sockets[0].sent.count, 1)
    }

    func testWatchKeepsMacGridLargerThanPhoneFitLimits() async throws {
        let fixture = try TerminalFixture()
        var state = try XCTUnwrap(JSONSerialization.jsonObject(with: fixture.controlBody) as? [String: Any])
        var control = try XCTUnwrap(state["control"] as? [String: Any])
        control["size"] = ["cols": 400, "rows": 240]
        state["control"] = control
        fixture.controlBody = try JSONSerialization.data(withJSONObject: state)
        let session = try await start(fixture)
        defer { session.stop() }
        XCTAssertEqual(session.renderer?.getTerminal().getDims().cols, 400)
        XCTAssertEqual(session.renderer?.getTerminal().getDims().rows, 240)
        session.fit(cols: 20, rows: 6)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
    }

    func testReconnectCreatesFreshParserAndNeverReplaysInput() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        let original = session.parserId
        await session.takeControl()
        session.renderer?.insertText("only once")
        await eventually { fixture.sockets[0].sent.count == 1 }
        session.renderer?.feed(text: "STALE")
        fixture.sockets[0].close()
        await eventually { fixture.sockets.count == 2 && session.hasExport }
        XCTAssertNotEqual(session.parserId, original)
        XCTAssertFalse(session.isTyping)
        XCTAssertTrue(fixture.sockets[1].sent.isEmpty)
        XCTAssertEqual(session.renderer?.getTerminal().getLine(row: 0)?.translateToString(trimRight: true), "Treadle")
        XCTAssertEqual(session.renderer?.getTerminal().getCursorLocation().x, 2)
        XCTAssertEqual(TerminalResources.views, 1); XCTAssertEqual(TerminalResources.subscriptions, 1)
    }

    func testNewSelectionAndDepartureDestroyHiddenRenderers() async throws {
        let fixture = try TerminalFixture(), first = try await start(fixture)
        weak var oldRenderer = first.renderer
        let second = try await start(fixture)
        defer { first.stop(); second.stop() }
        XCTAssertNil(first.renderer); XCTAssertTrue(fixture.sockets[0].closed)
        XCTAssertEqual(TerminalResources.views, 1); XCTAssertEqual(TerminalResources.subscriptions, 1)
        await eventually { oldRenderer == nil }
        second.stop()
        XCTAssertEqual(TerminalResources.views, 0); XCTAssertEqual(TerminalResources.subscriptions, 0)
    }

    func testRevokedSocketNeverReconnects() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        fixture.sockets[0].fail(CoreError.revoked)
        await eventually { session.connection == .revoked }
        session.start(); session.reconnect()
        try await Task.sleep(for: .milliseconds(30))
        XCTAssertEqual(fixture.sockets.count, 1)
        XCTAssertEqual(TerminalResources.views, 0); XCTAssertEqual(TerminalResources.subscriptions, 0)
    }

    func testBusyControlAndLateMacTakeoverStayInWatch() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        fixture.takeoverFailure = HTTPReply(status: 409, data: Data(#"{"error":{"code":"control_busy","message":"Another phone has control."}}"#.utf8))
        await session.takeControl(); XCTAssertFalse(session.isTyping)
        fixture.takeoverFailure = nil
        let frame = try fixture.controlFrame("mac_typing_takes_back")
        fixture.postHook = { fixture.sockets[0].push(frame) }
        await session.takeControl()
        XCTAssertFalse(session.isTyping)
    }

    func testDepartureDuringTakeoverAndForegroundReturnRequireNewType() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        let parser = session.parserId
        fixture.postHook = { session.stop() }
        await session.takeControl()
        XCTAssertFalse(session.isTyping)
        XCTAssertEqual(TerminalResources.views, 0); XCTAssertEqual(TerminalResources.subscriptions, 0)
        fixture.postHook = nil
        session.start()
        await eventually { session.hasExport }
        XCTAssertNotEqual(session.parserId, parser)
        XCTAssertFalse(session.isTyping)
        XCTAssertTrue(fixture.sockets[1].sent.isEmpty)
        session.renderer?.insertText("never replay")
        XCTAssertTrue(fixture.sockets[1].sent.isEmpty)
    }

    func testWatchingAndAcquiringSavedTerminalNeverWakeIt() async throws {
        let fixture = try TerminalFixture(), original = fixture.terminal
        let saved = RemoteTerminal(projectId: original.projectId, id: original.id, workspaceId: original.workspaceId,
                                   kind: original.kind, title: original.title, status: "hibernated", runId: original.runId,
                                   savedScreen: true, control: original.control)
        let session = TerminalSession(client: try fixture.client(), terminal: saved)
        defer { session.stop() }
        session.start(); await eventually { session.hasExport }
        await session.takeControl()
        XCTAssertTrue(session.isTyping)
        XCTAssertTrue(try inputs(fixture).isEmpty)
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
        XCTAssertTrue(fixture.requests.allSatisfy { $0.url!.path.hasSuffix("/control") || $0.url!.path.hasSuffix("/term") })
    }
}
