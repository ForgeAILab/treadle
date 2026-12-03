import Foundation
import Observation

struct MergePreview: Decodable {
    let base: String
    let baseSha: String
    let headSha: String
    let report: ApprovalReport
    let tasks: [Member]
    let checks: [String]
    let conflicts: [String]
    let conflictPreview: String
    let blockers: [String]
    let remoteContext: ActionContext
    struct Member: Decodable, Identifiable {
        let id: String
        let title: String
        let review: RemoteTask.Review?
    }
}

enum MergeActions {
    static func make(task: EntityKey, context: ActionContext, kind: ActionKind,
                     settle: Bool = true) throws -> RemoteAction {
        guard [.merge, .mergeWhenReady, .cancel, .retry].contains(kind) else { throw CoreError.invalidResponse }
        if kind == .cancel { return try RemoteAction(target: task, action: kind, context: context, body: [:]) }
        var body: [String: JSONValue] = ["settle": .bool(settle)]
        if kind == .retry { body["when_ready"] = .bool(true) }
        return try RemoteAction(target: task, action: kind, context: context, body: body)
    }
    static func owners(in snapshot: RemoteSnapshot) -> [RemoteTask] {
        snapshot.tasks.filter { $0.id != "root" && $0.branch != nil && ($0.workspace == nil || $0.workspace == $0.id)
            && (!$0.settled || hasAuthorization($0)) && !["merged", "settled"].contains($0.merge.key) }
    }
    static func queue(in snapshot: RemoteSnapshot) -> [RemoteTask] {
        owners(in: snapshot).filter { $0.merge.position != nil || !["none", "cancelled"].contains($0.merge.key) }
            .sorted {
                ($0.merge.position ?? Int.max, $0.projectId, $0.id)
                    < ($1.merge.position ?? Int.max, $1.projectId, $1.id)
            }
    }
    static func hasAuthorization(_ task: RemoteTask) -> Bool {
        task.merge.position != nil || ["armed", "queued", "merging", "held", "main_failing", "conflicts", "check_failed", "failed"].contains(task.merge.key)
    }
    static func cancelNeedsConfirmation(_ task: RemoteTask) -> Bool {
        task.workspaceStatus.checkSlotWait != true &&
            (task.workspaceStatus.gate == "merging" || task.merge.key == "merging" ||
             (hasAuthorization(task) && task.workspaceStatus.key == "checking"))
    }
}

@MainActor @Observable final class MergeDetailModel {
    let key: EntityKey
    let session: DecisionSession
    private(set) var preview: MergePreview?
    private(set) var loading = false
    private(set) var error: String?
    private(set) var checkPosition: Int?
    private var cancelContext: ActionContext?
    var task: RemoteTask? { session.store.snapshot?.tasks.first { $0.key == key } }
    var changed: Bool {
        guard let preview, let task else { return true }
        return task.context.expected(for: .merge) != preview.remoteContext.expected(for: .merge)
    }
    var canAct: Bool { preview != nil && error == nil && !loading && !changed && session.canAct }
    var canCancel: Bool {
        guard let cancelContext, let task else { return false }
        return session.canAct && cancelContext.expected(for: .cancel) == task.context.expected(for: .cancel)
    }
    init(key: EntityKey, session: DecisionSession) {
        self.key = key; self.session = session
        cancelContext = session.store.snapshot?.tasks.first { $0.key == key }?.context
    }
    func load() async {
        guard !loading else { return }
        loading = true; error = nil; preview = nil
        cancelContext = task?.context
        defer { loading = false }
        do {
            let preview = try await session.client.get(MergePreview.self,
                path: ["api", "tasks", key.id, "merge", "preview"], project: key.projectId)
            guard preview.report.id == key.id, preview.remoteContext.headSha == preview.headSha,
                  preview.remoteContext.baseSha == preview.baseSha else { throw CoreError.invalidResponse }
            checkPosition = try await session.client.get(Int?.self, path: ["api", "tasks", key.id, "check-slot"], project: key.projectId)
            self.preview = preview
        } catch { self.error = error.localizedDescription }
    }
    func submit(_ kind: ActionKind, settle: Bool = true) async {
        if kind == .cancel {
            guard canCancel, let cancelContext else { session.report(DecisionError.changed); return }
            do {
                let action = try MergeActions.make(task: key, context: cancelContext, kind: .cancel)
                await session.submit(action)
            } catch { session.report(error) }
            return
        }
        guard canAct, let preview else { session.report(DecisionError.changed); return }
        do {
            let action = try MergeActions.make(task: key, context: preview.remoteContext, kind: kind,
                                              settle: settle)
            await session.submit(action)
        } catch { session.report(error) }
    }
}

struct RetainedLog: Decodable {
    let projectId: String
    let taskId: String
    let kind: String
    let logId: String
    let offset: Int
    let nextOffset: Int
    let dataBase64: String
    let eof: Bool
    let reset: Bool
    let resetReason: String?
}

@MainActor @Observable final class RetainedLogModel {
    let key: EntityKey
    let kind: String
    let client: RemoteClient
    private(set) var bytes = Data()
    private(set) var logId: String?
    private(set) var offset = 0
    private(set) var eof = false
    private(set) var loading = false
    private(set) var error: String?
    init(key: EntityKey, kind: String, client: RemoteClient) { self.key = key; self.kind = kind; self.client = client }
    func read() async {
        guard !loading else { return }
        loading = true; error = nil
        defer { loading = false }
        do {
            var query = [URLQueryItem(name: "kind", value: kind), URLQueryItem(name: "offset", value: String(offset)),
                         URLQueryItem(name: "limit", value: "65536")]
            if let logId { query.append(URLQueryItem(name: "log_id", value: logId)) }
            let chunk = try await client.get(RetainedLog.self, path: RemoteClient.base + ["tasks", key.id, "log"],
                                            project: key.projectId, query: query)
            guard chunk.projectId == key.projectId, chunk.taskId == key.id, chunk.kind == kind,
                  let data = Data(base64Encoded: chunk.dataBase64), data.count <= 65536,
                  chunk.offset >= 0, chunk.nextOffset == chunk.offset + data.count,
                  chunk.reset ? chunk.offset == 0 : (chunk.offset == offset && (logId == nil || logId == chunk.logId)) else {
                throw CoreError.invalidResponse
            }
            if chunk.reset { bytes.removeAll() }
            guard bytes.count + data.count <= 1024 * 1024 else { throw CoreError.oversizedResponse }
            bytes.append(data); logId = chunk.logId; offset = chunk.nextOffset; eof = chunk.eof
        } catch { self.error = error.localizedDescription }
    }
}
