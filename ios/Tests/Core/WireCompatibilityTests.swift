import Foundation
import XCTest
@testable import Treadle

@MainActor final class WireCompatibilityTests: XCTestCase {
    private let requiredScope = ["needs", "approvals", "merge", "terminal"]

    private func object(_ data: Data) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }
    private func data(_ object: [String: Any]) throws -> Data {
        try JSONSerialization.data(withJSONObject: object)
    }
    private func mac(_ fixtures: MobileFixtures) throws -> PairedMac {
        let session = try fixtures.decode(RemoteSession.self, "session.json")
        return try PairedMac(machineId: session.machineId, deviceId: session.device.deviceId, name: session.machineName,
                         origin: session.origin, token: String(repeating: "A", count: 43),
                         tlsSpkiSha256: fixtures.decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
    }

    func testFutureSessionFixtureOffersOnlyKnownActions() throws {
        let session = try MobileFixtures().decode(RemoteSession.self, "compatibility/session.json")
        XCTAssertEqual(session.capabilities.actions, ActionKind.allCases)
        XCTAssertTrue(session.device.scope.isV1)
        XCTAssertNil(ActionKind(rawValue: "future_action"))
    }

    func testScopeRequiresEveryV1ActionAndAllOpenProjects() async throws {
        let fixtures = try MobileFixtures()
        let scopes = [requiredScope + ["future_scope"]] + requiredScope.map { missing in
            requiredScope.filter { $0 != missing } + ["future_scope"]
        }
        for actions in scopes {
            let valid = actions == scopes[0]
            let scope = RemoteScope(projects: "all_open", actions: actions)
            XCTAssertEqual(scope.isV1, valid, "\(actions)")

            var session = try object(fixtures.data("session.json"))
            var device = try XCTUnwrap(session["device"] as? [String: Any])
            device["scope"] = ["projects": "all_open", "actions": actions]
            session["device"] = device
            let transport = FixtureTransport(fixtures: fixtures)
            transport.scripted = [HTTPReply(status: 200, data: try data(session))]
            let client = try RemoteClient(credential: mac(fixtures), transport: transport)
            do {
                _ = try await client.session()
                XCTAssertTrue(valid, "Missing v1 scope action accepted: \(actions)")
            } catch {
                XCTAssertFalse(valid, "Extra scope action rejected: \(error)")
                XCTAssertEqual(error as? CoreError, .invalidIdentity)
            }

            let response = try fixtures.response("pairing/exchanges.json", named: "submit_qr")
            var credential = try object(response.data)
            credential["scope"] = ["projects": "all_open", "actions": actions]
            transport.scripted = [HTTPReply(status: 200, data: try data(credential))]
            let vault = FixtureVault()
            let pairing = PairingCoordinator(transport: transport, vault: vault, now: { 1793520002000 })
            let paired = try await pairing.submit(fixtures.decode(PairingQR.self, "pairing/qr.json"), deviceName: "Phone")
            XCTAssertEqual(paired != nil, valid, "\(actions)")
            XCTAssertEqual(vault.macs.count, valid ? 1 : 0)
        }
        XCTAssertFalse(RemoteScope(projects: "future_projects", actions: requiredScope + ["future_scope"]).isV1)
    }

    func testUnknownEventBetweenKnownChangesKeepsStreamConnected() async throws {
        let fixtures = try MobileFixtures()
        let transport = FixtureTransport(fixtures: fixtures)
        transport.messages = [try fixtures.data("events/replacements.json"),
                              Data(#"{"type":"future_event","version":99,"cursor":{"seq":999},"payload":[1,2,3]}"#.utf8),
                              try fixtures.data("events/removals.json")]
        let store = SnapshotStore(client: try RemoteClient(credential: mac(fixtures), transport: transport))
        var delivered: [UInt64] = []
        store.onUpdated = { delivered.append($0.cursor.seq) }
        store.start()
        defer { store.stop() }
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        while store.snapshot?.cursor.seq != 12, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(delivered, [11, 12])
        XCTAssertEqual(store.snapshot?.cursor.seq, 12)
        XCTAssertEqual(store.connection, .connected)
        XCTAssertEqual(transport.sockets.count, 1)
        XCTAssertEqual(transport.sockets.first?.closed, false)
    }

    func testUnknownEventDoesNotNeedABaselineOrAdvanceTheCursor() throws {
        let event = try Wire.decode(RemoteEvent.self, from: Data(#"{"type":"future_event"}"#.utf8))
        var reducer = SnapshotReducer()
        XCTAssertTrue(try reducer.apply(event).isEmpty)
        XCTAssertNil(reducer.snapshot)
        let baseline = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        try reducer.replace(baseline)
        XCTAssertTrue(try reducer.apply(event).isEmpty)
        XCTAssertEqual(reducer.snapshot?.cursor, baseline.cursor)
    }

    func testKnownEventVersionsAndMalformedPayloadsStillFail() throws {
        let fixtures = try MobileFixtures()
        for file in ["ready", "snapshot"] {
            var event = try object(fixtures.data("events/\(file).json"))
            if file == "snapshot" {
                var snapshot = try XCTUnwrap(event["snapshot"] as? [String: Any])
                snapshot["version"] = 2
                event["snapshot"] = snapshot
            } else { event["version"] = 2 }
            XCTAssertThrowsError(try Wire.decode(RemoteEvent.self, from: data(event))) {
                XCTAssertEqual($0 as? CoreError, .unsupportedVersion)
            }
        }
        for malformed in [#"{"type":"changes"}"#, #"{"type":42}"#, #"{}"#] {
            XCTAssertThrowsError(try Wire.decode(RemoteEvent.self, from: Data(malformed.utf8)))
        }
    }

    func testUnknownTaskStatusesMergeCheckAndStepKindDecodeNeutrally() throws {
        let baseline = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        var json = try object(Wire.encode(XCTUnwrap(baseline.tasks.first)))
        json["status"] = "future_status"
        json["activity_status"] = "future_activity"
        json["phase"] = "future_phase"
        var workspace = try XCTUnwrap(json["workspace_status"] as? [String: Any])
        workspace["key"] = "future_status"
        workspace["gate"] = "future_gate"
        workspace["merge"] = ["key": "future_merge", "name": "Future merge", "position": NSNull()]
        json["workspace_status"] = workspace
        json["merge"] = ["key": "future_merge", "position": NSNull(), "reason": NSNull(), "when_ready": false, "settle": false]
        json["check"] = ["state": "future_check", "command": "check", "log_available": false]
        json["plan"] = ["required": false, "state": "future_plan"]
        json["review"] = ["state": "future_review", "summary": NSNull(), "requested_at": 1, "finished_at": NSNull()]
        json["steps"] = [["id": "1", "kind": "future_kind", "title": "Future step", "status": "future_step",
                          "summary": NSNull(), "verification": NSNull(), "note": NSNull()]]
        json["last_progress_at"] = NSNull()
        let task = try Wire.decode(RemoteTask.self, from: data(json))
        XCTAssertEqual(task.status, "future_status")
        XCTAssertEqual(task.activityStatus, "future_activity")
        XCTAssertEqual(task.phase, "future_phase")
        XCTAssertEqual(task.merge.key, "future_merge")
        XCTAssertEqual(task.workspaceStatus.merge.key, "future_merge")
        XCTAssertEqual(task.workspaceStatus.gate, "future_gate")
        XCTAssertEqual(task.check?.state, "future_check")
        XCTAssertEqual(task.plan.state, "future_plan")
        XCTAssertEqual(task.review?.state, "future_review")
        XCTAssertEqual(task.steps.first?.kind, "future_kind")
        XCTAssertEqual(task.steps.first?.status, "future_step")
        XCTAssertNil(task.lastProgressAt)
        for mark in [StatusMark(task: task), StatusMark(key: task.status),
                     StatusMark(key: task.activityStatus, context: .agent), StatusMark(key: task.merge.key),
                     StatusMark(check: try XCTUnwrap(task.check))] {
            XCTAssertNil(mark.dot)
            XCTAssertNil(mark.trailing)
            XCTAssertFalse(mark.mergedCheck)
        }
    }

    func testUnknownNeedKindDecodesWithANeutralMark() throws {
        let baseline = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        var json = try object(Wire.encode(XCTUnwrap(baseline.needs.first)))
        json["kind"] = "future_need"
        let need = try Wire.decode(RemoteNeed.self, from: data(json))
        XCTAssertEqual(need.kind, "future_need")
        for mark in [StatusMark(need: need), StatusMark(need: need, task: baseline.tasks.first)] {
            XCTAssertEqual(mark.colourRole, .muted)
            XCTAssertNil(mark.dot)
            XCTAssertNil(mark.trailing)
        }
    }

    func testUnknownActionOutcomeStatesPreserveDraftAndRequireRefresh() async throws {
        let fixtures = try MobileFixtures()
        let reply = try fixtures.response("actions/tell-outcomes.json", named: "tell_delivered")
        let document = try object(fixtures.data("actions/tell-outcomes.json"))
        let cases = try XCTUnwrap(document["cases"] as? [[String: Any]])
        let entry = try XCTUnwrap(cases.first { $0["name"] as? String == "tell_delivered" })
        let request = try XCTUnwrap(entry["request"] as? [String: Any])
        let action = try Wire.decode(RemoteAction.self, from: data(XCTUnwrap(request["body"] as? [String: Any])))
        let key = EntityKey(projectId: action.projectId, id: action.target)
        for field in ["state", "delivery"] {
            var json = try object(reply.data)
            if field == "state" { json["state"] = "future_outcome"; json["result"] = NSNull() }
            else {
                var result = try XCTUnwrap(json["result"] as? [String: Any])
                result["delivery"] = ["state": "future_delivery", "reason": NSNull()]
                json["result"] = result
            }
            let bytes = try data(json)
            let outcome = try Wire.decode(ActionOutcome.self, from: bytes)
            XCTAssertEqual(outcome.label, "Unknown")
            XCTAssertTrue(outcome.preservesDraft)
            let transport = FixtureTransport(fixtures: fixtures)
            transport.scripted = [HTTPReply(status: 200, data: bytes)]
            let coordinator = ActionCoordinator()
            coordinator.drafts[key] = "Keep this reply"
            let client = try RemoteClient(credential: mac(fixtures), transport: transport)
            await coordinator.submit(action, client: client)
            guard case .outcome(let accepted) = coordinator.state else { return XCTFail("Unknown outcome should be shown") }
            XCTAssertEqual(accepted.label, "Unknown")
            XCTAssertEqual(coordinator.drafts[key], "Keep this reply")
            let another = try RemoteAction(target: key, action: .tell,
                context: XCTUnwrap(fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json").tasks.first).context,
                body: ["text": .string("Another reply")])
            await coordinator.submit(another, client: client)
            XCTAssertEqual(transport.requests.count, 1, "Inspect unknown results before another action")
        }
    }
}
