import XCTest
@testable import Treadle

@MainActor final class PlanDocumentTests: XCTestCase {
    func testPlanReadUsesOneScopedSnapshotAndSwitchesByDocumentIdentity() async throws {
        let rig = try await DecisionTestRig()
        let task = try rig.task("t44")
        let model = ApprovalDetailModel(key: task.key, session: rig.session, isReview: false)
        await model.load()
        XCTAssertNil(model.error)
        XCTAssertTrue(model.canAct)
        XCTAssertEqual(model.documents.count, 2)
        XCTAssertEqual(model.selectedDocument?.shortName, "proposal.md")
        model.selectedDocumentPath = model.documents[1].path
        XCTAssertEqual(model.selectedDocument?.shortName, "validation.md")
        XCTAssertTrue(model.selectedDocument?.body.contains("# Validation") == true)
        await model.load()
        XCTAssertEqual(model.selectedDocument?.shortName, "validation.md")
        let reads = rig.transport.requests.filter { $0.url?.path.hasPrefix("/api/tasks/") == true }
        XCTAssertEqual(reads.map { $0.url!.path }, Array(repeating: "/api/tasks/t44/plan", count: 2))
        XCTAssertTrue(reads.allSatisfy { $0.value(forHTTPHeaderField: "X-Treadle-Project") == task.projectId })
        XCTAssertEqual(model.detail?.remoteContext, task.context)
    }

    func testUnavailableDocumentsBlockBothDecisionsAndKeepTheDraft() async throws {
        let rig = try await DecisionTestRig()
        rig.transport.scripted = [try rig.plan("plans/unavailable.json")]
        let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
        model.note = "Please shorten these documents."
        await model.load()
        XCTAssertNil(model.error)
        XCTAssertEqual(model.documents.map(\.error), ["document_unavailable", "document_too_large", "plan_too_large"])
        XCTAssertTrue(model.documents.allSatisfy { $0.body.isEmpty && $0.errorMessage != nil })
        XCTAssertFalse(model.canAct)
        await model.submit(approve: true)
        await model.submit(approve: false)
        XCTAssertFalse(rig.transport.requests.contains { $0.httpMethod == "POST" })
        XCTAssertEqual(model.note, "Please shorten these documents.")
    }

    func testReadFailureClearsInspectedDocumentsAndRetryDoesNotDecide() async throws {
        let rig = try await DecisionTestRig()
        let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
        await model.load()
        model.note = "Keep this feedback"
        rig.transport.scripted = [try rig.fixtures.response("plans/exchanges.json", named: "no_longer_pending")]
        await model.load()
        XCTAssertNotNil(model.error)
        XCTAssertTrue(model.documents.isEmpty)
        XCTAssertNil(model.detail)
        XCTAssertFalse(model.canAct)
        await model.load()
        XCTAssertNil(model.error)
        XCTAssertTrue(model.canAct)
        XCTAssertEqual(model.note, "Keep this feedback")
        XCTAssertFalse(rig.transport.requests.contains { $0.httpMethod == "POST" })
    }

    func testLoadingBlocksActionsAndCannotSubmitThePreviousRead() async throws {
        let rig = try await DecisionTestRig()
        let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
        await model.load()
        rig.transport.planDelay = .seconds(30)
        let loading = Task { await model.load() }
        await Task.yield()
        XCTAssertTrue(model.loading)
        XCTAssertTrue(model.documents.isEmpty)
        XCTAssertFalse(model.canAct)
        await model.submit(approve: true)
        XCTAssertFalse(rig.transport.requests.contains { $0.httpMethod == "POST" })
        loading.cancel()
        await loading.value
    }

    func testForeignTaskOrMismatchedDocumentsAreRejected() async throws {
        for foreignTask in [true, false] {
            let rig = try await DecisionTestRig()
            var value = try XCTUnwrap(JSONSerialization.jsonObject(with: rig.fixtures.data("plans/two-documents.json")) as? [String: Any])
            if foreignTask {
                var task = value["task"] as! [String: Any]; task["id"] = "t45"; value["task"] = task
            } else { value["documents"] = [] }
            rig.transport.scripted = [try rig.json(value)]
            let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
            await model.load()
            XCTAssertNotNil(model.error)
            XCTAssertFalse(model.canAct)
            XCTAssertTrue(model.documents.isEmpty)
        }
    }

    func testDuplicateBasenamesStayShortAndDistinct() async throws {
        let rig = try await DecisionTestRig()
        var value = try XCTUnwrap(JSONSerialization.jsonObject(with: rig.fixtures.data("plans/two-documents.json")) as? [String: Any])
        let paths = ["docs/a/proposal.md", "docs/b/proposal.md"]
        var task = value["task"] as! [String: Any]; var plan = task["plan"] as! [String: Any]
        plan["documents"] = paths; task["plan"] = plan; value["task"] = task
        value["documents"] = paths.map { ["path": $0, "body": "# Proposal", "error": NSNull()] as [String: Any] }
        rig.transport.scripted = [try rig.json(value)]
        let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
        await model.load()
        XCTAssertEqual(model.documents.map { model.documentName($0) }, ["proposal.md (1)", "proposal.md (2)"])
    }

    func testStalePlanDecisionsKeepFeedbackAndNeverReplayAfterRefresh() async throws {
        for approve in [true, false] {
            let rig = try await DecisionTestRig()
            let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
            await model.load()
            model.note = "Keep my feedback after a stale response"
            rig.transport.staleNextAction = true
            await model.submit(approve: approve)
            XCTAssertTrue(rig.session.needsRefresh)
            XCTAssertFalse(model.canAct)
            XCTAssertEqual(model.note, "Keep my feedback after a stale response")
            XCTAssertEqual(try rig.task("t44").plan.state, "pending")
            let refreshed = await rig.session.refresh()
            XCTAssertTrue(refreshed)
            await model.load()
            XCTAssertEqual(rig.transport.requests.filter { $0.httpMethod == "POST" }.count, 1)
            XCTAssertEqual(model.note, "Keep my feedback after a stale response")
        }
    }

    func testFoundationMarkdownPreservesBlockAndInlineMeaning() throws {
        let blocks = PlanMarkdownBlock.parse("# Heading\n\nRead **this** and `code`.\n\n- First\n- Second\n\n1. Ordered\n\n```swift\nlet x = 1\n```\n\n> Refresh first.\n")
        XCTAssertEqual(blocks.first?.heading, 1)
        XCTAssertEqual(blocks.filter { $0.marker == "•" }.count, 2)
        XCTAssertEqual(blocks.first { $0.marker == "1." }.map { String($0.text.characters) }, "Ordered")
        XCTAssertTrue(blocks.contains { $0.code && String($0.text.characters).contains("let x = 1") })
        XCTAssertTrue(blocks.contains { $0.quote })
        let paragraph = try XCTUnwrap(blocks.first { String($0.text.characters).contains("Read") })
        XCTAssertTrue(paragraph.text.runs.contains { $0.inlinePresentationIntent?.contains(.stronglyEmphasized) == true })
        XCTAssertTrue(paragraph.text.runs.contains { $0.inlinePresentationIntent?.contains(.code) == true })
        XCTAssertFalse(String(paragraph.text.characters).contains("**"))
    }
}
