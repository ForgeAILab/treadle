import XCTest
@testable import Treadle

@MainActor final class ApprovalActionTests: XCTestCase {
    func testPlanAndReviewAreSeparateAndRequireFeedback() async throws {
        let rig = try await DecisionTestRig()
        let plan = try rig.task("t44")
        let approve = try ApprovalActions.plan(task: plan.key, context: plan.context, approve: true, note: "")
        XCTAssertEqual(approve.action, .planApprove)
        XCTAssertTrue(approve.body.isEmpty)
        XCTAssertEqual(Set(approve.expected.keys), ["task_revision", "plan_revision"])
        XCTAssertThrowsError(try ApprovalActions.plan(task: plan.key, context: plan.context, approve: false, note: " \n"))
        let review = try rig.task("t45")
        XCTAssertThrowsError(try ApprovalActions.review(task: review.key, context: review.context, approve: false, note: "", comments: []))
        let verdict = try ApprovalActions.review(task: review.key, context: review.context, approve: false,
                                                note: "Fix the fixture", comments: [ReviewComment(step: "1", evidence: "ev:fixture", note: "Check this")])
        XCTAssertEqual(verdict.action, .reviewVerdict)
        XCTAssertEqual(verdict.body["verdict"], .string("changes"))
        XCTAssertEqual(verdict.body["comments"], .array([.object(["step": .string("1"), "evidence": .string("ev:fixture"), "note": .string("Check this")])]))
        XCTAssertNil(verdict.body["settle"])
        let commentOnly = try ApprovalActions.review(task: review.key, context: review.context, approve: false,
                                                     note: "", comments: [ReviewComment(step: "1", evidence: nil, note: "Keep the assertions")])
        XCTAssertNil(commentOnly.body["note"])
        XCTAssertEqual(commentOnly.body["verdict"], .string("changes"))
        XCTAssertThrowsError(try ApprovalActions.review(task: review.key, context: review.context, approve: false,
                                                       note: "", comments: [ReviewComment(step: "1", evidence: nil, note: "  ")]))
    }
    func testMergeSettlesByDefaultAndCancelHasOnlyQueueGuards() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t46")
        let primary = try MergeActions.make(task: task.key, context: task.context, kind: .merge)
        XCTAssertEqual(primary.body, ["settle": .bool(true)])
        let merge = try MergeActions.make(task: task.key, context: task.context, kind: .merge, settle: false)
        let auto = try MergeActions.make(task: task.key, context: task.context, kind: .mergeWhenReady, settle: true)
        XCTAssertEqual(merge.body, ["settle": .bool(false)])
        XCTAssertEqual(auto.body, ["settle": .bool(true)])
        XCTAssertNotEqual(merge.requestId, auto.requestId)
        let cancel = try MergeActions.make(task: task.key, context: task.context, kind: .cancel)
        XCTAssertEqual(Set(cancel.expected.keys), ["task_revision", "merge_revision"])
        XCTAssertTrue(cancel.body.isEmpty)
    }
    func testCancelOnlyConfirmsRunningMergeWork() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t47")
        for (key, slotWait, confirm) in [("held", false, false), ("main_failing", false, false), ("merge_queued", false, false),
                                         ("merging", false, true), ("merging", true, false)] {
            var value = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(task)) as? [String: Any])
            var status = try XCTUnwrap(value["workspace_status"] as? [String: Any])
            status["key"] = key
            status["gate"] = key == "merging" ? "merging" : "work"
            status["check_slot_wait"] = slotWait
            value["workspace_status"] = status
            var merge = try XCTUnwrap(value["merge"] as? [String: Any])
            merge["key"] = key == "merge_queued" ? "queued" : key
            value["merge"] = merge
            let updated = try Wire.decode(RemoteTask.self, from: JSONSerialization.data(withJSONObject: value))
            XCTAssertTrue(MergeActions.hasAuthorization(updated))
            XCTAssertEqual(MergeActions.cancelNeedsConfirmation(updated), confirm, "\(key), slot wait: \(slotWait)")
        }
    }
    func testLoadedPlanUsesInspectedContextAndDocumentBodies() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t44")
        rig.transport.scripted = [try rig.plan()]
        let model = ApprovalDetailModel(key: task.key, session: rig.session, isReview: false)
        await model.load()
        XCTAssertTrue(model.canAct)
        XCTAssertEqual(model.documents.first?.shortName, "proposal.md")
        XCTAssertTrue(model.documents.first?.body.contains("# Review plan documents") == true)
        XCTAssertEqual(rig.transport.requests.last?.value(forHTTPHeaderField: "X-Treadle-Project"), task.projectId)
        var snapshot = try XCTUnwrap(rig.session.store.snapshot)
        var value = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(snapshot)) as? [String: Any])
        var tasks = try XCTUnwrap(value["tasks"] as? [[String: Any]])
        let index = try XCTUnwrap(tasks.firstIndex { $0["id"] as? String == task.id })
        var context = try XCTUnwrap(tasks[index]["context"] as? [String: Any])
        context["plan_revision"] = "changed-plan"
        tasks[index]["context"] = context; value["tasks"] = tasks
        snapshot = try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: value))
        try rig.session.store.restoreCached(snapshot)
        XCTAssertTrue(model.changed)
        XCTAssertFalse(model.canAct)
        await model.submit(approve: true)
        XCTAssertFalse(rig.transport.requests.contains { $0.httpMethod == "POST" })
    }
    func testMergeOutcomeRemainsQueuedWithoutOptimisticLanding() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t46")
        let action = try MergeActions.make(task: task.key, context: task.context, kind: .merge, settle: false)
        rig.transport.scripted = [try rig.outcome(for: action, named: "merge")]
        await rig.session.submit(action)
        XCTAssertEqual(rig.session.outcome?.result?.merge?.key, "queued")
        XCTAssertEqual(rig.session.store.snapshot?.tasks.first { $0.key == task.key }?.merge.key, "none")
        XCTAssertFalse(rig.session.canAct)
    }
    func testCanonicalQueueExcludesGuestsAndOrdersPositions() async throws {
        let rig = try await DecisionTestRig()
        let snapshot = try XCTUnwrap(rig.session.store.snapshot)
        XCTAssertFalse(MergeActions.owners(in: snapshot).contains { $0.id == "t43" })
        XCTAssertTrue(MergeActions.queue(in: snapshot).contains { $0.id == "t47" })
    }
}
