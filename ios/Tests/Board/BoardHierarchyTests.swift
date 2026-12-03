import XCTest
@testable import Treadle

@MainActor final class BoardHierarchyTests: XCTestCase {
    func testAgentKeepsItsProfileStatusAndNeedSeparateFromWorkspace() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        var json = try JSONSerialization.jsonObject(with: fixtures.data("snapshots/all-open.json")) as! [String: Any]
        var tasks = json["tasks"] as! [[String: Any]]
        let ownerIndex = tasks.firstIndex { $0["project_id"] as? String == BoardTestSupport.alpha && $0["id"] as? String == "t42" }!
        let guest = tasks.first { $0["project_id"] as? String == BoardTestSupport.alpha && $0["id"] as? String == "t43" }!
        var working = guest["workspace_status"] as! [String: Any]
        working["key"] = "working"; working["name"] = "Working"; working["colour"] = "accent"
        working["needs"] = NSNull()
        var parent = tasks[ownerIndex]["workspace_status"] as! [String: Any]
        parent["agents"] = [
            ["task": "t42", "who": "codex-ios", "now": "Working", "needs": NSNull(), "colour": "accent", "status": working],
            ["task": "t43", "who": "codex-review", "now": "Needs you", "needs": (guest["workspace_status"] as! [String: Any])["needs"]!,
             "colour": "amber", "status": guest["workspace_status"]!]
        ]
        tasks[ownerIndex]["workspace_status"] = parent; json["tasks"] = tasks
        let snapshot = try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
        let catalog = BoardCatalog(snapshot: snapshot)
        let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        let ownerRow = catalog.agentPresentation(try XCTUnwrap(catalog.task(owner)), in: owner)
        XCTAssertEqual(ownerRow.profile, "codex-ios")
        XCTAssertEqual(ownerRow.status?.key, "working")
        XCTAssertFalse(ownerRow.needsYou)
        XCTAssertNil(ownerRow.prompt)
        let guestRow = catalog.agentPresentation(try XCTUnwrap(catalog.task(EntityKey(projectId: owner.projectId, id: "t43"))), in: owner)
        XCTAssertEqual(guestRow.profile, "codex-review")
        XCTAssertTrue(guestRow.needsYou)
        XCTAssertEqual(guestRow.prompt, "Allow the fixture adapter to read the selected file?")
        XCTAssertEqual(catalog.workspaces(in: owner.projectId).filter { catalog.summary(for: $0).needsYou }.count, 6,
                       "The guest's need counts once, under its owner")
    }

    func testCollapsedWorkspaceRollsUpChildStatusWithoutNeedRecords() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        var json = try JSONSerialization.jsonObject(with: fixtures.data("snapshots/all-open.json")) as! [String: Any]
        json["needs"] = []
        var tasks = json["tasks"] as! [[String: Any]]
        let index = tasks.firstIndex { $0["project_id"] as? String == BoardTestSupport.alpha && $0["id"] as? String == "t42" }!
        var status = tasks[index]["workspace_status"] as! [String: Any]
        status["needs"] = NSNull(); status["key"] = "working"; status["name"] = "Working"
        tasks[index]["workspace_status"] = status; json["tasks"] = tasks
        let catalog = BoardCatalog(snapshot: try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json)))
        let owner = try XCTUnwrap(catalog.task(EntityKey(projectId: BoardTestSupport.alpha, id: "t42")))
        XCTAssertTrue(catalog.summary(for: owner).needsYou)
        XCTAssertNil(catalog.agentPresentation(owner, in: owner.key).status, "An aggregate sourced from a guest cannot label the owner's own state")
    }
}
