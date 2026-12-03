import XCTest
@testable import Treadle

@MainActor final class NeedActionTests: XCTestCase {
    private func setup() async throws -> (MobileFixtures, FixtureTransport, DecisionSession) {
        let fixtures = try MobileFixtures()
        let wireSession = try fixtures.decode(RemoteSession.self, "session.json")
        let credential = PairedMac(machineId: wireSession.machineId, deviceId: wireSession.device.deviceId,
                                   name: wireSession.machineName, origin: wireSession.origin,
                                   token: String(repeating: "A", count: 43),
                                   tlsSpkiSha256: try fixtures.decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
        let transport = FixtureTransport(fixtures: fixtures)
        let client = try RemoteClient(credential: credential, transport: transport)
        let store = SnapshotStore(client: client)
        try await store.refresh()
        return (fixtures, transport, DecisionSession(store: store, actions: ActionCoordinator(), client: client))
    }

    private func replyAction(_ session: DecisionSession, text: String = "Include JSON.\nKeep the VT bytes.") throws -> (RemoteNeed, RemoteAction) {
        let need = try XCTUnwrap(session.store.snapshot?.needs.first { $0.kind == "reply" })
        let task = try XCTUnwrap(session.store.snapshot?.tasks.first { $0.key == need.source })
        return (need, try NeedActions.reply(text, need: need, task: task))
    }

    private func outcome(_ fixtures: MobileFixtures, file: String = "actions/tell-outcomes.json", name: String,
                         action: RemoteAction) throws -> HTTPReply {
        let reply = try fixtures.response(file, named: name)
        var body = try XCTUnwrap(JSONSerialization.jsonObject(with: reply.data) as? [String: Any])
        body["request_id"] = action.requestId
        return HTTPReply(status: reply.status, data: try JSONSerialization.data(withJSONObject: body))
    }

    func testGroupsDoNotDuplicateInheritedGuestNeed() async throws {
        let (_, _, session) = try await setup()
        let snapshot = try XCTUnwrap(session.store.snapshot)
        let needs = NeedGroup.all(in: snapshot).flatMap(\.needs)
        XCTAssertEqual(needs.count, snapshot.needs.count)
        XCTAssertEqual(needs.filter { $0.taskId == "t43" }.count, 1)
        let permission = try XCTUnwrap(needs.first { $0.taskId == "t43" })
        XCTAssertFalse(NeedActions.agent(for: permission, snapshot: snapshot).isEmpty)
        XCTAssertNotEqual(permission.source.id, permission.workspaceId)
    }

    func testMultilineReplyUsesGuardedSourceAndRejectsBlank() async throws {
        let (_, _, session) = try await setup()
        let (need, action) = try replyAction(session)
        XCTAssertEqual(action.action, .tell)
        XCTAssertEqual(action.target, need.taskId)
        XCTAssertEqual(action.expected["need_id"], .string(need.needId))
        XCTAssertEqual(action.body["text"], .string("Include JSON.\nKeep the VT bytes."))
        XCTAssertThrowsError(try replyAction(session, text: " \n "))
        XCTAssertNotEqual(action.requestId, try replyAction(session).1.requestId)
    }

    func testReplyPreservedUnlessDeliveryVerified() async throws {
        for state in ["delivered", "steered", "queued", "held", "unverified", "failed"] {
            let (fixtures, transport, session) = try await setup()
            let (need, action) = try replyAction(session, text: "Keep this draft")
            session.actions.drafts[need.key] = "Keep this draft"
            transport.scripted = [try outcome(fixtures, name: "tell_\(state)", action: action)]
            await session.submit(action, need: need)
            session.clearVerifiedReply(need: need, sentText: "Keep this draft")
            XCTAssertEqual(session.outcome?.label.lowercased(), state)
            XCTAssertEqual(session.actions.drafts[need.key] != nil, !["delivered", "steered"].contains(state), state)
            XCTAssertFalse(session.canAct)
        }
    }

    func testLostResultUsesLookupAndNeverPostsAgain() async throws {
        let (fixtures, transport, session) = try await setup()
        let (need, action) = try replyAction(session)
        transport.failWith = CoreError.disconnected
        await session.submit(action, need: need)
        transport.failWith = nil
        transport.scripted = [try outcome(fixtures, name: "tell_delivered", action: action)]
        await session.lookup()
        await session.submit(try replyAction(session).1, need: need)
        let writes = transport.requests.filter { $0.httpMethod == "POST" }
        XCTAssertEqual(writes.count, 1)
        XCTAssertEqual(transport.requests.last?.url?.path, "/api/remote/v1/actions/\(action.requestId)")
        XCTAssertEqual(transport.requests.last?.httpMethod, "GET")
        XCTAssertEqual(session.outcome?.label, "Delivered")
    }
}
