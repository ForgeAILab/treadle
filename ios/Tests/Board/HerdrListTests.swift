import XCTest
@testable import Treadle

@MainActor final class HerdrListTests: XCTestCase {
    private func snapshot(_ edit: (inout [String: Any]) -> Void = { _ in }) throws -> RemoteSnapshot {
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: MobileFixtures().data("snapshots/all-open.json")) as? [String: Any])
        edit(&json)
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testSectionsUseExactlyTheStatusMarksAttentionRuleAndPreserveActivityOrder() throws {
        let catalog = BoardCatalog(snapshot: try BoardTestSupport.timedSnapshot(MobileFixtures()))
        let sorted = catalog.workspaceList()
        let sections = catalog.workspaceSections()
        XCTAssertEqual(sections.map(\.title), ["Needs you", "Everything else"])
        XCTAssertEqual(sections[0].items.map(\.key), sorted.filter {
            ["◐", "!"].contains(StatusMark(task: $0.task).trailing ?? "")
        }.map(\.key))
        XCTAssertEqual(sections[1].items.map(\.key), sorted.filter {
            !["◐", "!"].contains(StatusMark(task: $0.task).trailing ?? "")
        }.map(\.key))
        for project in catalog.listProjects {
            XCTAssertTrue(catalog.workspaceSections(project: project.projectId).flatMap(\.items)
                .allSatisfy { $0.task.projectId == project.projectId })
        }
    }

    func testNoAttentionMeansOneFlatSectionIncludingClockAndUnknownMarks() throws {
        let value = try snapshot { json in
            json["needs"] = []
            json["tasks"] = (json["tasks"] as! [[String: Any]]).enumerated().map { index, original in
                var task = original
                var status = task["workspace_status"] as! [String: Any]
                status["key"] = index.isMultiple(of: 2) ? "check_waiting" : "future_status"
                status["needs"] = NSNull(); status["source_task"] = NSNull()
                task["workspace_status"] = status
                return task
            }
        }
        let catalog = BoardCatalog(snapshot: value)
        XCTAssertEqual(catalog.workspaceSections().count, 1)
        XCTAssertNil(catalog.workspaceSections()[0].title)
        XCTAssertEqual(catalog.workspaceSections()[0].items.map(\.key), catalog.workspaceList().map(\.key))
    }

    func testChatTitleSearchUsesTheWorkspaceOwnTitleIncludingDefault() throws {
        let value = try snapshot { json in
            json["tasks"] = (json["tasks"] as! [[String: Any]]).map { original in
                var task = original
                task.removeValue(forKey: "chat_title")
                if task["id"] as? String == "root" { task["chat_title"] = "Auth default conversation" }
                if task["id"] as? String == "t43" { task["chat_title"] = "Reviewer-only phrase" }
                return task
            }
        }
        let catalog = BoardCatalog(snapshot: value)
        XCTAssertEqual(catalog.workspaceList(search: "AUTH DEFAULT").map(\.name), ["Default", "Default"])
        XCTAssertTrue(catalog.workspaceList(search: "Reviewer-only phrase").isEmpty)
    }

    func testTerminalSearchHaystacksMainExclusionAndWorkspaceThenTerminalOrder() throws {
        let value = try snapshot { json in
            json["tasks"] = (json["tasks"] as! [[String: Any]]).map { original in
                var task = original
                if task["id"] as? String == "t43" { task["chat_title"] = "Auth reviewer conversation" }
                if task["id"] as? String == "t42" { task["label"] = "Auth workspace" }
                return task
            }
            var terminals = json["terminals"] as! [[String: Any]]
            let owner = terminals.first { $0["id"] as? String == "t42" }!
            for (id, title, kind) in [("auth-shell", "Auth shell", "shell"), ("auth-run", "Auth Run", "run")] {
                var terminal = owner
                terminal["id"] = id; terminal["title"] = title; terminal["kind"] = kind
                terminals.append(terminal)
            }
            json["terminals"] = terminals
        }
        let catalog = BoardCatalog(snapshot: value)
        let results = catalog.searchResults(project: BoardTestSupport.alpha, query: " AuTh ")
        XCTAssertEqual(results.workspaces.map(\.key), catalog.workspaceList(project: BoardTestSupport.alpha, search: "auth").map(\.key))
        XCTAssertEqual(results.terminals.map { $0.terminal.id }, ["t43", "auth-shell", "auth-run"])
        XCTAssertEqual(catalog.searchResults(query: "REVIEWER CONVERSATION").terminals.map { $0.terminal.id }, ["t43"])
        XCTAssertEqual(catalog.searchResults(query: "AUTH SHELL").terminals.map { $0.terminal.id }, ["auth-shell"])
        XCTAssertTrue(catalog.searchResults(query: "fixture alpha").terminals.allSatisfy { $0.terminal.projectId == BoardTestSupport.alpha })
        XCTAssertFalse(catalog.searchResults(query: "fixture alpha").terminals.isEmpty)
        XCTAssertTrue(catalog.searchResults(project: BoardTestSupport.beta, query: "Auth shell").terminals.isEmpty)
        XCTAssertTrue(catalog.searchResults(query: "nothing-matches").isEmpty)
        XCTAssertTrue(catalog.searchResults(query: "   ").isEmpty)
        XCTAssertTrue(results.terminals.allSatisfy { $0.workspace.name == "Auth workspace" })
    }

    func testShellOnlyWorkspaceRemainsSearchableAndSettledWorkspaceIsAbsent() throws {
        let home = BoardCatalog(snapshot: try BoardTestSupport.homeSnapshot(MobileFixtures()))
        let key = EntityKey(projectId: BoardTestSupport.home, id: "root")
        XCTAssertEqual(home.mainTerminal(in: key)?.kind, "shell")
        XCTAssertEqual(home.searchResults(query: "home").terminals.map { $0.terminal.id }, ["root.1"])
        let value = try snapshot { json in
            json["tasks"] = (json["tasks"] as! [[String: Any]]).map { original in
                var task = original
                if task["id"] as? String == "t42" { task["settled"] = true }
                return task
            }
        }
        let results = BoardCatalog(snapshot: value).searchResults(query: "shared fixture workspace")
        XCTAssertTrue(results.isEmpty)
    }

    func testCheckSlotWaitRemovesAnOtherwiseAttentionRowFromNeedsYou() throws {
        let value = try snapshot { json in
            json["tasks"] = (json["tasks"] as! [[String: Any]]).map { original in
                var task = original
                if task["id"] as? String == "t42" {
                    var status = task["workspace_status"] as! [String: Any]
                    status["check_slot_wait"] = true
                    task["workspace_status"] = status
                }
                return task
            }
        }
        let sections = BoardCatalog(snapshot: value).workspaceSections()
        XCTAssertFalse(sections[0].items.contains { $0.task.id == "t42" })
        XCTAssertTrue(sections[1].items.contains { $0.task.id == "t42" })
    }
}
