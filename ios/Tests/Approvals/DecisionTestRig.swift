import XCTest
@testable import Treadle

@MainActor struct DecisionTestRig {
    let fixtures: MobileFixtures
    let transport: I2FixtureTransport
    let session: DecisionSession
    init() async throws {
        fixtures = try MobileFixtures()
        let wire = try fixtures.decode(RemoteSession.self, "session.json")
        let credential = PairedMac(machineId: wire.machineId, deviceId: wire.device.deviceId,
                                   name: wire.machineName, origin: wire.origin, token: String(repeating: "A", count: 43),
                                   tlsSpkiSha256: try fixtures.decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
        transport = I2FixtureTransport(fixtures: fixtures)
        let client = try RemoteClient(credential: credential, transport: transport)
        let store = SnapshotStore(client: client)
        try await store.refresh()
        session = DecisionSession(store: store, actions: ActionCoordinator(), client: client)
    }
    func task(_ id: String) throws -> RemoteTask {
        try XCTUnwrap(session.store.snapshot?.tasks.first { $0.projectId == "1111222233334444" && $0.id == id })
    }
    func json(_ value: Any) throws -> HTTPReply {
        HTTPReply(status: 200, data: try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed, .sortedKeys]))
    }
    func detail(_ id: String, documents: [[String: Any]]? = nil) throws -> HTTPReply {
        let task = try task(id)
        var value = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(task)) as? [String: Any])
        value["remote_context"] = value["context"]
        var plan = try XCTUnwrap(value["plan"] as? [String: Any])
        plan["notes"] = ["Fixture plan note: retain exact prompt options."]
        if let documents { plan["documents"] = documents }
        value["plan"] = plan
        return try json(value)
    }
    func plan(_ file: String = "plans/two-documents.json") throws -> HTTPReply {
        HTTPReply(status: 200, data: try fixtures.data(file))
    }
    func report(_ id: String) throws -> [String: Any] {
        ["id": id, "branch": try task(id).branch ?? "", "files": [
            ["path": "src/fixture.rs", "insertions": 12, "deletions": 3]
        ], "agents": []]
    }
    func preview(_ id: String) throws -> HTTPReply {
        let task = try task(id)
        return try json(["base": "main", "base_sha": task.context.baseSha!, "head_sha": task.context.headSha!,
                         "report": report(id), "tasks": [["id": id, "title": task.title]],
                         "checks": ["fixture-check"], "conflicts": [], "conflict_preview": "No conflicts against main",
                         "blockers": [], "remote_context": JSONSerialization.jsonObject(with: Wire.encode(task.context))])
    }
    func outcome(for action: RemoteAction, named name: String, file: String = "actions/dispatch.json") throws -> HTTPReply {
        let response = try fixtures.response(file, named: name)
        var value = try XCTUnwrap(JSONSerialization.jsonObject(with: response.data) as? [String: Any])
        value["request_id"] = action.requestId
        return HTTPReply(status: response.status, data: try JSONSerialization.data(withJSONObject: value))
    }
}

@MainActor final class I2FixtureTransport: RemoteTransport {
    let fixtures: MobileFixtures
    private let fallback: FixtureTransport
    var scripted: [HTTPReply] = []
    var requests: [URLRequest] = []
    var tellDelivery = "delivered"
    var loseNextResult = false
    var staleNextAction = false
    var pendingNextAction = false
    var outcomes: [String: HTTPReply] = [:]
    var planDelay: Duration?
    var agentIdentities: [EntityKey: String] = [:]
    init(fixtures: MobileFixtures) { self.fixtures = fixtures; fallback = FixtureTransport(fixtures: fixtures) }
    private func json(_ body: Any, status: Int = 200) throws -> HTTPReply {
        HTTPReply(status: status, data: try JSONSerialization.data(withJSONObject: body, options: [.fragmentsAllowed]))
    }
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply {
        requests.append(request)
        if request.url?.lastPathComponent == "plan", let planDelay { try await Task.sleep(for: planDelay) }
        if !scripted.isEmpty { return scripted.removeFirst() }
        let parts = request.url!.path.split(separator: "/").map(String.init)
        if request.httpMethod == "POST", parts.last == "actions" {
            let action = try Wire.decode(RemoteAction.self, from: XCTUnwrap(request.httpBody))
            let file = action.action == .tell ? "actions/tell-outcomes.json" : "actions/dispatch.json"
            let name = action.action == .tell ? "tell_\(tellDelivery)" : action.action.rawValue
            var reply = try fixtures.response(file, named: name)
            if staleNextAction {
                staleNextAction = false
                reply = try fixtures.response("errors/stale-actions.json", named: "\(action.action.rawValue)_stale")
            } else {
                var body = try XCTUnwrap(JSONSerialization.jsonObject(with: reply.data) as? [String: Any])
                body["request_id"] = action.requestId
                if pendingNextAction { pendingNextAction = false; body["state"] = "pending"; body["result"] = NSNull() }
                reply = try json(body, status: body["state"] as? String == "pending" ? 202 : reply.status)
            }
            outcomes[action.requestId] = reply
            if loseNextResult { loseNextResult = false; throw CoreError.disconnected }
            return reply
        }
        if parts.count == 6, parts[3] == "actions", let reply = outcomes[parts.last!] { return reply }
        if parts.count == 5, parts[3] == "actions", let reply = outcomes[parts.last!] { return reply }
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        if parts.count >= 3, parts[0...1] == ["api", "tasks"],
           let task = snapshot.tasks.first(where: { $0.id == parts[2] && $0.projectId == request.value(forHTTPHeaderField: "X-Treadle-Project") }) {
            if parts.count == 3 {
                var body = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(task)) as? [String: Any])
                if let agent = agentIdentities[task.key] { body["agent"] = agent }
                body["remote_context"] = body["context"]
                var plan = try XCTUnwrap(body["plan"] as? [String: Any])
                plan["notes"] = ["Fixture note: preserve exact options and verify each decision."]
                body["plan"] = plan
                return try json(body)
            }
            if parts.count == 4, parts.last == "plan" {
                return HTTPReply(status: 200, data: try fixtures.data("plans/two-documents.json"))
            }
            let report: [String: Any] = ["id": task.workspace ?? task.id, "branch": task.branch ?? "", "files": [
                ["path": "src/fixture.rs", "insertions": 12, "deletions": 3]
            ], "agents": []]
            if parts.last == "report" { return try json(report) }
            if parts.last == "evidence" {
                return try json([["id": "ev:fixture", "task": task.id, "step": "1", "label": "Fixture check output",
                                  "kind": "terminal", "plain": "fixture-check\nPASS"]])
            }
            if parts.last == "preview" {
                let member = try JSONSerialization.jsonObject(with: Wire.encode(task))
                return try json(["base": "main", "base_sha": task.context.baseSha!, "head_sha": task.context.headSha!,
                                 "report": report, "tasks": [member], "checks": ["fixture-check"], "conflicts": [],
                                 "conflict_preview": "No conflicts against main", "blockers": [],
                                 "remote_context": JSONSerialization.jsonObject(with: Wire.encode(task.context))])
            }
            if parts.last == "check-slot" { return try json(NSNull()) }
        }
        if parts.last == "log" {
            let query = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)?.queryItems
            let kind = query?.first { $0.name == "kind" }?.value
            let name = kind == "merge" ? "removed_worktree_merge_log" : parts.contains("t47") ? "settled_failed_check" : "running_check"
            return try fixtures.response("logs/reads.json", named: name)
        }
        return try await fallback.send(request, limit: limit)
    }
    func open(_ request: URLRequest) throws -> any RemoteSocket { try fallback.open(request) }
}
