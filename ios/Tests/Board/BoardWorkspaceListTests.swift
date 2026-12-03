import XCTest
@testable import Treadle

@MainActor final class BoardWorkspaceListTests: XCTestCase {
    private let now: Int64 = 1_800_000_000_000
    private let minute: Int64 = 60_000

    /// The fixture with no `last_progress_at` on any task, as an older Mac sends it, then `edit`.
    private func snapshot(_ base: RemoteSnapshot? = nil, _ edit: (inout [String: Any]) -> Void = { _ in }) throws -> RemoteSnapshot {
        let original = try base ?? MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(original)) as? [String: Any])
        json["tasks"] = (json["tasks"] as! [[String: Any]]).map { var task = $0; task.removeValue(forKey: "last_progress_at"); return task }
        edit(&json)
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }
    private func edit(_ json: inout [String: Any], project: String = BoardTestSupport.alpha, _ id: String,
                      _ change: (inout [String: Any]) -> Void) {
        var tasks = json["tasks"] as! [[String: Any]]
        let index = tasks.firstIndex { $0["project_id"] as? String == project && $0["id"] as? String == id }!
        change(&tasks[index]); json["tasks"] = tasks
    }
    private func merged(_ task: inout [String: Any]) {
        var status = task["workspace_status"] as! [String: Any]
        status["key"] = "merged"; status["name"] = "Merged"; status["needs"] = NSNull()
        task["workspace_status"] = status
    }
    private func ids(_ items: [BoardWorkspaceItem]) -> [String] { items.map { "\($0.task.projectId == BoardTestSupport.beta ? "b" : $0.task.projectId == BoardTestSupport.home ? "h" : "a")/\($0.task.id)" } }

    func testTheTabBarHasWorkspacesThenMerge() {
        XCTAssertEqual(AppTab.allCases.map(\.title), ["Workspaces", "Merge"])
        XCTAssertEqual(AppTab.allCases.map(\.icon), [.list, .gitMerge])
    }

    func testOneListHoldsEveryUnsettledWorkspaceOfEveryProjectWithDefaultRows() throws {
        let fixtures = try MobileFixtures()
        let catalog = BoardCatalog(snapshot: try BoardTestSupport.homeSnapshot(fixtures))
        let items = catalog.workspaceList()
        XCTAssertEqual(Set(ids(items)), ["a/root", "a/t42", "a/t44", "a/t45", "a/t46", "a/t47", "a/t48", "a/t49", "a/t50",
                                         "b/root", "b/t42", "h/root", "h/notes"])
        XCTAssertEqual(items.count, Set(items.map(\.key)).count, "A guest never gets its own row")
        let defaults = items.filter { $0.task.id == "root" }
        XCTAssertEqual(defaults.map(\.name), ["Default", "Default", "Default"])
        XCTAssertTrue(defaults.allSatisfy { StatusMark(task: $0.task).icon == .house })
        XCTAssertEqual(Set(defaults.map(\.projectName)), ["Fixture Alpha", "Fixture Beta", "Home"])
        XCTAssertEqual(items.first { $0.task.id == "notes" }?.projectName, "Home")
        XCTAssertEqual(catalog.listProjects.map(\.projectId), [BoardTestSupport.home, BoardTestSupport.alpha, BoardTestSupport.beta])
        XCTAssertEqual(catalog.listProjects.map { catalog.projectName($0.projectId) }, ["Home", "Fixture Alpha", "Fixture Beta"])
    }

    func testNameFollowsTheMacRule() throws {
        let value = try snapshot { json in
            edit(&json, "t44") { $0["label"] = "plan-label" }
            edit(&json, "t45") { $0["branch"] = NSNull() }
            edit(&json, "t46") { $0["label"] = "  " }
            edit(&json, "root") { $0["label"] = "ignored" }
        }
        let byId = Dictionary(uniqueKeysWithValues: BoardCatalog(snapshot: value).workspaceList(project: BoardTestSupport.alpha)
            .map { ($0.task.id, $0.name) })
        XCTAssertEqual(byId["t44"], "plan-label")
        XCTAssertEqual(byId["t45"], "Fixture review")
        XCTAssertEqual(byId["t46"], "t46", "A blank label falls back to the branch without treadle/")
        XCTAssertEqual(byId["root"], "Default")
    }

    func testProjectFilterIsLocalAndShowsOnlyThatProject() throws {
        let catalog = BoardCatalog(snapshot: try snapshot())
        XCTAssertEqual(ids(catalog.workspaceList(project: BoardTestSupport.beta)), ["b/root", "b/t42"])
        XCTAssertTrue(catalog.workspaceList(project: BoardTestSupport.alpha).allSatisfy { $0.task.projectId == BoardTestSupport.alpha })
        XCTAssertEqual(catalog.workspaceList(project: nil).count, catalog.workspaceList().count)
    }

    func testSearchMatchesNameIdBranchTitleAndProjectIgnoringCase() throws {
        let value = try snapshot { json in edit(&json, "t44") { $0["label"] = "Plan-Label" } }
        let catalog = BoardCatalog(snapshot: value)
        XCTAssertEqual(ids(catalog.workspaceList(search: "plan-LABEL")), ["a/t44"])
        XCTAssertEqual(ids(catalog.workspaceList(search: "T44")), ["a/t44"], "The task id and branch match")
        XCTAssertEqual(ids(catalog.workspaceList(search: "unsupported")), ["a/t48"], "The title matches")
        XCTAssertEqual(ids(catalog.workspaceList(search: "fixture beta")), ["b/root", "b/t42"], "The project name matches")
        XCTAssertEqual(ids(catalog.workspaceList(search: "treadle/")), [], "The branch matches without treadle/")
        XCTAssertEqual(ids(catalog.workspaceList(search: "default")), ["a/root", "b/root"])
        XCTAssertEqual(ids(catalog.workspaceList(project: BoardTestSupport.beta, search: "t42")), ["b/t42"])
        XCTAssertEqual(catalog.workspaceList(search: "  ").count, catalog.workspaceList().count)
        let home = BoardCatalog(snapshot: try BoardTestSupport.homeSnapshot(MobileFixtures()))
        XCTAssertEqual(Set(ids(home.workspaceList(search: "home"))), ["h/root", "h/notes"])
        XCTAssertEqual(Set(ids(home.workspaceList(search: "SCRATCH"))), ["h/root", "h/notes"])
    }

    func testOrderIsLiveNewestThenLiveWithoutTimeByNameThenMergedNewest() throws {
        let value = try snapshot { json in
            edit(&json, "t42") { $0["last_progress_at"] = now - 60 * minute }
            edit(&json, "t43") { $0["last_progress_at"] = now - minute }
            edit(&json, "t45") { $0["last_progress_at"] = now - 4 * minute }
            edit(&json, "t44") { $0["last_progress_at"] = now - 30 * minute }
            edit(&json, project: BoardTestSupport.beta, "t42") { $0["last_progress_at"] = now - 120 * minute }
            edit(&json, "t46") { merged(&$0); $0["last_progress_at"] = now - 10 * minute }
            edit(&json, "t47") { merged(&$0); $0["last_progress_at"] = now - 5 * minute }
            edit(&json, "t49") { merged(&$0) }
        }
        let catalog = BoardCatalog(snapshot: value)
        XCTAssertEqual(ids(catalog.workspaceList()), [
            "a/t42", "a/t45", "a/t44", "b/t42",
            "a/root", "b/root", "a/t48", "a/t50",
            "a/t47", "a/t46", "a/t49"
        ])
        let owner = try XCTUnwrap(catalog.workspaceList().first)
        XCTAssertEqual(owner.lastActivity, now - minute, "A workspace's time is the newest among it and its agents")
        XCTAssertTrue(catalog.workspaceList().last?.isMerged ?? false)
    }

    func testMissingLastProgressDecodesAsNoTime() throws {
        let fixture = try snapshot()
        XCTAssertTrue(fixture.tasks.allSatisfy { $0.lastProgressAt == nil }, "A task without last_progress_at decodes as no time")
        XCTAssertTrue(BoardCatalog(snapshot: fixture).workspaceList().allSatisfy { $0.lastActivity == nil })
        let timed = try snapshot { json in edit(&json, "t45") { $0["last_progress_at"] = now } }
        XCTAssertEqual(timed.tasks.first { $0.projectId == BoardTestSupport.alpha && $0.id == "t45" }?.lastProgressAt, now)
        let roundTrip = try Wire.decode(RemoteSnapshot.self, from: Wire.encode(timed))
        XCTAssertEqual(roundTrip.tasks.first { $0.projectId == BoardTestSupport.alpha && $0.id == "t45" }?.lastProgressAt, now)
    }

    func testTimeLabelsReadNowThenMinutesHoursAndDays() {
        let at = Date(timeIntervalSince1970: Double(now) / 1000)
        XCTAssertNil(BoardAge.label(nil, now: at))
        XCTAssertEqual(BoardAge.label(now, now: at), "now")
        XCTAssertEqual(BoardAge.label(now - 59_000, now: at), "now")
        XCTAssertEqual(BoardAge.label(now + 5 * minute, now: at), "now", "A Mac clock ahead of the phone never reads negative")
        XCTAssertEqual(BoardAge.label(now - minute, now: at), "1m")
        XCTAssertEqual(BoardAge.label(now - 4 * minute, now: at), "4m")
        XCTAssertEqual(BoardAge.label(now - 59 * minute, now: at), "59m")
        XCTAssertEqual(BoardAge.label(now - 60 * minute, now: at), "1h")
        XCTAssertEqual(BoardAge.label(now - 6 * 60 * minute, now: at), "6h")
        XCTAssertEqual(BoardAge.label(now - (24 * 60 - 1) * minute, now: at), "23h")
        XCTAssertEqual(BoardAge.label(now - 24 * 60 * minute, now: at), "1d")
        XCTAssertEqual(BoardAge.label(now - 2 * 24 * 60 * minute, now: at), "2d")
        XCTAssertEqual(BoardAge.label(now, now: at, showsNow: false), "0m", "Need ages use the Mac format without now")
        XCTAssertNil(BoardAge.label(nil, now: at, showsNow: false))
    }

    func testInboxListsEveryNeedOldestFirstWithUntimedNeedsLast() throws {
        let value = try snapshot()
        XCTAssertEqual(value.needs.first { $0.taskId == "t43" }?.since, 1_793_519_760_000)
        XCTAssertNil(value.needs.first { $0.taskId == "t49" }?.since, "A need without since decodes as no time")
        let catalog = BoardCatalog(snapshot: value)
        let inbox = catalog.inbox
        XCTAssertEqual(inbox.count, value.needs.count)
        XCTAssertEqual(inbox.map(\.need.taskId), ["t48", "t47", "t45", "t44", "t43", "t49"])
        let guest = try XCTUnwrap(inbox.first { $0.need.taskId == "t43" })
        XCTAssertEqual(guest.workspace, EntityKey(projectId: BoardTestSupport.alpha, id: "t42"))
        XCTAssertEqual(guest.name, "t42")
        XCTAssertEqual(guest.projectName, "Fixture Alpha")
        XCTAssertEqual(guest.need.prompt, "Allow the fixture adapter to read the selected file?")
    }
}
