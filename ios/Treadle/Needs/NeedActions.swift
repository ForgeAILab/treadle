import Foundation
import Observation

enum DecisionError: LocalizedError {
    case blankReply, blankNote, invalidComment, changed, unavailable
    var errorDescription: String? {
        switch self {
        case .blankReply: "Write a reply first."
        case .blankNote: "Write a note first."
        case .invalidComment: "Choose a current step or evidence for this comment."
        case .changed: "This request changed. Refresh and read it again before answering."
        case .unavailable: "Reconnect to your Mac before answering."
        }
    }
}

struct NeedGroup: Identifiable {
    let project: RemoteProject
    let needs: [RemoteNeed]
    var id: String { project.projectId }

    static func all(in snapshot: RemoteSnapshot) -> [Self] {
        snapshot.projects.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
            .compactMap { project in
                var seen = Set<EntityKey>()
                let needs = snapshot.needs.filter { $0.projectId == project.projectId && seen.insert($0.key).inserted }
                    .sorted { $0.needId < $1.needId }
                return needs.isEmpty ? nil : Self(project: project, needs: needs)
            }
    }
}

enum NeedActions {
    static func reply(_ text: String, need: RemoteNeed, task: RemoteTask) throws -> RemoteAction {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw DecisionError.blankReply }
        guard need.textReply, need.source == task.key, need.needId == task.context.needId,
              need.runId == task.context.runId else { throw DecisionError.changed }
        return try RemoteAction(target: need.source, action: .tell, context: task.context,
                                body: ["text": .string(text)])
    }

    static func agent(for need: RemoteNeed, snapshot: RemoteSnapshot) -> String {
        let owner = snapshot.tasks.first { $0.projectId == need.projectId && $0.id == need.workspaceId }
        return owner?.workspaceStatus.agents.first { $0.task == need.taskId }?.who
            ?? snapshot.tasks.first { $0.key == need.source }?.label ?? need.taskId
    }
}

@MainActor @Observable final class DecisionSession {
    let store: SnapshotStore
    let actions: ActionCoordinator
    let client: RemoteClient
    private(set) var requestId: String?
    private(set) var message: String?
    private(set) var needsRefresh = false
    private(set) var refreshing = false

    init(store: SnapshotStore, actions: ActionCoordinator, client: RemoteClient) {
        self.store = store; self.actions = actions; self.client = client
    }

    var canAct: Bool { store.connection == .connected && !actions.isPending && !needsRefresh && !refreshing }
    var ownsResult: Bool { requestId != nil && requestId == actions.lastAction?.requestId }
    var outcome: ActionOutcome? {
        guard ownsResult, case .outcome(let outcome) = actions.state else { return nil }
        return outcome
    }
    var resultText: String? {
        guard ownsResult else { return message }
        switch actions.state {
        case .idle: return message
        case .sending: return "Sending…"
        case .outcome(let result):
            return [result.label, result.result?.delivery?.reason].compactMap { $0 }.joined(separator: ": ")
        case .refreshRequired(let text), .failed(let text): return text
        }
    }

    func report(_ error: any Error) { message = error.localizedDescription }

    func submit(_ action: RemoteAction, need: RemoteNeed? = nil) async {
        guard canAct else { message = DecisionError.unavailable.localizedDescription; return }
        guard let task = store.snapshot?.tasks.first(where: {
            $0.projectId == action.projectId && $0.id == action.target
        }), task.context.expected(for: action.action) == action.expected,
              need == nil || store.snapshot?.needs.contains(where: { $0.key == need?.key && $0.source == need?.source }) == true else {
            needsRefresh = true; message = DecisionError.changed.localizedDescription; return
        }
        message = nil; requestId = action.requestId
        await actions.submit(action, client: client)
        needsRefresh = true
    }

    func lookup() async {
        guard ownsResult, !refreshing else { return }
        await actions.lookup(client: client)
        needsRefresh = true
    }

    @discardableResult func refresh(scope: ReadScope? = nil) async -> Bool {
        guard !refreshing, !actions.isPending else { return false }
        refreshing = true
        defer { refreshing = false }
        do {
            try await store.refresh(scope: scope)
            actions.didRefresh(); requestId = nil; message = nil; needsRefresh = false
            return true
        } catch { message = error.localizedDescription; return false }
    }

    func clearVerifiedReply(need: RemoteNeed, sentText: String) {
        guard let outcome, outcome.state == .completed,
              let delivery = outcome.result?.delivery?.state,
              delivery == .delivered || delivery == .steered,
              actions.drafts[need.key] == sentText else { return }
        actions.drafts.removeValue(forKey: need.key)
    }
}
