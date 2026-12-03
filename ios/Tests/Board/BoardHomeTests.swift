import XCTest
@testable import Treadle

@MainActor final class BoardHomeTests: XCTestCase {
    private func baseline() throws -> RemoteSnapshot {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        return try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
    }
    private func changed(_ snapshot: RemoteSnapshot, _ edit: (inout [String: Any]) -> Void) throws -> RemoteSnapshot {
        var json = try JSONSerialization.jsonObject(with: Wire.encode(snapshot)) as! [String: Any]
        edit(&json)
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testHomeFolderIsSeparateFromOtherProjects() throws {
        let projects = try baseline().projects
        XCTAssertNil(BoardHome.folder(in: projects))
        let scratch = RemoteProject(projectId: "1234567890abcdef", name: "scratch", git: false, progress: projects[0].progress)
        XCTAssertEqual(BoardHome.folder(in: projects + [scratch])?.projectId, scratch.projectId)
        let gitProject = RemoteProject(projectId: scratch.projectId, name: "Scratch", git: true, progress: scratch.progress)
        XCTAssertNil(BoardHome.folder(in: [gitProject]))
        let snapshot = try changed(baseline()) { json in
            var saved = json["projects"] as! [[String: Any]]
            saved.append(["project_id": scratch.projectId, "name": "Scratch", "git": false,
                          "progress": ["done": 0, "total": 0]])
            json["projects"] = saved
        }
        XCTAssertEqual(BoardCatalog(snapshot: snapshot).projects.map(\.projectId), projects.map(\.projectId))
        XCTAssertEqual(BoardHome.folder(in: snapshot.projects)?.projectId, scratch.projectId)
    }

    func testHomeOwnsDefaultAndFolderWorkspacesWithQualifiedShells() throws {
        let (fixtures, _, _, _) = try BoardTestSupport.context()
        let snapshot = try BoardTestSupport.homeSnapshot(fixtures)
        let catalog = BoardCatalog(snapshot: snapshot)
        let home = try XCTUnwrap(BoardHome.folder(in: snapshot.projects))
        XCTAssertEqual(home.projectId, BoardTestSupport.home)
        XCTAssertEqual(catalog.projects.count, 2)
        XCTAssertEqual(catalog.workspaces(in: home.projectId).map(\.id), ["root", "notes"])
        let root = EntityKey(projectId: home.projectId, id: "root")
        XCTAssertEqual(catalog.task(root)?.title, "Default")
        XCTAssertEqual(catalog.terminals(in: root).map(\.id), ["root.1"])
        XCTAssertEqual(catalog.mainTerminal(in: root)?.projectId, home.projectId)
        XCTAssertTrue(catalog.visibleAgents(in: root).isEmpty)
        let withAgent = try changed(snapshot) { json in
            var tasks = json["tasks"] as! [[String: Any]]
            let index = tasks.firstIndex { $0["project_id"] as? String == home.projectId && $0["id"] as? String == "root" }!
            tasks[index]["has_terminal"] = true
            json["tasks"] = tasks
        }
        XCTAssertEqual(BoardCatalog(snapshot: withAgent).visibleAgents(in: root).map(\.id), ["root"])
    }
}
