import Foundation
import Observation

enum ActionKind: String, Codable, Sendable, CaseIterable {
    case answerNeed = "answer_need", tell, planApprove = "plan_approve", planSendBack = "plan_send_back"
    case reviewVerdict = "review_verdict", merge, mergeWhenReady = "merge_when_ready", cancel, retry
}
struct RemoteAction: Codable, Sendable {
    let requestId: String; let projectId: String; let target: String; let action: ActionKind
    let expected: [String: JSONValue]; let body: [String: JSONValue]
    init(target: EntityKey, action: ActionKind, context: ActionContext, body: [String: JSONValue]) throws {
        guard Wire.projectIdIsValid(target.projectId), !target.id.isEmpty else { throw CoreError.invalidIdentity }
        self.requestId = UUID().uuidString.lowercased(); self.projectId = target.projectId; self.target = target.id
        self.action = action; self.expected = context.expected(for: action); self.body = body
    }
    static func answer(option: RemoteNeed.Option, need: RemoteNeed, task: RemoteTask) throws -> Self {
        guard option.action == "answer_need", option.semantic != "open_terminal",
              need.options.contains(where: { $0.optionId == option.optionId && $0.action == option.action }),
              need.source == task.key, need.needId == task.context.needId, need.runId == task.context.runId else {
            throw CoreError.invalidResponse
        }
        return try Self(target: need.source, action: .answerNeed, context: task.context, body: ["option_id": .string(option.optionId)])
    }
}
struct ActionOutcome: Decodable, Sendable {
    let requestId: String; let projectId: String; let target: String; let action: ActionKind
    let state: State; let result: Result?
    enum State: String, Decodable, Sendable {
        case pending, completed, unknown
        init(from decoder: any Decoder) throws {
            self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .unknown
        }
    }
    enum Delivery: String, Decodable, Sendable {
        case delivered, steered, queued, held, unverified, failed, unknown
        init(from decoder: any Decoder) throws {
            self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .unknown
        }
    }
    struct Result: Decodable, Sendable {
        let kind: String; let delivery: Tell?; let accepted: Bool?; let taskId: String?; let taskRevision: String?; let merge: RemoteTask.Merge?
        struct Tell: Decodable, Sendable { let state: Delivery; let reason: String? }
    }
    var preservesDraft: Bool {
        guard state == .completed, let result else { return true }
        if result.kind == "tell" { return ![Delivery.delivered, .steered, .queued].contains(result.delivery?.state) }
        return false
    }
    var label: String {
        guard state != .unknown else { return "Unknown" }
        guard state == .completed, let result else { return "Pending" }
        if let delivery = result.delivery { return delivery.state.rawValue.capitalized }
        if result.kind == "answer" { return "Accepted" }
        if let merge = result.merge { return merge.key.replacingOccurrences(of: "_", with: " ").capitalized }
        return "Completed"
    }
    func validate(for action: RemoteAction) throws {
        guard requestId == action.requestId, projectId == action.projectId, target == action.target,
              self.action == action.action else { throw CoreError.invalidResponse }
        guard state != .unknown else { return }
        guard (state == .pending) == (result == nil) else { throw CoreError.invalidResponse }
        if let result {
            switch action.action {
            case .tell: guard result.kind == "tell", result.delivery != nil else { throw CoreError.invalidResponse }
            case .answerNeed: guard result.kind == "answer", result.accepted == true else { throw CoreError.invalidResponse }
            case .planApprove, .planSendBack, .reviewVerdict:
                guard result.kind == "task", result.taskId == target, result.taskRevision != nil else { throw CoreError.invalidResponse }
            case .merge, .mergeWhenReady, .cancel, .retry:
                guard result.kind == "merge", result.taskId == target, result.merge != nil else { throw CoreError.invalidResponse }
            }
        }
    }
}

@MainActor @Observable final class ActionCoordinator {
    enum State { case idle, sending, outcome(ActionOutcome), refreshRequired(String), failed(String) }
    private(set) var state: State = .idle
    private(set) var lastAction: RemoteAction?
    var drafts: [EntityKey: String] = [:] { didSet { onDraftsChanged(drafts) } }
    var onDraftsChanged: ([EntityKey: String]) -> Void = { _ in }
    var isPending: Bool { if case .sending = state { true } else if case .outcome(let o) = state { o.state == .pending } else { false } }
    private var requiresRefresh = false
    private var generation = UUID()
    func submit(_ action: RemoteAction, client: RemoteClient) async {
        guard !isPending, !requiresRefresh, lastAction?.requestId != action.requestId else { return }
        lastAction = action; state = .sending
        let generation = self.generation
        do {
            let outcome = try await client.perform(action)
            if generation == self.generation { accept(outcome) }
        } catch { if generation == self.generation { reject(error) } }
    }
    func lookup(client: RemoteClient) async {
        guard let lastAction else { return }
        let generation = self.generation
        do {
            let outcome = try await client.outcome(for: lastAction)
            if generation == self.generation { accept(outcome) }
        } catch { if generation == self.generation { reject(error) } }
    }
    func didRefresh() { guard !isPending else { return }; requiresRefresh = false; state = .idle }
    func forget() { generation = UUID(); drafts.removeAll(); lastAction = nil; requiresRefresh = false; state = .idle }
    private func accept(_ outcome: ActionOutcome) {
        state = .outcome(outcome)
        if !outcome.preservesDraft { drafts.removeValue(forKey: EntityKey(projectId: outcome.projectId, id: outcome.target)) }
        if outcome.state == .unknown || [.unknown, .unverified].contains(outcome.result?.delivery?.state) { requiresRefresh = true }
    }
    private func reject(_ error: any Error) {
        if let failure = error as? RemoteFailure {
            if ["stale_context", "result_unknown", "request_id_reused"].contains(failure.error.code) {
                requiresRefresh = true; state = .refreshRequired(failure.error.message)
            } else { state = .failed(failure.error.message) }
        } else {
            requiresRefresh = true
            state = .refreshRequired("Result not known. Refresh work and inspect the result before another action.")
        }
    }
}
