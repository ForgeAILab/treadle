import XCTest
@testable import Treadle

@MainActor final class BoardNavigationTests: XCTestCase {
    func testActiveWorkspacesAndGuestsKeepDaemonOrderAsOnMac() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        var snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        snapshot.tasks.reverse()
        let expected = snapshot.tasks.filter { $0.projectId == BoardTestSupport.alpha && $0.workspace == nil && !$0.settled }.map(\.id)
        let catalog = BoardCatalog(snapshot: snapshot)
        XCTAssertEqual(catalog.workspaces(in: BoardTestSupport.alpha).map(\.id), expected)
        let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        XCTAssertEqual(catalog.agents(in: owner).first?.key, owner)
        XCTAssertEqual(catalog.projects.map(\.projectId), snapshot.projects.map(\.projectId))
    }
    func testUnstartedTaskHasNoAgentRow() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(snapshot)) as? [String: Any])
        var tasks = try XCTUnwrap(json["tasks"] as? [[String: Any]])
        let index = try XCTUnwrap(tasks.firstIndex { $0["projectId"] as? String == BoardTestSupport.alpha && $0["id"] as? String == "t43" })
        tasks[index]["hasTerminal"] = false
        tasks[index]["status"] = "draft"
        var status = try XCTUnwrap(tasks[index]["workspaceStatus"] as? [String: Any])
        status["agents"] = []
        tasks[index]["workspaceStatus"] = status
        json["tasks"] = tasks
        var terminals = try XCTUnwrap(json["terminals"] as? [[String: Any]])
        terminals.removeAll { $0["projectId"] as? String == BoardTestSupport.alpha && $0["id"] as? String == "t43" }
        json["terminals"] = terminals
        let updated = try JSONDecoder().decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
        let catalog = BoardCatalog(snapshot: updated)
        let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        XCTAssertTrue(catalog.agents(in: owner).contains { $0.id == "t43" })
        XCTAssertFalse(catalog.visibleAgents(in: owner).contains { $0.id == "t43" })
        XCTAssertTrue(catalog.visibleAgents(in: owner).contains { $0.id == "t42" })
    }

    func testMainTerminalPrefersOwnerThenGuestAndKeepsShellsInPicker() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        var snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        let original = try XCTUnwrap(snapshot.terminals.first { $0.key == owner })
        snapshot.terminals.append(RemoteTerminal(projectId: owner.projectId, id: "shell-a", workspaceId: owner.id,
            kind: "shell", title: "Fixture shell", status: "idle", runId: "shell-run", savedScreen: false, control: original.control))
        var catalog = BoardCatalog(snapshot: snapshot)
        XCTAssertEqual(catalog.mainTerminal(in: owner)?.key, owner)
        XCTAssertEqual(catalog.terminals(in: owner).count, 3)
        snapshot.terminals.removeAll { $0.key == owner }
        catalog = BoardCatalog(snapshot: snapshot)
        XCTAssertEqual(catalog.mainTerminal(in: owner)?.id, "t43")
        XCTAssertTrue(catalog.terminals(in: owner).contains { $0.kind == "shell" })
        XCTAssertTrue(catalog.terminals(in: owner).allSatisfy { $0.projectId == owner.projectId })
        XCTAssertNil(catalog.mainTerminal(in: EntityKey(projectId: owner.projectId, id: "missing")))
    }

    func testSavedTerminalRemainsAWorkspaceDestination() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let catalog = BoardCatalog(snapshot: try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json"))
        let saved = EntityKey(projectId: BoardTestSupport.alpha, id: "t50")
        XCTAssertTrue(try XCTUnwrap(catalog.mainTerminal(in: saved)).savedScreen)
        XCTAssertEqual(catalog.mainTerminal(in: saved)?.workspaceId, saved.id)
        XCTAssertEqual(catalog.visibleAgents(in: saved).map(\.key), [saved])
    }
    func testOwnerGuestAndSourceNavigationStayInsideTheirProject() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let catalog = BoardCatalog(snapshot: try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json"))
        let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        let guest = EntityKey(projectId: BoardTestSupport.alpha, id: "t43")
        XCTAssertEqual(catalog.ownerKey(for: guest), owner)
        XCTAssertEqual(catalog.agents(in: owner).map(\.key), [owner, guest])
        XCTAssertEqual(catalog.source(of: try XCTUnwrap(catalog.task(owner))), guest)
        XCTAssertFalse(catalog.workspaces(in: owner.projectId).contains { $0.key == guest })
        XCTAssertEqual(catalog.workspaces(in: owner.projectId).first?.id, "root")
        XCTAssertEqual(Set(catalog.terminals(in: owner).map(\.id)), ["t42", "t43"])
    }
    func testSameTaskIdsInTwoProjectsHaveDifferentDestinationsAndStatus() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let catalog = BoardCatalog(snapshot: try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json"))
        let alpha = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        let beta = EntityKey(projectId: BoardTestSupport.beta, id: "t42")
        XCTAssertNotEqual(BoardRoute.workspace(alpha), .workspace(beta))
        XCTAssertNotEqual(BoardRoute.agent(alpha), .agent(beta))
        XCTAssertEqual(catalog.task(alpha)?.workspaceStatus.name, "Needs you")
        XCTAssertEqual(catalog.task(beta)?.workspaceStatus.name, "Working")
        XCTAssertEqual(catalog.agents(in: beta).map(\.key), [beta])
        XCTAssertTrue(catalog.terminals(in: beta).allSatisfy { $0.projectId == beta.projectId })
        for project in [BoardTestSupport.alpha, BoardTestSupport.beta] {
            XCTAssertEqual(catalog.task(EntityKey(projectId: project, id: "root"))?.projectId, project)
        }
    }
    func testCanonicalStatusIsPreservedWhenProgressAndMergeDisagree() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        let catalog = BoardCatalog(snapshot: snapshot)
        for task in snapshot.tasks {
            XCTAssertEqual(catalog.task(task.key)?.workspaceStatus, task.workspaceStatus)
        }
        let held = try XCTUnwrap(catalog.task(EntityKey(projectId: BoardTestSupport.alpha, id: "t47")))
        XCTAssertEqual(held.progress.done, held.progress.total)
        XCTAssertEqual(held.workspaceStatus.name, "Held")
        XCTAssertEqual(held.workspaceStatus.merge.name, "Held")
    }
    func testVerifiedEmptyLoadingOfflineAndTimestampedCacheAreDistinct() async throws {
        let (fixtures, transport, _, store) = try BoardTestSupport.context()
        XCTAssertEqual(BoardContentState(snapshot: store.snapshot, connection: store.connection), .loading)
        let empty = try fixtures.decode(RemoteSnapshot.self, "snapshots/empty.json")
        XCTAssertEqual(BoardContentState(snapshot: empty, connection: .connecting), .loading)
        XCTAssertEqual(BoardContentState(snapshot: empty, connection: .connected), .empty)
        XCTAssertEqual(BoardContentState(snapshot: nil, connection: .offline("Mac unavailable")), .unavailable("Mac unavailable"))
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        try store.restoreCached(snapshot)
        XCTAssertEqual(store.snapshot?.capturedAt, snapshot.capturedAt)
        XCTAssertEqual(BoardContentState(snapshot: store.snapshot, connection: store.connection), .content(cached: true))
        try await store.refresh()
        XCTAssertEqual(BoardContentState(snapshot: store.snapshot, connection: store.connection), .content(cached: false))
        transport.failWith = CoreError.disconnected
        store.start()
        for _ in 0..<100 where store.connection == .connecting { await Task.yield() }
        guard case .offline = store.connection else { XCTFail("Expected observed offline state"); store.stop(); return }
        XCTAssertEqual(BoardContentState(snapshot: store.snapshot, connection: store.connection), .content(cached: true))
        store.stop()
    }
    func testOrphanGuestDoesNotDisappearAndRetainedTerminalRouteIsQualified() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        var snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        snapshot.tasks.removeAll { $0.projectId == BoardTestSupport.alpha && $0.id == "t42" }
        let catalog = BoardCatalog(snapshot: snapshot)
        XCTAssertTrue(catalog.workspaces(in: BoardTestSupport.alpha).contains { $0.id == "t43" })
        let orphan = EntityKey(projectId: BoardTestSupport.alpha, id: "t43")
        XCTAssertEqual(catalog.ownerKey(for: orphan), orphan)
        XCTAssertEqual(catalog.mainTerminal(in: orphan)?.key, orphan)
        let need = try XCTUnwrap(snapshot.needs.first { $0.source == orphan })
        let notification = NavigationTarget(version: 1, machineId: snapshot.machineId, projectId: orphan.projectId,
                                            taskId: orphan.id, needId: need.needId)
        XCTAssertEqual(catalog.workspace(for: notification), orphan)
        let terminal = try XCTUnwrap(snapshot.terminals.first { $0.id == "t50" })
        let target = BoardTerminalTarget(terminal)
        XCTAssertTrue(target.savedScreen)
        XCTAssertEqual(target.key.projectId, BoardTestSupport.alpha)
        XCTAssertEqual(target.workspace.id, "t50")
    }
}
