import XCTest
@testable import Treadle

@MainActor final class BoardConnectionTests: XCTestCase {
    func testConnectionLineIsTheHeaderStateThenTheMacName() {
        XCTAssertEqual(ConnectionHeader.line(.connected, name: "MacBook Pro"), "Connected · MacBook Pro")
        XCTAssertEqual(ConnectionHeader.line(.connecting, name: "My Mac"), "Connecting to Mac… · My Mac")
        XCTAssertEqual(ConnectionHeader.line(.offline("Mac unavailable"), name: "My Mac"), "Mac unavailable · My Mac")
        XCTAssertEqual(ConnectionHeader.line(.stopped, name: "My Mac"), "Connection paused · My Mac")
        XCTAssertEqual(ConnectionHeader.line(.pairingRequired("Pair again"), name: "My Mac"), "Pair again · My Mac")
    }

    func testPullRefreshReconnectsAndRestoresAllProjectScope() async throws {
        let (_, transport, _, store) = try BoardTestSupport.context()
        try await store.refresh(scope: .projects([BoardTestSupport.alpha]))
        transport.requests = []
        try await BoardConnection.refresh(store)
        defer { store.stop() }
        await eventually { store.connection == .connected && !transport.sockets.isEmpty }
        XCTAssertEqual(store.scope, .all)
        XCTAssertEqual(store.snapshot?.projects.count, 2)
        XCTAssertTrue(transport.requests.contains { $0.url?.path == "/api/remote/v1/snapshot" })
        XCTAssertFalse(transport.sockets.last?.closed ?? true)
    }

    func testNotificationUsesTheSameWorkspaceAsNeedsAndBoard() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        let catalog = BoardCatalog(snapshot: snapshot)
        let need = try XCTUnwrap(snapshot.needs.first { $0.taskId == "t43" })
        let target = NavigationTarget(version: 1, machineId: snapshot.machineId, projectId: need.projectId,
                                      taskId: need.taskId, needId: need.needId)
        let workspace = EntityKey(projectId: need.projectId, id: need.workspaceId)
        XCTAssertEqual(catalog.workspace(for: target), workspace)
        XCTAssertEqual(catalog.mainTerminal(in: catalog.workspace(for: target))?.key, workspace)
        XCTAssertTrue(catalog.attentionWorkspaces.contains(workspace))
        XCTAssertFalse(catalog.attentionWorkspaces.contains(need.source), "Guest needs count once under their owner")
        XCTAssertEqual(catalog.attentionWorkspaces.subtracting([workspace]).count, catalog.attentionWorkspaces.count - 1)
    }

    func testAttentionObservationPreservesExistingConsumerAndDeduplicatesReplay() async throws {
        let (fixtures, _, _, store) = try BoardTestSupport.context()
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        try store.restoreCached(snapshot)
        var delivered = 0
        store.onAttention = { delivered += $0.count }
        let attention = BoardAttention()
        attention.attach(to: store); attention.attach(to: store)
        let event = try Wire.decode(AttentionEvent.self, from: JSONSerialization.data(withJSONObject: [
            "version": 1, "event_id": "new", "machine_id": snapshot.machineId,
            "project_id": BoardTestSupport.alpha, "task_id": "t43", "kind": "need", "at": 1000,
            "identity": ["need_id": "need:t43:1"], "target": ""
        ]))
        await store.onAttention([event])
        XCTAssertEqual(delivered, 1)
        XCTAssertEqual(attention.events.count, 1)
        XCTAssertEqual(attention.unseenEventIds.count, 1)
        attention.opened(EntityKey(projectId: BoardTestSupport.alpha, id: "t42"), catalog: BoardCatalog(snapshot: snapshot))
        XCTAssertTrue(attention.unseenEventIds.isEmpty)
        await store.onAttention([event])
        XCTAssertEqual(delivered, 2)
        XCTAssertEqual(attention.events.count, 1)
        XCTAssertTrue(attention.unseenEventIds.isEmpty)
    }
}
