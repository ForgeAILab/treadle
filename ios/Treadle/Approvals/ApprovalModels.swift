import Foundation
import Observation

struct ApprovalTaskDetail: Decodable {
    let id: String
    let title: String
    let branch: String?
    let remoteContext: ActionContext
    let steps: [RemoteTask.Step]
    let plan: Plan
    let review: RemoteTask.Review?
    struct Plan: Decodable {
        let state: String
        let notes: [String]?
        let documents: [JSONValue]?
        let unavailable: String?
    }
}

struct ApprovalPlanSnapshot: Decodable {
    let task: ApprovalTaskDetail
    let documents: [PlanDocument]
}

struct PlanDocument: Decodable, Identifiable {
    let path: String
    let body: String
    let error: String?
    var id: String { path }
    var shortName: String {
        path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? "Document"
    }
    var errorMessage: String? {
        switch error {
        case nil: nil
        case "document_too_large": "This document exceeds the 256 KiB limit. Shorten it on your Mac, then refresh."
        case "plan_too_large": "The plan exceeds the 1 MiB document limit. Shorten it on your Mac, then refresh."
        default: "This document could not be read. Check it on your Mac, then refresh."
        }
    }
}

struct ApprovalReport: Decodable {
    let id: String
    let branch: String?
    let files: [File]
    let agents: [Agent]
    struct File: Decodable {
        let path: String
        let insertions: Int
        let deletions: Int
        let note: String?
    }
    struct Agent: Decodable {
        let task: String
        let steps: [RemoteTask.Step]
        let evidence: [ReviewEvidence]?
    }
}

struct ReviewEvidence: Decodable, Identifiable {
    let id: String
    let task: String
    let step: String?
    let label: String?
    let kind: String
    let plain: String?
}

struct ReviewComment: Identifiable {
    let id = UUID()
    let step: String?
    let evidence: String?
    let note: String
    var wire: JSONValue {
        var value: [String: JSONValue] = ["note": .string(note)]
        if let step { value["step"] = .string(step) }
        if let evidence { value["evidence"] = .string(evidence) }
        return .object(value)
    }
}

enum ApprovalActions {
    static func plan(task: EntityKey, context: ActionContext, approve: Bool, note: String) throws -> RemoteAction {
        if !approve && note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { throw DecisionError.blankNote }
        return try RemoteAction(target: task, action: approve ? .planApprove : .planSendBack, context: context,
                                body: approve ? [:] : ["note": .string(note)])
    }
    static func review(task: EntityKey, context: ActionContext, approve: Bool, note: String,
                       comments: [ReviewComment]) throws -> RemoteAction {
        if !approve && note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && comments.isEmpty { throw DecisionError.blankNote }
        guard comments.allSatisfy({ !$0.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else {
            throw DecisionError.blankNote
        }
        guard comments.allSatisfy({ $0.step != nil || $0.evidence != nil }) else { throw DecisionError.invalidComment }
        var body: [String: JSONValue] = ["verdict": .string(approve ? "pass" : "changes")]
        if !note.isEmpty { body["note"] = .string(note) }
        if !comments.isEmpty { body["comments"] = .array(comments.map(\.wire)) }
        return try RemoteAction(target: task, action: .reviewVerdict, context: context, body: body)
    }
}

@MainActor @Observable final class ApprovalDetailModel {
    let key: EntityKey
    let session: DecisionSession
    private(set) var detail: ApprovalTaskDetail?
    private(set) var report: ApprovalReport?
    private(set) var evidence: [ReviewEvidence] = []
    private(set) var documents: [PlanDocument] = []
    var selectedDocumentPath: String?
    var selectedDocument: PlanDocument? {
        documents.first { $0.path == selectedDocumentPath } ?? documents.first
    }
    func documentName(_ document: PlanDocument) -> String {
        let matches = documents.filter { $0.shortName == document.shortName }
        guard matches.count > 1, let index = matches.firstIndex(where: { $0.path == document.path }) else {
            return document.shortName
        }
        return "\(document.shortName) (\(index + 1))"
    }
    private(set) var loading = false
    private(set) var error: String?
    let isReview: Bool
    var comments: [ReviewComment] = []
    var noteKey: EntityKey { EntityKey(projectId: key.projectId, id: "\(isReview ? "review" : "plan"):\(key.id)") }
    var note: String {
        get { session.actions.drafts[noteKey] ?? "" }
        set { session.actions.drafts[noteKey] = newValue }
    }
    var changed: Bool {
        guard let detail, let task = session.store.snapshot?.tasks.first(where: { $0.key == key }) else { return true }
        let kind: ActionKind = isReview ? .reviewVerdict : .planApprove
        return task.context.expected(for: kind) != detail.remoteContext.expected(for: kind)
    }
    var canAct: Bool {
        detail != nil && !loading && error == nil && !changed && session.canAct
            && (isReview || (detail?.plan.state == "pending" && detail?.plan.unavailable == nil
                            && documents.allSatisfy { $0.error == nil }))
    }
    init(key: EntityKey, session: DecisionSession, isReview: Bool) {
        self.key = key; self.session = session; self.isReview = isReview
    }
    func load() async {
        guard !loading else { return }
        loading = true; error = nil; detail = nil; report = nil; evidence = []; documents = []
        defer { loading = false }
        do {
            let detail: ApprovalTaskDetail
            if isReview {
                detail = try await session.client.get(ApprovalTaskDetail.self, path: ["api", "tasks", key.id], project: key.projectId)
                guard detail.id == key.id else { throw CoreError.invalidIdentity }
                let report = try await session.client.get(ApprovalReport.self, path: ["api", "tasks", key.id, "report"], project: key.projectId)
                let evidence = try await session.client.get([ReviewEvidence].self, path: ["api", "tasks", key.id, "evidence"], project: key.projectId)
                let owner = session.store.snapshot?.tasks.first { $0.key == key }?.workspace ?? key.id
                guard report.id == owner, evidence.allSatisfy({ $0.task == key.id }) else { throw CoreError.invalidIdentity }
                self.report = report; self.evidence = evidence
            } else {
                let snapshot = try await session.client.get(ApprovalPlanSnapshot.self, path: ["api", "tasks", key.id, "plan"], project: key.projectId)
                detail = snapshot.task
                guard detail.id == key.id,
                      detail.plan.documents?.compactMap(\.string) == snapshot.documents.map(\.path),
                      detail.remoteContext.planRevision?.isEmpty == false else { throw CoreError.invalidIdentity }
                documents = snapshot.documents
                selectedDocumentPath = selectedDocument?.path
            }
            self.detail = detail
        } catch { self.error = error.localizedDescription }
    }
    func submit(approve: Bool) async {
        guard canAct, let detail else { session.report(DecisionError.changed); return }
        do {
            if isReview {
                guard comments.allSatisfy({ comment in
                    let validStep = comment.step == nil || detail.steps.contains { $0.id == comment.step }
                    let validEvidence = comment.evidence == nil || evidence.contains {
                        $0.id == comment.evidence && (comment.step == nil || $0.step == comment.step)
                    }
                    return validStep && validEvidence
                }) else { throw DecisionError.invalidComment }
            }
            let action = try isReview
                ? ApprovalActions.review(task: key, context: detail.remoteContext, approve: approve, note: note, comments: comments)
                : ApprovalActions.plan(task: key, context: detail.remoteContext, approve: approve, note: note)
            await session.submit(action)
        } catch { session.report(error) }
    }
}
