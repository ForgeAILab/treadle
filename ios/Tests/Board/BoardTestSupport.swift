import Foundation
@testable import Treadle

@MainActor enum BoardTestSupport {
    static let alpha = "1111222233334444"
    static let beta = "aaaabbbbccccdddd"
    static func context() throws -> (MobileFixtures, FixtureTransport, RemoteClient, SnapshotStore) {
        let fixtures = try MobileFixtures()
        let session = try fixtures.decode(RemoteSession.self, "session.json")
        let transport = FixtureTransport(fixtures: fixtures)
        let mac = PairedMac(machineId: session.machineId, deviceId: session.device.deviceId, name: session.machineName,
                            origin: session.origin, token: "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM",
                            tlsSpkiSha256: try fixtures.decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
        let client = try RemoteClient(credential: mac, transport: transport)
        return (fixtures, transport, client, SnapshotStore(client: client))
    }
    static func reply(_ object: Any, status: Int = 200) throws -> HTTPReply {
        HTTPReply(status: status, data: try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]))
    }
    static func threeProjectSnapshot(_ fixtures: MobileFixtures) throws -> RemoteSnapshot {
        var json = try JSONSerialization.jsonObject(with: fixtures.data("snapshots/all-open.json")) as! [String: Any]
        var projects = json["projects"] as! [[String: Any]]
        var third = projects[1]
        third["project_id"] = "1234567890abcdef"; third["name"] = "Fixture Gamma"
        projects.append(third); json["projects"] = projects
        let tasks = json["tasks"] as! [[String: Any]]
        var thirdTask = tasks.first { $0["project_id"] as? String == beta && $0["id"] as? String == "t42" }!
        thirdTask["project_id"] = "1234567890abcdef"
        thirdTask["title"] = "Fixture Gamma workspace"
        thirdTask["steps"] = [["id": "s1", "title": "Check notification navigation", "status": "working"]]
        var visibleTasks = tasks.filter {
            ($0["project_id"] as? String == alpha && ["t42", "t43", "t50"].contains($0["id"] as? String ?? "")) ||
                ($0["project_id"] as? String == beta && $0["id"] as? String == "t42")
        } + [thirdTask]
        let ownerIndex = visibleTasks.firstIndex { $0["project_id"] as? String == alpha && $0["id"] as? String == "t42" }!
        let guest = visibleTasks.first { $0["project_id"] as? String == alpha && $0["id"] as? String == "t43" }!
        let guestStatus = guest["workspace_status"] as! [String: Any]
        var ownStatus = guestStatus
        ownStatus["key"] = "working"; ownStatus["name"] = "Working"; ownStatus["colour"] = "accent"
        ownStatus["needs"] = NSNull(); ownStatus["source_task"] = NSNull()
        var ownerStatus = visibleTasks[ownerIndex]["workspace_status"] as! [String: Any]
        ownerStatus["agents"] = [
            ["task": "t42", "who": "codex-ios", "now": "Working", "needs": NSNull(), "colour": "accent", "status": ownStatus],
            ["task": "t43", "who": "codex-review", "now": "Needs you", "needs": guestStatus["needs"]!, "colour": "amber", "status": guestStatus]
        ]
        visibleTasks[ownerIndex]["workspace_status"] = ownerStatus
        json["tasks"] = visibleTasks
        json["needs"] = (json["needs"] as! [[String: Any]]).filter { $0["workspace_id"] as? String == "t42" }
        var terminals = json["terminals"] as! [[String: Any]]
        var shell = terminals.first { $0["project_id"] as? String == alpha && $0["id"] as? String == "t42" }!
        shell["id"] = "shell-fixture"; shell["kind"] = "shell"; shell["title"] = "Fixture shell"
        shell["status"] = "idle"; shell["run_id"] = "shell-fixture-run"
        terminals.append(shell); json["terminals"] = terminals
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }
    static let home = "feedfeedfeedfeed"
    static func homeSnapshot(_ fixtures: MobileFixtures) throws -> RemoteSnapshot {
        var json = try JSONSerialization.jsonObject(with: fixtures.data("snapshots/all-open.json")) as! [String: Any]
        var projects = json["projects"] as! [[String: Any]]
        var folder = projects[0]
        folder["project_id"] = home; folder["name"] = "scratch"; folder["git"] = false
        projects.append(folder); json["projects"] = projects
        var tasks = json["tasks"] as! [[String: Any]]
        var root = tasks.first { $0["id"] as? String == "root" }!
        root["project_id"] = home
        var notes = root
        notes["id"] = "notes"; notes["title"] = "Notes"; notes["workspace"] = NSNull()
        var settled = notes
        settled["id"] = "old-notes"; settled["settled"] = true
        tasks += [root, notes, settled]; json["tasks"] = tasks
        var terminals = json["terminals"] as! [[String: Any]]
        var shell = terminals[0]
        shell["project_id"] = home; shell["workspace_id"] = "root"
        shell["id"] = "root.1"; shell["kind"] = "shell"; shell["title"] = "Shell 1"
        shell["status"] = "idle"
        terminals.append(shell); json["terminals"] = terminals
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }
    /// The Home snapshot with Mac activity times relative to `now` and two merged-and-kept workspaces.
    static func timedSnapshot(_ fixtures: MobileFixtures, now: Date = .now) throws -> RemoteSnapshot {
        let minute: Int64 = 60_000
        let base = Int64(now.timeIntervalSince1970 * 1000) / minute * minute
        var json = try JSONSerialization.jsonObject(with: Wire.encode(homeSnapshot(fixtures))) as! [String: Any]
        let times: [String: Int64] = ["\(alpha)/t42": 0, "\(beta)/t42": 3, "\(alpha)/t45": 4, "\(alpha)/t47": 12,
                                      "\(alpha)/t44": 360, "\(alpha)/t48": 480, "\(home)/root": 540,
                                      "\(alpha)/t46": 1560, "\(alpha)/t49": 2900]
        var tasks = json["tasks"] as! [[String: Any]]
        for index in tasks.indices {
            let key = "\(tasks[index]["project_id"] as! String)/\(tasks[index]["id"] as! String)"
            tasks[index].removeValue(forKey: "last_progress_at")
            if let minutes = times[key] { tasks[index]["last_progress_at"] = base - minutes * minute }
            if ["\(alpha)/t46", "\(alpha)/t49"].contains(key) {
                var status = tasks[index]["workspace_status"] as! [String: Any]
                status["key"] = "merged"; status["name"] = "Merged"; status["needs"] = NSNull()
                tasks[index]["workspace_status"] = status
            }
        }
        json["tasks"] = tasks
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }
    static func report(id: String = "t47") throws -> HTTPReply {
        try reply([
            "id": id, "title": "Retained fixture report", "branch": "fixture/retained", "settled_at": 1800000000000,
            "elapsed_ms": 12000, "progress": ["done": 1, "total": 1],
            "agents": [["task": id, "title": "Retained fixture agent", "status": "done", "phase": "complete",
                        "progress": ["done": 1, "total": 1], "steps": [["id": "s1", "title": "Keep report", "status": "done",
                        "summary": "Retained after worktree removal", "verification": "Fixture passed"]]]],
            "diff": ["files": 1, "insertions": 3, "deletions": 1],
            "files": [["path": "README.md", "insertions": 3, "deletions": 1, "untracked": false]],
            "commits": [["sha": String(repeating: "a", count: 40), "subject": "Retain fixture facts", "at": 1800000000000]],
            "merged": true, "cleanup": "Worktree removed"
        ])
    }
    static func diff(patch: String = "diff --git a/README.md b/README.md\n+Retained fixture prose\n") throws -> HTTPReply {
        try reply(["stat": ["files": 1, "insertions": 1, "deletions": 0],
                   "files": [["path": "README.md", "insertions": 1, "deletions": 0, "untracked": false]], "patch": patch])
    }
    static func log(key: EntityKey, offset: Int, bytes: Data, reset: Bool = false) throws -> HTTPReply {
        try reply(["project_id": key.projectId, "task_id": key.id, "kind": "check", "log_id": "fixture-log",
                   "offset": offset, "next_offset": offset + bytes.count, "data_base64": bytes.base64EncodedString(),
                   "eof": false, "reset": reset])
    }
}
