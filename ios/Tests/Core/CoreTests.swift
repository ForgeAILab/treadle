import CryptoKit
import Foundation
import Security
import UserNotifications
import XCTest
@testable import Treadle

@MainActor final class CoreTests: XCTestCase {
    private let project = "1111222233334444"
    private func fixtures() throws -> MobileFixtures { try MobileFixtures() }
    private func baseline() throws -> RemoteSnapshot { try fixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json") }
    private func mac() throws -> PairedMac {
        let s = try fixtures().decode(RemoteSession.self, "session.json")
        return PairedMac(machineId: s.machineId, deviceId: s.device.deviceId, name: s.machineName,
                         origin: s.origin, token: "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM",
                         tlsSpkiSha256: try fixtures().decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
    }
    private func exchange(_ file: String, _ name: String) throws -> [String: Any] {
        let d = try XCTUnwrap(JSONSerialization.jsonObject(with: fixtures().data(file)) as? [String: Any])
        return try XCTUnwrap((d["cases"] as? [[String: Any]])?.first { $0["name"] as? String == name })
    }
    private func fixtureAction(_ file: String, _ name: String) throws -> RemoteAction {
        let request = try XCTUnwrap(exchange(file, name)["request"] as? [String: Any])
        return try Wire.decode(RemoteAction.self, from: JSONSerialization.data(withJSONObject: XCTUnwrap(request["body"])))
    }
    func testFixtureManifestBytesAndDigests() async throws {
        struct Manifest: Decodable { let files: [File]; struct File: Decodable { let path: String; let byteLength: Int; let sha256: String } }
        let f = try fixtures()
        for item in try f.decode(Manifest.self, "fixture-manifest.json").files {
            let bytes = try f.data(item.path)
            XCTAssertEqual(bytes.count, item.byteLength, item.path)
            XCTAssertEqual(SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined(), item.sha256, item.path)
        }
    }
    func testProjectQualifiedIdentityAndInheritedNeed() async throws {
        let s = try baseline()
        XCTAssertEqual(s.tasks.filter { $0.id == "root" }.count, 2)
        XCTAssertEqual(s.tasks.filter { $0.id == "t42" }.count, 2)
        var reducer = SnapshotReducer(); try reducer.replace(s)
        XCTAssertEqual(reducer.tasks.count, s.tasks.count)
        let host = try XCTUnwrap(reducer.tasks[EntityKey(projectId: project, id: "t42")])
        XCTAssertEqual(host.workspaceStatus.sourceTask, "t43")
        XCTAssertEqual(s.needs.first { $0.needId == host.context.needId }?.source.id, "t43")
        XCTAssertEqual(host.workspaceStatus.name, "Needs you")
    }
    func testSnapshotsAndAllNeedsDecode() async throws {
        let f = try fixtures()
        let empty = try f.decode(RemoteSnapshot.self, "snapshots/empty.json")
        XCTAssertTrue(empty.projects.isEmpty)
        XCTAssertTrue(try f.decode(RemoteSnapshot.self, "snapshots/selected-project.json").tasks.allSatisfy { $0.projectId == project })
        let needs = try f.decode([RemoteNeed].self, "needs/catalog.json")
        XCTAssertEqual(Set(needs.map(\.kind)).count, 11)
        let unsupported = try XCTUnwrap(needs.first { $0.kind == "unsupported" })
        XCTAssertFalse(unsupported.textReply)
        XCTAssertEqual(unsupported.options.count, 1)
        XCTAssertNil(unsupported.options[0].action)
        XCTAssertEqual(unsupported.options[0].label, "Open terminal")
    }
    func testUnknownFieldsIgnoredButVersionRejected() async throws {
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: fixtures().data("session.json")) as? [String: Any])
        json["new_field"] = ["x": 1]
        _ = try Wire.decode(RemoteSession.self, from: JSONSerialization.data(withJSONObject: json))
        json["version"] = 2
        XCTAssertThrowsError(try Wire.decode(RemoteSession.self, from: JSONSerialization.data(withJSONObject: json))) {
            XCTAssertEqual($0 as? CoreError, .unsupportedVersion)
        }
    }
    func testReplaceRemoveDuplicateAndHeartbeatScenario() async throws {
        let f = try fixtures(); var reducer = SnapshotReducer(); try reducer.replace(baseline())
        let ready = try f.decode(RemoteEvent.self, "events/ready.json")
        XCTAssertTrue(try reducer.apply(ready).isEmpty)
        XCTAssertEqual(reducer.snapshot?.cursor.seq, 10)
        let replacement = try f.decode(RemoteEvent.self, "events/replacements.json")
        XCTAssertEqual(try reducer.apply(replacement).count, 3)
        XCTAssertTrue(try reducer.apply(replacement).isEmpty)
        _ = try reducer.apply(f.decode(RemoteEvent.self, "events/removals.json"))
        _ = try reducer.apply(f.decode(RemoteEvent.self, "events/heartbeat.json"))
        XCTAssertEqual(reducer.snapshot?.cursor.seq, 12)
        XCTAssertEqual(reducer.snapshot?.projects.map(\.projectId), [project])
        XCTAssertEqual(reducer.snapshot?.needs.count, 5)
        XCTAssertNil(reducer.tasks[EntityKey(projectId: project, id: "t43")])
        XCTAssertNil(reducer.tasks[EntityKey(projectId: project, id: "t42")]?.workspaceStatus.sourceTask)
    }
    func testDeltaUpdatesAppendAndRemoveWithoutReorderingSnapshotItems() throws {
        let original = try baseline()
        var reducer = SnapshotReducer(); try reducer.replace(original)
        var sequence = original.cursor.seq
        func record<T: Codable>(_ value: T, replacing fields: [String: Any]) throws -> T {
            var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(value)) as? [String: Any])
            json.merge(fields) { _, new in new }
            return try Wire.decode(T.self, from: JSONSerialization.data(withJSONObject: json))
        }
        func delta(projects: [RemoteProject] = [], tasks: [RemoteTask] = [], needs: [RemoteNeed] = [],
                   terminals: [RemoteTerminal] = [], removed: [RemoteEvent.Changes.Removal] = []) -> RemoteEvent {
            sequence += 1
            return .changes(.init(cursor: RemoteCursor(epoch: original.cursor.epoch, seq: sequence),
                at: original.capturedAt + Int64(sequence - original.cursor.seq), projects: projects, tasks: tasks,
                needs: needs, terminals: terminals, removed: removed, attention: []))
        }

        let updatedTask = try record(original.tasks[1], replacing: ["title": "Updated workspace title"])
        _ = try reducer.apply(delta(tasks: [updatedTask]))
        let updated = try XCTUnwrap(reducer.snapshot)
        XCTAssertEqual(updated.projects.map(\.projectId), original.projects.map(\.projectId))
        XCTAssertEqual(updated.tasks.map(\.key), original.tasks.map(\.key))
        XCTAssertEqual(updated.needs.map(\.key), original.needs.map(\.key))
        XCTAssertEqual(updated.terminals.map(\.key), original.terminals.map(\.key))
        XCTAssertEqual(updated.tasks[1].title, "Updated workspace title")

        let project = try record(original.projects[0], replacing: ["project_id": "9999aaaabbbbcccc", "name": "Appended project"])
        let task = try record(original.tasks[0], replacing: ["id": "t9999", "title": "Appended workspace"])
        let need = try record(original.needs[0], replacing: ["need_id": "need:order:new"])
        let terminal = try record(original.terminals[0], replacing: ["id": "shell-order-new", "kind": "shell"])
        _ = try reducer.apply(delta(projects: [project], tasks: [task], needs: [need], terminals: [terminal]))
        let appended = try XCTUnwrap(reducer.snapshot)
        XCTAssertEqual(appended.projects.map(\.projectId), original.projects.map(\.projectId) + [project.projectId])
        XCTAssertEqual(appended.tasks.map(\.key), original.tasks.map(\.key) + [task.key])
        XCTAssertEqual(appended.needs.map(\.key), original.needs.map(\.key) + [need.key])
        XCTAssertEqual(appended.terminals.map(\.key), original.terminals.map(\.key) + [terminal.key])

        _ = try reducer.apply(delta(removed: [
            .init(entity: "project", projectId: project.projectId, id: project.projectId),
            .init(entity: "task", projectId: task.projectId, id: task.id),
            .init(entity: "need", projectId: need.projectId, id: need.needId),
            .init(entity: "terminal", projectId: terminal.projectId, id: terminal.id)
        ]))
        let removed = try XCTUnwrap(reducer.snapshot)
        XCTAssertEqual(removed.projects.map(\.projectId), original.projects.map(\.projectId))
        XCTAssertEqual(removed.tasks.map(\.key), original.tasks.map(\.key))
        XCTAssertEqual(removed.needs.map(\.key), original.needs.map(\.key))
        XCTAssertEqual(removed.terminals.map(\.key), original.terminals.map(\.key))
        XCTAssertEqual(removed.tasks[1].title, "Updated workspace title")
    }
    func testGapDoesNotPartiallyApplyAndAllGapReasonsRequireSnapshot() async throws {
        let f = try fixtures(); var reducer = SnapshotReducer(); try reducer.replace(baseline())
        XCTAssertThrowsError(try reducer.apply(f.decode(RemoteEvent.self, "events/removals.json"))) { XCTAssertEqual($0 as? CoreError, .snapshotRequired) }
        XCTAssertEqual(reducer.snapshot?.cursor.seq, 10)
        XCTAssertEqual(reducer.snapshot?.projects.count, 2)
        for event in try f.decode([RemoteEvent].self, "events/snapshot-required.json") { XCTAssertThrowsError(try reducer.apply(event)) }
        _ = try reducer.apply(f.decode(RemoteEvent.self, "events/snapshot.json"))
        XCTAssertEqual(reducer.snapshot?.cursor.seq, 10)
    }
    func testScopeMismatchAndEmptyFilteredChanges() async throws {
        let f = try fixtures(); var reducer = SnapshotReducer()
        try reducer.replace(f.decode(RemoteSnapshot.self, "snapshots/selected-project.json"))
        XCTAssertThrowsError(try reducer.apply(f.decode(RemoteEvent.self, "events/ready.json")))
        var snapshot = try f.decode(RemoteSnapshot.self, "snapshots/selected-project.json")
        snapshot.cursor = RemoteCursor(epoch: snapshot.cursor.epoch, seq: 12)
        try reducer.replace(snapshot)
        XCTAssertTrue(try reducer.apply(f.decode(RemoteEvent.self, "events/filtered-empty.json")).isEmpty)
        XCTAssertEqual(reducer.snapshot?.cursor.seq, 13)
        XCTAssertTrue(reducer.snapshot!.tasks.allSatisfy { $0.projectId == project })
    }
    func testHTTPAndWebSocketAuthorizationAndTenantHeaders() async throws {
        let transport = FixtureTransport(fixtures: try fixtures()); let client = try RemoteClient(credential: mac(), transport: transport)
        _ = try await client.session(); _ = try await client.snapshot(scope: .all)
        _ = try client.events(scope: .all, since: baseline().cursor)
        _ = try client.terminal(path: ["api", "tasks", "t42", "term"], project: project)
        for request in transport.requests {
            XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer \(try mac().token)")
            XCTAssertNil(request.value(forHTTPHeaderField: "Origin"))
            XCTAssertNil(request.value(forHTTPHeaderField: "Sec-WebSocket-Protocol"))
            XCTAssertFalse(request.url!.absoluteString.contains(macTokenFragment))
        }
        XCTAssertNil(transport.requests[2].value(forHTTPHeaderField: "X-Treadle-Project"))
        XCTAssertEqual(transport.requests[3].value(forHTTPHeaderField: "X-Treadle-Project"), project)
        XCTAssertEqual(transport.requests[2].url?.scheme, "wss")
        XCTAssertTrue(transport.requests[2].url!.absoluteString.contains("since="))
    }
    private var macTokenFragment: String { "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM" }
    func testRejectUnsafeOriginsAndEncodeIdAsSingleSegment() async throws {
        for origin in ["http://fixture.example", "https://127.0.0.1", "https://[::1]", "https://fixture.example/", "https://user@fixture.example", "https://fixture.example?q=x", "https://fixture.example#x"] {
            XCTAssertThrowsError(try RemoteOrigin(origin), origin)
        }
        let origin = try RemoteOrigin(mac().origin)
        let request = try origin.request(["api", "tasks", "a/b?x#y", "term"], bearer: mac().token, project: project, websocket: true)
        XCTAssertTrue(request.url!.absoluteString.contains("a%2Fb%3Fx%23y"))
        XCTAssertThrowsError(try origin.request(["api"], bearer: mac().token, query: [URLQueryItem(name: "token", value: "x")]))
    }
    func testIdentityMismatchAndRevocationStopConnection() async throws {
        let t = FixtureTransport(fixtures: try fixtures())
        let wrong = PairedMac(machineId: UUID().uuidString, deviceId: macTokenFragment, name: "Wrong", origin: try mac().origin, token: macTokenFragment,
                              tlsSpkiSha256: try mac().tlsSpkiSha256)
        let client = try RemoteClient(credential: wrong, transport: t)
        do { _ = try await client.session(); XCTFail("must reject identity") } catch { XCTAssertEqual(error as? CoreError, .invalidIdentity) }
        t.scripted = [HTTPReply(status: 401, data: Data())]
        let store = SnapshotStore(client: try RemoteClient(credential: mac(), transport: t))
        store.start()
        for _ in 0..<100 { if case .pairingRequired = store.connection { break }; await Task.yield() }
        guard case .pairingRequired = store.connection else { XCTFail("must stop retries"); store.stop(); return }
        let count = t.requests.count
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(t.requests.count, count); store.stop()
    }
    func testSnapshotStoreRefreshScopeAndBackgroundClosesSocket() async throws {
        let t = FixtureTransport(fixtures: try fixtures()); let store = SnapshotStore(client: try RemoteClient(credential: mac(), transport: t))
        try await store.refresh(scope: .projects([project]))
        XCTAssertEqual(store.snapshot?.scope, .projects([project])); XCTAssertEqual(store.connection, .connected)
        store.start()
        for _ in 0..<100 { if !t.sockets.isEmpty { break }; await Task.yield() }
        store.stop()
        XCTAssertTrue(t.sockets.allSatisfy(\.closed)); XCTAssertNotNil(store.snapshot)
        store.forget(); XCTAssertNil(store.snapshot)
    }
    func testGapReconnectFetchesFreshSnapshot() async throws {
        let t = FixtureTransport(fixtures: try fixtures()); t.messages = [try fixtures().data("events/removals.json")]
        let store = SnapshotStore(client: try RemoteClient(credential: mac(), transport: t))
        store.start()
        for _ in 0..<200 { if t.requests.filter({ $0.url?.path.hasSuffix("snapshot") == true }).count >= 2 { break }; await Task.yield() }
        store.stop()
        XCTAssertGreaterThanOrEqual(t.requests.filter { $0.url?.path.hasSuffix("snapshot") == true }.count, 2)
        XCTAssertEqual(store.snapshot?.cursor.seq, 10)
    }
    func testBackoffBoundAndNetworkReset() async throws {
        var policy = ReconnectPolicy()
        XCTAssertEqual(policy.delay(unitRandom: 0.5), 0.5)
        XCTAssertEqual(policy.delay(unitRandom: 0.5), 1)
        for _ in 0..<20 { XCTAssertLessThanOrEqual(policy.delay(unitRandom: 1), 30) }
        policy.reset(); XCTAssertEqual(policy.delay(unitRandom: 0.5), 0.5)
    }
    func testPairingUsesOnePinnedPOSTAndSavesCredentialWithPin() async throws {
        let f = try fixtures(); let t = FixtureTransport(fixtures: f); let vault = FixtureVault()
        t.scripted = [try f.response("pairing/exchanges.json", named: "submit_qr")]
        let coordinator = PairingCoordinator(transport: t, vault: vault, now: { 1793520002000 })
        let qr = try f.decode(PairingQR.self, "pairing/qr.json")
        await coordinator.submit(qr, deviceName: " Fixture iPhone ")
        guard case .paired(let paired) = coordinator.state else { return XCTFail("pairing must complete from the POST") }
        XCTAssertEqual(paired.machineId, try mac().machineId)
        XCTAssertEqual(paired.deviceId, try mac().deviceId)
        XCTAssertEqual(paired.name, "Fixture Mac")
        XCTAssertEqual(vault.macs.count, 1)
        XCTAssertEqual(vault.macs.first?.token, paired.token)
        XCTAssertEqual(vault.macs.first?.tlsSpkiSha256, qr.tlsSpkiSha256)
        XCTAssertEqual(t.identities, [try qr.identity()])
        XCTAssertEqual(t.requests.count, 1)
        XCTAssertEqual(t.requests[0].httpMethod, "POST")
        XCTAssertEqual(t.requests[0].url?.path, "/api/remote/v1/pair")
        XCTAssertNil(t.requests[0].value(forHTTPHeaderField: "Authorization"))
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(t.requests[0].httpBody)) as? [String: Any])
        XCTAssertEqual(body["device_name"] as? String, "Fixture iPhone")
        XCTAssertEqual(body["secret"] as? String, qr.secret)
    }
    func testPairingWithChangedPinRefusesBeforeSubmittingQRBody() async throws {
        let f = try fixtures(); let vault = FixtureVault()
        let qr = try f.decode(PairingQR.self, "pairing/qr.json")
        let changed = try RemoteIdentity(origin: qr.origin, tlsSpkiSha256: String(repeating: "B", count: 43))
        let coordinator = PairingCoordinator(transport: HTTPSTransport(identity: changed), vault: vault, now: { 1793520002000 })
        await coordinator.submit(qr, deviceName: "Phone")
        guard case .failed(let message) = coordinator.state else { return XCTFail("pin mismatch must fail") }
        XCTAssertEqual(message, CoreError.identityChanged.localizedDescription)
        XCTAssertTrue(vault.macs.isEmpty)
    }
    func testExpiredQRDoesNotSendAndServerExpirySavesNothing() async throws {
        let f = try fixtures(); let t = FixtureTransport(fixtures: f); let vault = FixtureVault()
        let qr = try f.decode(PairingQR.self, "pairing/qr.json")
        let expired = PairingCoordinator(transport: t, vault: vault, now: { qr.expiresAt })
        await expired.submit(qr, deviceName: "Phone")
        XCTAssertTrue(t.requests.isEmpty)
        guard case .failed = expired.state else { return XCTFail("expired QR must fail") }
        t.scripted = [try f.response("errors/catalog.json", named: "pairing_expired")]
        let coordinator = PairingCoordinator(transport: t, vault: vault, now: { 1793520002000 })
        await coordinator.submit(qr, deviceName: "Phone")
        XCTAssertEqual(t.requests.count, 1); XCTAssertTrue(vault.macs.isEmpty)
        guard case .failed = coordinator.state else { return XCTFail("server expiry must fail") }
    }
    func testReusedQRAndChangedResponseIdentitySaveNothing() async throws {
        let f = try fixtures(); let qr = try f.decode(PairingQR.self, "pairing/qr.json")
        var changed = try XCTUnwrap(JSONSerialization.jsonObject(with: f.response("pairing/exchanges.json", named: "submit_qr").data) as? [String: Any])
        changed["machine_id"] = UUID().uuidString
        for reply in [try f.response("pairing/exchanges.json", named: "reused_qr"),
                      HTTPReply(status: 200, data: try JSONSerialization.data(withJSONObject: changed))] {
            let t = FixtureTransport(fixtures: f); t.scripted = [reply]; let vault = FixtureVault()
            let coordinator = PairingCoordinator(transport: t, vault: vault, now: { 1793520002000 })
            await coordinator.submit(qr, deviceName: "Phone")
            XCTAssertEqual(t.requests.count, 1); XCTAssertTrue(vault.macs.isEmpty)
            guard case .failed = coordinator.state else { return XCTFail("reused QR or changed machine must fail") }
        }
    }
    func testLostPairingResponseDoesNotRetryOrSave() async throws {
        let f = try fixtures(); let t = FixtureTransport(fixtures: f); let vault = FixtureVault()
        t.failWith = CoreError.disconnected
        let coordinator = PairingCoordinator(transport: t, vault: vault, now: { 1793520002000 })
        await coordinator.submit(try f.decode(PairingQR.self, "pairing/qr.json"), deviceName: "Phone")
        guard case .failed = coordinator.state else { return XCTFail("lost one-time response must fail") }
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(t.requests.count, 1); XCTAssertTrue(vault.macs.isEmpty)
    }
    func testKeychainAccessibilityAndForgetMac() async throws {
        let vault = KeychainVault(service: "dev.treadle.tests.\(UUID().uuidString)")
        let mac = try mac(); defer { try? vault.forget(machineId: mac.machineId) }
        try vault.save(mac); XCTAssertEqual(try vault.load().first?.token, mac.token)
        var result: CFTypeRef?
        let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: vault.service,
                                  kSecReturnAttributes as String: true, kSecAttrSynchronizable as String: false]
        XCTAssertEqual(SecItemCopyMatching(query as CFDictionary, &result), errSecSuccess)
        let attributes = try XCTUnwrap(result as? [String: Any])
        XCTAssertEqual(attributes[kSecAttrAccessible as String] as? String, kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String)
        try vault.forget(machineId: mac.machineId); XCTAssertTrue(try vault.load().isEmpty)
    }
    func testReconnectBindsThePinRestoredWithTheCredential() async throws {
        let vault = KeychainVault(service: "dev.treadle.tests.reconnect.\(UUID().uuidString)")
        let mac = try mac(); defer { try? vault.forget(machineId: mac.machineId) }
        try vault.save(mac)
        let transport = FixtureTransport(fixtures: try fixtures())
        for _ in 0..<2 {
            let saved = try XCTUnwrap(vault.load().first)
            let client = try RemoteClient(credential: saved, transport: transport)
            _ = try await client.session()
            let socket = try client.events(scope: .all, since: nil)
            socket.close()
        }
        XCTAssertEqual(transport.identities, [try mac.identity(), try mac.identity()])
    }
    func testAllActionShapesAndExplicitNullGuards() async throws {
        let f = try fixtures()
        let document = try XCTUnwrap(JSONSerialization.jsonObject(with: f.data("actions/dispatch.json")) as? [String: Any])
        for item in try XCTUnwrap(document["cases"] as? [[String: Any]]) {
            let action = try fixtureAction("actions/dispatch.json", XCTUnwrap(item["name"] as? String))
            let task = try XCTUnwrap(baseline().tasks.first { $0.id == action.target && $0.projectId == action.projectId })
            XCTAssertEqual(Set(action.expected.keys), Set(task.context.expected(for: action.action).keys))
            let body = try XCTUnwrap((item["response"] as? [String: Any])?["body"])
            let outcome = try Wire.decode(ActionOutcome.self, from: JSONSerialization.data(withJSONObject: body))
            try outcome.validate(for: action)
        }
        let root = try XCTUnwrap(baseline().tasks.first { $0.id == "root" })
        let action = try RemoteAction(target: root.key, action: .tell, context: root.context, body: ["text": .string("Hello")])
        XCTAssertEqual(action.expected["run_id"], .null); XCTAssertEqual(action.expected["need_id"], .null)
        let encoded = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(action)) as? [String: Any])
        XCTAssertTrue((encoded["expected"] as? [String: Any])?["need_id"] is NSNull)
    }
    func testAllTellOutcomesAndDraftPreservation() async throws {
        for delivery in ["delivered", "steered", "queued", "held", "unverified", "failed"] {
            let f = try fixtures(); let action = try fixtureAction("actions/tell-outcomes.json", "tell_\(delivery)")
            let t = FixtureTransport(fixtures: f); t.scripted = [try f.response("actions/tell-outcomes.json", named: "tell_\(delivery)")]
            let c = ActionCoordinator(); let key = EntityKey(projectId: action.projectId, id: action.target); c.drafts[key] = "draft"
            await c.submit(action, client: try RemoteClient(credential: mac(), transport: t))
            guard case .outcome(let outcome) = c.state else { return XCTFail(delivery) }
            XCTAssertEqual(outcome.label.lowercased(), delivery)
            XCTAssertEqual(c.drafts[key] != nil, ["held", "unverified", "failed"].contains(delivery))
        }
    }
    func testPendingDuplicateTapAndUnknownLookupNeverResend() async throws {
        let f = try fixtures(); let t = FixtureTransport(fixtures: f)
        let action = try fixtureAction("actions/dedup.json", "initial_in_flight")
        t.scripted = [try f.response("actions/dedup.json", named: "initial_in_flight"), try f.response("actions/dedup.json", named: "lookup_after_restart_or_eviction")]
        let client = try RemoteClient(credential: mac(), transport: t); let c = ActionCoordinator()
        c.drafts[EntityKey(projectId: action.projectId, id: action.target)] = "Keep me"
        await c.submit(action, client: client); XCTAssertTrue(c.isPending)
        await c.submit(action, client: client); XCTAssertEqual(t.requests.count, 1)
        await c.lookup(client: client)
        guard case .refreshRequired = c.state else { return XCTFail("unknown result needs refresh") }
        await c.submit(action, client: client); XCTAssertEqual(t.requests.count, 2)
        XCTAssertEqual(t.requests.last?.httpMethod, "GET"); XCTAssertEqual(c.drafts.count, 1)
    }
    func testStaleActionPreservesDraftAndRequiresDeliberateRefresh() async throws {
        let f = try fixtures(); let t = FixtureTransport(fixtures: f)
        let action = try fixtureAction("actions/tell-outcomes.json", "tell_delivered")
        t.scripted = [try f.response("errors/stale-actions.json", named: "tell_stale")]
        let c = ActionCoordinator(); let key = EntityKey(projectId: action.projectId, id: action.target); c.drafts[key] = "question"
        let client = try RemoteClient(credential: mac(), transport: t)
        await c.submit(action, client: client); await c.submit(action, client: client)
        XCTAssertEqual(t.requests.count, 1); XCTAssertEqual(c.drafts[key], "question")
        guard case .refreshRequired = c.state else { return XCTFail("stale needs refresh") }
    }
    func testForegroundAlertsBaselineDedupSuppressionAndNavigation() async throws {
        let f = try fixtures(); let events = try f.decode([AttentionEvent].self, "events/attention.json")
        let sink = RecordingAlerts(); let alerts = ForegroundAlerts(sink: sink)
        alerts.enabled = true; alerts.foreground = true; alerts.baseline(try baseline())
        await alerts.observe([events[0]], machineId: try mac().machineId)
        XCTAssertTrue(sink.delivered.isEmpty)
        alerts.forget(); alerts.answering = EntityKey(projectId: project, id: events[0].taskId)
        await alerts.observe(events, machineId: try mac().machineId)
        XCTAssertEqual(sink.delivered.count, 2)
        await alerts.observe(events, machineId: try mac().machineId); XCTAssertEqual(sink.delivered.count, 2)
        alerts.forget(); alerts.foreground = false
        await alerts.observe(events, machineId: try mac().machineId); XCTAssertEqual(sink.delivered.count, 2)
        let target = try NavigationTarget.decode(events[0].target)
        XCTAssertEqual(target.taskId, "t43"); XCTAssertEqual(target.needId, "need:t43:1")
    }
    func testProtectedDraftAndSnapshotPersistenceAndForget() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let vault = LocalStateVault(root: directory); let s = try baseline()
        let key = EntityKey(projectId: project, id: "t43")
        try vault.save(s); try vault.saveDrafts([key: "Unsent reply"], machineId: s.machineId)
        XCTAssertEqual(try vault.snapshot(machineId: s.machineId)?.cursor, s.cursor)
        XCTAssertEqual(try vault.drafts(machineId: s.machineId)[key], "Unsent reply")
        let store = SnapshotStore(client: try RemoteClient(credential: mac(), transport: FixtureTransport(fixtures: fixtures())))
        try store.restoreCached(s); XCTAssertEqual(store.connection, .stopped)
        try vault.forget(machineId: s.machineId)
        XCTAssertNil(try vault.snapshot(machineId: s.machineId)); XCTAssertTrue(try vault.drafts(machineId: s.machineId).isEmpty)
    }
    func testUnsupportedOptionAndHostCannotAuthorizeGuestNeed() async throws {
        let s = try baseline()
        let need = try XCTUnwrap(s.needs.first { $0.taskId == "t43" })
        let guest = try XCTUnwrap(s.tasks.first { $0.projectId == project && $0.id == "t43" })
        let host = try XCTUnwrap(s.tasks.first { $0.projectId == project && $0.id == "t42" })
        let action = try RemoteAction.answer(option: need.options[0], need: need, task: guest)
        XCTAssertEqual(action.target, "t43"); XCTAssertEqual(action.body["option_id"], .string(need.options[0].optionId))
        XCTAssertThrowsError(try RemoteAction.answer(option: need.options[0], need: need, task: host))
        let unsupported = try XCTUnwrap(s.needs.first { $0.kind == "unsupported" })
        XCTAssertThrowsError(try RemoteAction.answer(option: unsupported.options[0], need: unsupported, task: guest))
    }
    func testCancelledPairingIgnoresLateBootstrapResponse() async throws {
        let f = try fixtures(); let transport = SuspendedTransport(reply: try f.response("pairing/exchanges.json", named: "submit_qr"))
        let vault = FixtureVault(); let pairing = PairingCoordinator(transport: transport, vault: vault, now: { 1793520002000 })
        let qr = try f.decode(PairingQR.self, "pairing/qr.json")
        let request = Task { await pairing.submit(qr, deviceName: "Phone") }
        while transport.continuation == nil { await Task.yield() }
        pairing.reset(); transport.finish(); await request.value
        guard case .idle = pairing.state else { return XCTFail("late response restored cancelled pairing") }
        XCTAssertTrue(vault.macs.isEmpty)
    }
    func testSocketPreservesBinaryFramesAndTextControlMessages() async throws {
        let raw = try fixtures().data("terminal/export.vt")
        let socket = FixtureSocket(messages: [.binary(raw.prefix(3)), .binary(raw.dropFirst(3)), .text("{\"type\":\"control\"}")])
        guard case .binary(let first) = try await socket.receive(), case .binary(let rest) = try await socket.receive(),
              case .text(let control) = try await socket.receive() else { return XCTFail("frame types must be preserved") }
        XCTAssertEqual(first + rest, raw); XCTAssertTrue(control.contains("control"))
        try await socket.sendText("{\"input\":\"x\"}")
        XCTAssertEqual(socket.sentText.count, 1); XCTAssertTrue(socket.sent.isEmpty)
        socket.close()
    }
    func testForgetDiscardsInFlightActionCompletion() async throws {
        let f = try fixtures()
        let transport = SuspendedTransport(reply: try f.response("actions/dedup.json", named: "initial_in_flight"))
        let action = try fixtureAction("actions/dedup.json", "initial_in_flight")
        let client = try RemoteClient(credential: mac(), transport: transport)
        let coordinator = ActionCoordinator()
        coordinator.drafts[EntityKey(projectId: action.projectId, id: action.target)] = "Private draft"
        let submission = Task { await coordinator.submit(action, client: client) }
        while transport.continuation == nil { await Task.yield() }
        coordinator.forget(); transport.finish(); await submission.value
        guard case .idle = coordinator.state else { return XCTFail("late action restored state after Forget") }
        XCTAssertNil(coordinator.lastAction); XCTAssertTrue(coordinator.drafts.isEmpty)
    }
    func testForgetDiscardsInFlightSnapshotAndCacheCallback() async throws {
        let f = try fixtures()
        let transport = SuspendedTransport(reply: HTTPReply(status: 200, data: try f.data("snapshots/all-open.json")))
        transport.immediate = [HTTPReply(status: 200, data: try f.data("session.json"))]
        let store = SnapshotStore(client: try RemoteClient(credential: mac(), transport: transport))
        var cachedWrites = 0; store.onBaseline = { _ in cachedWrites += 1 }
        let refresh = Task {
            do { try await store.refresh(); return false }
            catch is CancellationError { return true }
            catch { XCTFail(error.localizedDescription); return false }
        }
        while transport.continuation == nil { await Task.yield() }
        store.forget(); transport.finish()
        let cancelled = await refresh.value
        XCTAssertTrue(cancelled); XCTAssertNil(store.snapshot); XCTAssertNil(store.session)
        XCTAssertEqual(cachedWrites, 0); XCTAssertEqual(store.connection, .stopped)
    }
    func testRefreshDoesNotReenableSubmissionWhileOutcomePending() async throws {
        let f = try fixtures(); let transport = FixtureTransport(fixtures: f)
        transport.scripted = [try f.response("actions/dedup.json", named: "initial_in_flight")]
        let coordinator = ActionCoordinator()
        let action = try fixtureAction("actions/dedup.json", "initial_in_flight")
        let client = try RemoteClient(credential: mac(), transport: transport)
        await coordinator.submit(action, client: client)
        coordinator.didRefresh()
        XCTAssertTrue(coordinator.isPending)
    }
}

@MainActor private final class SuspendedTransport: RemoteTransport {
    let reply: HTTPReply
    var immediate: [HTTPReply] = []
    var continuation: CheckedContinuation<HTTPReply, Never>?
    init(reply: HTTPReply) { self.reply = reply }
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply {
        if !immediate.isEmpty { return immediate.removeFirst() }
        return await withCheckedContinuation { continuation = $0 }
    }
    func finish() { continuation?.resume(returning: reply); continuation = nil }
    func open(_ request: URLRequest) throws -> any RemoteSocket { throw CoreError.disconnected }
}

@MainActor private final class RecordingAlerts: ForegroundAlertSink {
    var delivered: [AttentionEvent] = []
    func authorization() async -> UNAuthorizationStatus { .authorized }
    func requestAuthorization() async throws -> Bool { true }
    func deliver(_ event: AttentionEvent) async throws { delivered.append(event) }
}
