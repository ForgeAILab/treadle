import Foundation
import Observation

struct BoardDiffStat: Decodable, Sendable {
    let files: Int; let insertions: Int; let deletions: Int
    var text: String { "\(files) files · +\(insertions) −\(deletions)" }
}
struct BoardDiffFile: Decodable, Identifiable, Sendable {
    let path: String; let insertions: Int; let deletions: Int; let untracked: Bool; let note: String?
    var id: String { path }
}
struct BoardDiff: Decodable, Sendable {
    let stat: BoardDiffStat; let files: [BoardDiffFile]; let patch: String; let notes: [String]?
}
struct BoardReport: Decodable, Sendable {
    let id: String; let title: String; let branch: String?; let settledAt: Int64?
    let elapsedMs: Int64; let progress: Progress; let agents: [Agent]; let diff: BoardDiffStat
    let files: [BoardDiffFile]; let commits: [Commit]; let merged: Bool; let cleanup: String?
    struct Agent: Decodable, Identifiable, Sendable {
        let task: String; let title: String; let status: String; let phase: String
        let progress: Progress; let steps: [RemoteTask.Step]
        var id: String { task }
    }
    struct Commit: Decodable, Identifiable, Sendable {
        let sha: String; let subject: String; let at: Int64
        var id: String { sha }
    }
}
struct BoardFileSnapshot: Decodable, Equatable, Sendable {
    let branch: String; let sha: String?; let showingMain: Bool; let mainExists: Bool
    let status: String; let size: Int; let contents: String?
    var text: String? {
        guard status == "present", let contents, let bytes = Data(base64Encoded: contents), !bytes.contains(0) else { return nil }
        return String(data: bytes, encoding: .utf8)
    }
}
struct BoardLog: Decodable, Sendable {
    let projectId: String; let taskId: String; let kind: String; let logId: String
    let offset: Int; let nextOffset: Int; let dataBase64: String
    let eof: Bool; let reset: Bool; let resetReason: String?
}
struct BoardEvidence: Decodable, Identifiable, Sendable {
    let id: String; let task: String; let step: String?; let label: String?; let at: Int64
    let kind: String; let plain: String?
}

@MainActor @Observable final class BoardResource<Value> {
    private(set) var value: Value?
    private(set) var fetchedAt: Date?
    private(set) var loading = false
    private(set) var error: String?

    func load(_ read: () async throws -> Value) async {
        guard !loading else { return }
        loading = true; error = nil
        defer { loading = false }
        do {
            let next = try await read()
            try Task.checkCancellation()
            value = next; fetchedAt = Date()
        } catch is CancellationError { }
        catch { self.error = error.localizedDescription }
    }
}

@MainActor @Observable final class BoardWorkspaceReader {
    static let detailLimit = 2 * 1024 * 1024
    static let diffLimit = 1024 * 1024
    let key: EntityKey
    let client: RemoteClient?
    let report = BoardResource<BoardReport>()
    let changes = BoardResource<BoardDiff>()
    let file = BoardResource<BoardFileSnapshot>()
    let evidence = BoardResource<[BoardEvidence]>()

    init(key: EntityKey, client: RemoteClient?) { self.key = key; self.client = client }
    private func clientOrThrow() throws -> RemoteClient {
        guard let client else { throw CoreError.disconnected }
        return client
    }
    private var taskPath: [String] { ["api", "tasks", key.id] }
    func loadReport() async {
        await report.load {
            let value = try await clientOrThrow().get(BoardReport.self, path: taskPath + ["report"], project: key.projectId, limit: Self.detailLimit)
            guard value.id == key.id else { throw CoreError.invalidIdentity }
            return value
        }
    }
    func loadChanges() async {
        await changes.load {
            try await clientOrThrow().get(BoardDiff.self, path: taskPath + ["diff"], project: key.projectId, limit: Self.diffLimit)
        }
    }
    func loadEvidence() async {
        await evidence.load {
            let values = try await clientOrThrow().get([BoardEvidence].self, path: taskPath + ["evidence"], project: key.projectId, limit: Self.detailLimit)
            guard values.allSatisfy({ $0.task == key.id }) else { throw CoreError.invalidIdentity }
            return values
        }
    }
    func loadFile(path: String, settled: Bool) async {
        await file.load {
            guard settled, !path.isEmpty, !path.hasPrefix("/"), !path.contains("\\"),
                  !path.split(separator: "/").contains(where: { $0 == ".." || $0 == "." }) else { throw CoreError.invalidIdentity }
            let value = try await clientOrThrow().get(BoardFileSnapshot.self, path: taskPath + ["file"], project: key.projectId,
                                                    query: [URLQueryItem(name: "path", value: path)], limit: Self.detailLimit)
            guard value.size >= 0, value.size <= Self.detailLimit else { throw CoreError.oversizedResponse }
            if value.status == "present" {
                guard let contents = value.contents, let bytes = Data(base64Encoded: contents), bytes.count == value.size else { throw CoreError.invalidResponse }
            }
            return value
        }
    }
}

@MainActor @Observable final class BoardLogReader {
    static let pageLimit = 65536
    static let bufferLimit = 256 * 1024
    let key: EntityKey
    let kind: String
    let client: RemoteClient?
    private(set) var bytes = Data()
    private(set) var logId: String?
    private(set) var nextOffset = 0
    private(set) var eof = false
    private(set) var loading = false
    private(set) var error: String?
    private(set) var resetReason: String?
    private(set) var fetchedAt: Date?
    var full: Bool { bytes.count >= Self.bufferLimit }
    var text: String { String(decoding: bytes, as: UTF8.self) }

    init(key: EntityKey, kind: String, client: RemoteClient?) { self.key = key; self.kind = kind; self.client = client }
    func loadNext(restart: Bool = false) async {
        guard !loading else { return }
        guard restart || !full else { return }
        loading = true; error = nil
        defer { loading = false }
        do {
            guard let client, ["check", "merge"].contains(kind) else { throw CoreError.disconnected }
            let offset = restart ? 0 : nextOffset
            let identity = restart ? nil : logId
            var query = [URLQueryItem(name: "kind", value: kind), URLQueryItem(name: "offset", value: String(offset)),
                         URLQueryItem(name: "limit", value: String(min(Self.pageLimit, Self.bufferLimit - (restart ? 0 : bytes.count))))]
            if let identity { query.append(URLQueryItem(name: "log_id", value: identity)) }
            let value = try await client.get(BoardLog.self, path: RemoteClient.base + ["tasks", key.id, "log"],
                                             project: key.projectId, query: query, limit: 96 * 1024)
            try Task.checkCancellation()
            guard value.projectId == key.projectId, value.taskId == key.id, value.kind == kind,
                  let chunk = Data(base64Encoded: value.dataBase64), chunk.count <= Self.pageLimit,
                  value.offset >= 0, value.nextOffset >= value.offset, value.nextOffset - value.offset == chunk.count,
                  value.reset ? value.offset == 0 : value.offset == offset,
                  identity == nil || value.reset || value.logId == identity else { throw CoreError.invalidResponse }
            var next = (restart || value.reset) ? Data() : bytes
            guard next.count + chunk.count <= Self.bufferLimit else { throw CoreError.oversizedResponse }
            next.append(chunk); bytes = next; logId = value.logId; nextOffset = value.nextOffset
            eof = value.eof; resetReason = value.reset ? value.resetReason : nil; fetchedAt = Date()
        } catch is CancellationError { }
        catch { self.error = error.localizedDescription }
    }
}
