import XCTest
@testable import Treadle

@MainActor final class DecisionFlowTests: XCTestCase {
    func testOnceSessionAndDenyUseExactOpaqueOptionsOnGuest() async throws {
        for semantic in ["approve_once", "approve_session", "deny"] {
            let rig = try await DecisionTestRig()
            let need = try XCTUnwrap(rig.session.store.snapshot?.needs.first { $0.taskId == "t43" })
            let option = try XCTUnwrap(need.options.first { $0.semantic == semantic })
            let action = try RemoteAction.answer(option: option, need: need, task: rig.task("t43"))
            await rig.session.submit(action, need: need)
            XCTAssertEqual(rig.session.outcome?.label, "Accepted")
            let posted = try postedAction(rig)
            XCTAssertEqual(posted.target, "t43")
            XCTAssertEqual(posted.body, ["option_id": .string(option.optionId)])
        }
    }
    func testPlanApproveAndSendBackUseInspectedDetail() async throws {
        for approve in [true, false] {
            let rig = try await DecisionTestRig()
            let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
            await model.load()
            model.note = "Adjust the fixture plan"
            await model.submit(approve: approve)
            XCTAssertEqual(rig.session.outcome?.label, "Completed")
            let posted = try postedAction(rig)
            XCTAssertEqual(posted.action, approve ? .planApprove : .planSendBack)
            XCTAssertEqual(posted.expected, model.detail?.remoteContext.expected(for: posted.action))
        }
    }
    func testReviewApproveAndChangesIncludeEvidenceComments() async throws {
        for approve in [true, false] {
            let rig = try await DecisionTestRig()
            let model = ApprovalDetailModel(key: try rig.task("t45").key, session: rig.session, isReview: true)
            await model.load()
            XCTAssertNil(model.error)
            XCTAssertEqual(model.report?.files.count, 1)
            model.note = "Check the fixture output"
            model.comments = [ReviewComment(step: "1", evidence: model.evidence.first?.id, note: "Observed output")]
            await model.submit(approve: approve)
            XCTAssertEqual(rig.session.outcome?.label, "Completed")
            let action = try postedAction(rig)
            XCTAssertEqual(action.body["verdict"], .string(approve ? "pass" : "changes"))
            XCTAssertNotNil(action.body["comments"])
        }
    }
    func testMergeAutoRetryAndCancelReturnCanonicalResults() async throws {
        for kind: ActionKind in [.merge, .mergeWhenReady, .retry, .cancel] {
            let rig = try await DecisionTestRig()
            let target = kind == .mergeWhenReady ? "t42" : [.retry, .cancel].contains(kind) ? "t47" : "t46"
            let model = MergeDetailModel(key: try rig.task(target).key, session: rig.session)
            await model.load()
            XCTAssertNil(model.error)
            await model.submit(kind)
            XCTAssertNotNil(rig.session.outcome, "\(kind): \(rig.session.resultText ?? "no result")")
            XCTAssertEqual(try postedAction(rig).action, kind)
            if kind != .cancel { XCTAssertEqual(try postedAction(rig).body["settle"], .bool(true)) }
            if kind == .retry { XCTAssertEqual(try postedAction(rig).body["when_ready"], .bool(true)) }
            XCTAssertNotEqual(rig.session.outcome?.result?.merge?.key, "merged")
        }
    }
    func testStaleNeedKeepsDraftAndRefreshNeverReplays() async throws {
        let rig = try await DecisionTestRig()
        let need = try XCTUnwrap(rig.session.store.snapshot?.needs.first { $0.kind == "reply" })
        rig.session.actions.drafts[need.key] = "Preserve this answer"
        rig.transport.staleNextAction = true
        let action = try NeedActions.reply("Preserve this answer", need: need, task: rig.task("t49"))
        await rig.session.submit(action, need: need)
        XCTAssertTrue(rig.session.needsRefresh)
        let refreshed = await rig.session.refresh()
        XCTAssertTrue(refreshed)
        XCTAssertEqual(rig.transport.requests.filter { $0.httpMethod == "POST" }.count, 1)
        XCTAssertEqual(rig.session.actions.drafts[need.key], "Preserve this answer")
        XCTAssertTrue(rig.session.canAct)
    }
    func testLostResultIsLookedUpByIdAndPendingPreventsDuplicate() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t46")
        rig.transport.loseNextResult = true
        let action = try MergeActions.make(task: task.key, context: task.context, kind: .merge, settle: false)
        await rig.session.submit(action)
        await rig.session.lookup()
        XCTAssertEqual(rig.session.outcome?.result?.merge?.key, "queued")
        XCTAssertEqual(rig.transport.requests.last?.httpMethod, "GET")
        XCTAssertTrue(rig.transport.requests.last?.url?.path.hasSuffix(action.requestId) == true)
        XCTAssertEqual(rig.transport.requests.filter { $0.httpMethod == "POST" }.count, 1)

