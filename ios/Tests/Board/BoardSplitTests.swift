import SwiftUI
import XCTest
@testable import Treadle

@MainActor final class BoardSplitTests: XCTestCase {
    private let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")

    func testOnlyRegularWidthSplitsAndStartsWithPlaceholder() {
        let navigation = BoardNavigation()
        for size in [UserInterfaceSizeClass.compact, nil, .regular, .compact] {
            navigation.setSizeClass(size)
            XCTAssertEqual(navigation.split, size == .regular)
            XCTAssertTrue(navigation.showsPlaceholder)
            XCTAssertNil(navigation.selectedWorkspace)
        }
    }

    func testWorkspaceAndTerminalSearchSelectionAreProjectQualified() {
        let navigation = BoardNavigation()
        navigation.setSizeClass(.regular)
        let guest = EntityKey(projectId: owner.projectId, id: "t43")
        navigation.openTerminal(workspace: owner, terminal: guest)
        XCTAssertEqual(navigation.selectedWorkspace, owner)
        XCTAssertEqual(navigation.terminalSelection?.terminal, guest)
        XCTAssertFalse(navigation.showsPlaceholder)
        XCTAssertTrue(navigation.path.isEmpty)
        let other = EntityKey(projectId: BoardTestSupport.beta, id: owner.id)
        navigation.openStatus(other)
        XCTAssertEqual(navigation.selectedWorkspace, other)
        XCTAssertNil(navigation.terminalSelection)
        XCTAssertEqual(navigation.statusSelection, other)
    }

    func testInboxStaysOnLeftAndNeedOpensStatusOnRight() {
        let navigation = BoardNavigation()
        navigation.setSizeClass(.regular)
        navigation.path.append(.inbox)
        navigation.openStatus(owner)
        XCTAssertEqual(navigation.path, [.inbox])
        XCTAssertEqual(navigation.statusSelection, owner)
        navigation.setSizeClass(.compact)
        XCTAssertEqual(navigation.path, [.inbox, .workspace(owner)])
        navigation.setSizeClass(.regular)
        XCTAssertEqual(navigation.path, [.inbox])
        XCTAssertEqual(navigation.statusSelection, owner)
    }

    func testWidthChangesKeepTerminalSelectionAndLifetime() {
        let navigation = BoardNavigation()
        navigation.openTerminal(workspace: owner, terminal: owner)
        let lifetime = navigation.terminalLifetime
        for size in [UserInterfaceSizeClass.regular, .compact, .regular] {
            navigation.setSizeClass(size)
            XCTAssertEqual(navigation.terminalSelection, BoardWorkspaceSelection(workspace: owner, terminal: owner))
            XCTAssertTrue(navigation.terminalLifetime === lifetime)
            XCTAssertFalse(navigation.showsPlaceholder)
            XCTAssertTrue(navigation.path.isEmpty)
        }
    }

    func testCompactStatusPushAndBackClearSelection() {
        let navigation = BoardNavigation()
        navigation.setSizeClass(.compact)
        navigation.openStatus(owner)
        XCTAssertEqual(navigation.path, [.workspace(owner)])
        navigation.path = []
        navigation.pathChanged()
        XCTAssertNil(navigation.selectedWorkspace)
        XCTAssertTrue(navigation.showsPlaceholder)
    }

    func testClosingTerminalClearsSelectionAndRestoresPlaceholder() {
        let navigation = BoardNavigation()
        navigation.openTerminal(workspace: owner, terminal: owner)
        navigation.closeTerminal()
        XCTAssertTrue(navigation.showsPlaceholder)
        XCTAssertNil(navigation.terminalSelection)
    }

    func testRetainedSessionAndDraftAreReusedWhenColumnIsRecreated() throws {
        let fixture = try TerminalFixture()
        let client = try fixture.client()
        let lifetime = BoardTerminalLifetime()
        let first = lifetime.content(client: client, terminal: fixture.terminal)
        first.input.draft = "Keep this draft"
        defer { first.input.draft = "" }
        let second = lifetime.content(client: client, terminal: fixture.terminal)
        XCTAssertTrue(first.session === second.session)
        XCTAssertTrue(first.input === second.input)
        XCTAssertEqual(second.input.draft, "Keep this draft")
        lifetime.stop()
    }

    func testMovingBetweenColumnAndCoverKeepsTheSocketAndRenderer() async throws {
        let (_, _, _, store) = try BoardTestSupport.context()
        try await store.refresh()
        let fixture = try TerminalFixture()
        let client = try fixture.client()
        let navigation = BoardNavigation()
        navigation.openTerminal(workspace: owner, terminal: fixture.terminal.key)
        let content = navigation.terminalLifetime.content(client: client, terminal: fixture.terminal)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let previous = scene.windows.first { $0.isKeyWindow }
        let window = UIWindow(windowScene: scene)
        let board = BoardView(store: store, client: client, navigation: navigation)
        let host = UIHostingController(rootView: board.environment(\.horizontalSizeClass, .regular).environment(\.scenePhase, .active))
        window.rootViewController = host; window.makeKeyAndVisible()
        defer {
            navigation.terminalLifetime.stop()
            window.isHidden = true; window.rootViewController = nil; window.windowScene = nil
            previous?.makeKeyAndVisible()
        }
        await eventually { content.session.hasExport }
        let renderer = try XCTUnwrap(content.session.renderer)
        let parser = content.session.parserId
        let sockets = fixture.sockets.count
        for size in [UserInterfaceSizeClass.compact, .regular, .compact, .regular] {
            host.rootView = board.environment(\.horizontalSizeClass, size).environment(\.scenePhase, .active)
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertEqual(navigation.split, size == .regular)
            XCTAssertEqual(navigation.selectedWorkspace, owner)
            XCTAssertEqual(content.session.parserId, parser)
            XCTAssertTrue(content.session.renderer === renderer)
            XCTAssertEqual(fixture.sockets.count, sockets, "A width change must not open another terminal socket")
            XCTAssertTrue(fixture.sockets.allSatisfy { !$0.closed })
        }
        navigation.closeTerminal()
        await eventually { fixture.sockets.allSatisfy(\.closed) }
    }
}
