import XCTest
@testable import Treadle

@MainActor final class TerminalSessionSmokeTests: XCTestCase {
    func testSelectedTerminalWatchTypeAndTeardown() async throws {
        let fixture = try TerminalFixture()
        let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal)
        session.start()
        await eventually { session.hasExport }
        XCTAssertFalse(session.isTyping)
        XCTAssertEqual(TerminalResources.views, 1)
        XCTAssertEqual(TerminalResources.subscriptions, 1)
        await session.takeControl()
        XCTAssertTrue(session.isTyping)
        session.renderer?.insertText("x")
        await eventually { fixture.sockets[0].sent.count == 1 }
        XCTAssertEqual(session.renderer?.getTerminal().getCursorLocation().x, 2, "No local echo")
        session.stop()
        XCTAssertEqual(TerminalResources.views, 0)
        XCTAssertEqual(TerminalResources.subscriptions, 0)
        XCTAssertTrue(fixture.sockets[0].closed)
    }
}