        let pending = try await DecisionTestRig()
        pending.transport.pendingNextAction = true
        await pending.session.submit(action)
        await pending.session.submit(try MergeActions.make(task: task.key, context: task.context, kind: .merge, settle: false))
        XCTAssertEqual(pending.transport.requests.filter { $0.httpMethod == "POST" }.count, 1)
        XCTAssertTrue(pending.session.actions.isPending)
    }
    func testRetainedLogReplacementDiscardsOldBytesAndUsesIdentity() async throws {
        let rig = try await DecisionTestRig()
        let model = RetainedLogModel(key: try rig.task("t46").key, kind: "check", client: rig.session.client)
        rig.transport.scripted = [try rig.fixtures.response("logs/reads.json", named: "running_check")]
        await model.read()
        XCTAssertNil(model.error)
        XCTAssertEqual(model.offset, 19)
        let replacement: [String: Any] = ["project_id": "1111222233334444", "task_id": "t46", "kind": "check",
            "log_id": "replacement", "offset": 0, "next_offset": 4, "data_base64": Data("new\n".utf8).base64EncodedString(),
            "eof": true, "reset": true, "reset_reason": "replaced"]
        rig.transport.scripted = [try rig.json(replacement)]
        await model.read()
        XCTAssertEqual(String(decoding: model.bytes, as: UTF8.self), "new\n")
        let query = URLComponents(url: rig.transport.requests.last!.url!, resolvingAgainstBaseURL: false)?.queryItems
        XCTAssertEqual(query?.first { $0.name == "log_id" }?.value, "log:check:t46:1")
    }
    func testArmedMergeCanBeCancelledWhenPreviewFails() async throws {
        let rig = try await DecisionTestRig()
        try replaceTask(rig, id: "t47") { task in
            var merge = task["merge"] as! [String: Any]
            merge["key"] = "armed"; merge["when_ready"] = true; merge["position"] = NSNull()
            task["merge"] = merge
        }
        let task = try rig.task("t47")
        XCTAssertTrue(MergeActions.hasAuthorization(task))
        rig.transport.scripted = [HTTPReply(status: 503, data: Data("{\"error\":{\"code\":\"listener_failed\",\"message\":\"Preview unavailable\"}}".utf8))]
        let model = MergeDetailModel(key: task.key, session: rig.session)
        await model.load()
        XCTAssertNotNil(model.error)
        XCTAssertTrue(model.canCancel)
        await model.submit(.cancel)
        XCTAssertEqual(rig.session.outcome?.label, "Cancelled")
        XCTAssertEqual(try postedAction(rig).action, .cancel)
    }
    func testChangedReviewedTreeRequiresAnotherLook() async throws {
        let rig = try await DecisionTestRig()
        let model = ApprovalDetailModel(key: try rig.task("t45").key, session: rig.session, isReview: true)
        await model.load()
        XCTAssertTrue(model.canAct)
        try replaceTask(rig, id: "t45") { task in
            var context = task["context"] as! [String: Any]
            context["work_revision"] = "new-work"; context["head_sha"] = String(repeating: "a", count: 40)
            task["context"] = context
        }
        XCTAssertFalse(model.canAct)
        await model.submit(approve: true)
        XCTAssertFalse(rig.transport.requests.contains { $0.httpMethod == "POST" })
    }
    func testCancelledQueueAndDefaultWorkspaceAreNotMergeCandidates() async throws {
        let rig = try await DecisionTestRig()
        try replaceTask(rig, id: "root") { $0["branch"] = "main" }
        try replaceTask(rig, id: "t47") { $0["settled"] = true }
        XCTAssertTrue(MergeActions.queue(in: try XCTUnwrap(rig.session.store.snapshot)).contains { $0.id == "t47" })
        try replaceTask(rig, id: "t47") { task in
            var merge = task["merge"] as! [String: Any]
            merge["key"] = "cancelled"; task["merge"] = merge
        }
        let snapshot = try XCTUnwrap(rig.session.store.snapshot)
        XCTAssertFalse(MergeActions.owners(in: snapshot).contains { $0.id == "root" })
        XCTAssertFalse(MergeActions.queue(in: snapshot).contains { $0.id == "t47" })
    }
    func testQueuePositionsPrecedeProjectOrdering() async throws {
        let rig = try await DecisionTestRig()
        try replaceTask(rig, id: "t46") { task in
            var merge = task["merge"] as! [String: Any]
            merge["key"] = "queued"; merge["position"] = 2; task["merge"] = merge
        }
        try replaceTask(rig, id: "t42", project: "aaaabbbbccccdddd") { task in
            var merge = task["merge"] as! [String: Any]
            merge["key"] = "queued"; merge["position"] = 1; task["merge"] = merge
        }
        let queue = MergeActions.queue(in: try XCTUnwrap(rig.session.store.snapshot))
        XCTAssertEqual(queue.first?.projectId, "aaaabbbbccccdddd")
        XCTAssertEqual(queue.prefix(2).compactMap(\.merge.position), [1, 2])
    }
    func testGuestReviewUsesOwnerReportButKeepsVerdictTarget() async throws {
        let rig = try await DecisionTestRig()
        let model = ApprovalDetailModel(key: try rig.task("t43").key, session: rig.session, isReview: true)
        await model.load()
        XCTAssertNil(model.error)
        XCTAssertEqual(model.report?.id, "t42")
        XCTAssertEqual(model.key.id, "t43")
    }
    func testReviewRejectsUnboundOrForeignCommentsBeforePosting() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t45")
        XCTAssertThrowsError(try ApprovalActions.review(task: task.key, context: task.context, approve: true, note: "",
                                                       comments: [ReviewComment(step: nil, evidence: nil, note: "Unbound")]))
        let model = ApprovalDetailModel(key: task.key, session: rig.session, isReview: true)
        await model.load()
        model.comments = [ReviewComment(step: "foreign-step", evidence: nil, note: "Foreign")]
        await model.submit(approve: true)
        XCTAssertFalse(rig.transport.requests.contains { $0.httpMethod == "POST" })
    }
    private func replaceTask(_ rig: DecisionTestRig, id: String, project: String = "1111222233334444", edit: (inout [String: Any]) -> Void) throws {
        var value = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(XCTUnwrap(rig.session.store.snapshot))) as? [String: Any])
        var tasks = try XCTUnwrap(value["tasks"] as? [[String: Any]])
        let index = try XCTUnwrap(tasks.firstIndex { $0["id"] as? String == id && $0["project_id"] as? String == project })
        edit(&tasks[index]); value["tasks"] = tasks
        try rig.session.store.restoreCached(Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: value)))
    }
    private func postedAction(_ rig: DecisionTestRig) throws -> RemoteAction {
        let request = try XCTUnwrap(rig.transport.requests.last { $0.httpMethod == "POST" })
        return try Wire.decode(RemoteAction.self, from: XCTUnwrap(request.httpBody))
    }
}
