import XCTest
@testable import Treadle

@MainActor final class BoardSummaryTests: XCTestCase {
    private func snapshot(_ edit: (inout [String: Any]) -> Void = { _ in }) throws -> RemoteSnapshot {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let original = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(original)) as? [String: Any])
        edit(&json)
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testUnsettledOwnersAndOrphansAppearOnceAcrossProjects() throws {
        let value = try snapshot { json in
            var tasks = json["tasks"] as! [[String: Any]]
            tasks.removeAll { $0["id"] as? String == "t42" && $0["project_id"] as? String == BoardTestSupport.alpha }
            let settled = tasks.firstIndex { $0["id"] as? String == "t47" }!
            tasks[settled]["settled"] = true
            json["tasks"] = tasks
        }
        let catalog = BoardCatalog(snapshot: value)
        let alpha = catalog.workspaces(in: BoardTestSupport.alpha)
        XCTAssertTrue(alpha.contains { $0.id == "t43" })
        XCTAssertFalse(alpha.contains { $0.id == "t47" })
        XCTAssertEqual(alpha.count, Set(alpha.map(\.key)).count)
        XCTAssertTrue(catalog.workspaces(in: BoardTestSupport.beta).contains { $0.id == "t42" })
    }

    func testGuestNeedMarksItsOwnerAsNeedingYou() throws {
        let catalog = BoardCatalog(snapshot: try snapshot())
        let task = try XCTUnwrap(catalog.task(EntityKey(projectId: BoardTestSupport.alpha, id: "t42")))
        let summary = catalog.summary(for: task)
        XCTAssertTrue(summary.needsYou)
        XCTAssertFalse(summary.unseen)
    }

    func testAttentionStaysQualifiedByProjectAndMachine() throws {
        let value = try snapshot()
        let event = try Wire.decode(AttentionEvent.self, from: JSONSerialization.data(withJSONObject: [
            "version": 1, "event_id": "board-event", "machine_id": value.machineId,
            "project_id": BoardTestSupport.alpha, "task_id": "t43", "kind": "need", "at": 1_000_000,
            "identity": ["need_id": "need:t43:1"], "target": ""
        ]))
        let catalog = BoardCatalog(snapshot: value)
        let alpha = try XCTUnwrap(catalog.task(EntityKey(projectId: BoardTestSupport.alpha, id: "t42")))
        let beta = try XCTUnwrap(catalog.task(EntityKey(projectId: BoardTestSupport.beta, id: "t42")))
        let summary = catalog.summary(for: alpha, attention: [event])
        XCTAssertTrue(summary.unseen)
        XCTAssertFalse(catalog.summary(for: beta, attention: [event]).unseen)
    }
}
