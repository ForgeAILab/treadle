import Foundation

struct TerminalAttachmentReply: Decodable, Sendable { let path: String }

enum CoreError: Error, Equatable, LocalizedError {
    case unsupportedVersion, invalidOrigin, invalidIdentity, identityChanged, invalidPairing, expiredPairing
    case snapshotRequired, invalidResponse, oversizedResponse, disconnected, revoked
    var errorDescription: String? {
        switch self {
        case .unsupportedVersion: "This Mac uses an unsupported protocol version."
        case .invalidOrigin: "Pair using the HTTPS address shown by your Mac."
        case .invalidIdentity: "The Mac identity changed. Pair again on your Mac."
        case .identityChanged: "Mac identity changed. Pair again."
        case .invalidPairing: "The pairing details do not match. Scan a new code."
        case .expiredPairing: "This code expired. Scan a new code on your Mac."
        case .snapshotRequired: "Work changed while disconnected. Refreshing the snapshot."
        case .invalidResponse: "The Mac returned an invalid response."
        case .oversizedResponse: "The response is too large. Select fewer projects."
        case .disconnected: "The Mac is unavailable. Check Tailscale and retry."
        case .revoked: "Access was revoked. Pair again on your Mac."
        }
    }
}

protocol Versioned { var version: Int { get } }
enum Wire {
    static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let value = try decoder.decode(type, from: data)
        if let versioned = value as? any Versioned, versioned.version != 1 {
            throw CoreError.unsupportedVersion
        }
        return value
    }
    static func encode<T: Encodable>(_ value: T) throws -> Data {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = .sortedKeys
        return try encoder.encode(value)
    }
    static func projectIdIsValid(_ value: String) -> Bool {
        value.count == 16 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    static func secretIsValid(_ value: String) -> Bool {
        value.utf8.count == 43 && value.utf8.allSatisfy {
            (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 95
        }
    }
}

enum JSONValue: Codable, Equatable, Sendable {
    case null, bool(Bool), number(Double), string(String), array([JSONValue]), object([String: JSONValue])
    init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let b = try? c.decode(Bool.self) { self = .bool(b) }
        else if let n = try? c.decode(Double.self) { self = .number(n) }
        else if let s = try? c.decode(String.self) { self = .string(s) }
        else if let a = try? c.decode([JSONValue].self) { self = .array(a) }
        else { self = .object(try c.decode([String: JSONValue].self)) }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let b): try c.encode(b)
        case .number(let n): try c.encode(n)
        case .string(let s): try c.encode(s)
        case .array(let a): try c.encode(a)
        case .object(let o): try c.encode(o)
        }
    }
    var string: String? { if case .string(let s) = self { s } else { nil } }
    var object: [String: JSONValue]? { if case .object(let o) = self { o } else { nil } }
}

struct EntityKey: Hashable, Codable, Sendable {
    let projectId: String
    let id: String
}
struct Progress: Codable, Equatable, Sendable { let done: Int; let total: Int }
struct RemoteCursor: Codable, Equatable, Sendable { let epoch: String; let seq: UInt64 }
enum ReadScope: Codable, Equatable, Sendable {
    case all, projects([String])
    var normalized: Self {
        if case .projects(let ids) = self { .projects(Array(Set(ids)).sorted()) } else { .all }
    }
    enum CodingKeys: String, CodingKey { case projects }
    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        if let value = try? c.decode(String.self, forKey: .projects), value == "all_open" { self = .all }
        else {
            let ids = try c.decode([String].self, forKey: .projects)
            guard !ids.isEmpty, ids.allSatisfy(Wire.projectIdIsValid) else { throw CoreError.invalidIdentity }
            self = .projects(Array(Set(ids)).sorted())
        }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .all: try c.encode("all_open", forKey: .projects)
        case .projects(let ids): try c.encode(Array(Set(ids)).sorted(), forKey: .projects)
        }
    }
    func query() throws -> [URLQueryItem] {
        if case .projects(let ids) = self {
            guard !ids.isEmpty, ids.allSatisfy(Wire.projectIdIsValid) else { throw CoreError.invalidIdentity }
            return [URLQueryItem(name: "projects", value: Array(Set(ids)).sorted().joined(separator: ","))]
        }
        return []
    }
    func includes(_ project: String) -> Bool {
        if case .projects(let ids) = self { ids.contains(project) } else { true }
    }
}
struct RemoteScope: Codable, Equatable, Sendable {
    let projects: String
    let actions: [String]
    var isV1: Bool { projects == "all_open" && Set(actions).isSuperset(of: ["needs", "approvals", "merge", "terminal"]) }
}
struct RemoteDevice: Codable, Sendable {
    let deviceId: String; let name: String; let scope: RemoteScope
    let createdAt: Int64; let lastSeenAt: Int64?; let revokedAt: Int64?
}
struct RemoteSession: Decodable, Versioned, Sendable {
    let version: Int; let machineId: String; let machineName: String; let origin: String
    let buildId: String; let device: RemoteDevice; let capabilities: Capabilities; let limits: Limits
    struct Capabilities: Decodable, Sendable {
        let actions: [ActionKind]; let terminal: Bool; let logs: Bool; let notifications: Notifications
        struct Notifications: Decodable, Sendable { let directForeground: Bool; let relay: Bool }
        enum CodingKeys: String, CodingKey { case actions, terminal, logs, notifications }
        init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            actions = try c.decode([String].self, forKey: .actions).compactMap(ActionKind.init(rawValue:))
            terminal = try c.decode(Bool.self, forKey: .terminal)
            logs = try c.decode(Bool.self, forKey: .logs)
            notifications = try c.decode(Notifications.self, forKey: .notifications)
        }
    }
    struct Limits: Decodable, Sendable {
        let httpPerMinute: Int; let eventConnections: Int; let terminalConnections: Int
        let inputBytes: Int; let snapshotBytes: Int; let logBytes: Int
    }
}
struct ActionContext: Codable, Equatable, Sendable {
    let taskRevision: String; let runId: String?; let needId: String?
    let planRevision: String?; let reviewRevision: String?; let workRevision: String?
    let headSha: String?; let baseSha: String?; let previewRevision: String?; let mergeRevision: String?
    func expected(for kind: ActionKind) -> [String: JSONValue] {
        var fields: [String: JSONValue] = ["task_revision": .string(taskRevision)]
        func put(_ key: String, _ value: String?) { fields[key] = value.map(JSONValue.string) ?? .null }
        switch kind {
        case .answerNeed, .tell: put("run_id", runId); put("need_id", needId)
        case .planApprove, .planSendBack: put("plan_revision", planRevision)
        case .reviewVerdict:
            put("review_revision", reviewRevision); put("work_revision", workRevision)
            put("head_sha", headSha); put("base_sha", baseSha)
        case .merge, .mergeWhenReady, .retry:
            put("merge_revision", mergeRevision); put("preview_revision", previewRevision)
            put("head_sha", headSha); put("base_sha", baseSha)
        case .cancel: put("merge_revision", mergeRevision)
        }
        return fields
    }
}
struct WorkspaceStatus: Codable, Equatable, Sendable {
    let agents: [AgentStatus]; let gate: String; let merge: MergeStatus
    let needs: CanonicalNeed?; let sourceTask: String?
    let key: String; let name: String; let detail: String; let colour: String
    var checkSlotWait: Bool? = nil
    struct AgentStatus: Codable, Equatable, Sendable {
        let task: String; let who: String; let now: String; let needs: CanonicalNeed?; let colour: String
        var status: WorkspaceStatus? = nil
    }
    struct CanonicalNeed: Codable, Equatable, Sendable { let kind: String; let prompt: String?; let reason: String? }
    struct MergeStatus: Codable, Equatable, Sendable { let key: String; let name: String; let position: Int? }
}
struct RemoteProject: Codable, Sendable { let projectId: String; let name: String; let git: Bool; let progress: Progress }
struct RemoteTask: Codable, Sendable {
    let projectId: String; let id: String; let title: String; let label: String?
    let workspace: String?; let branch: String?; let settled: Bool
    let status: String; let activityStatus: String; let phase: String; let workspaceStatus: WorkspaceStatus
    let progress: Progress; let steps: [Step]; let hasTerminal: Bool; let context: ActionContext
    let plan: Plan; let review: Review?; let merge: Merge; let check: Check?
    /// Unix ms of the latest progress, floored to the minute by the Mac; nil if no progress was made.
    let lastProgressAt: Int64?
    let chatTitle: String?
    var key: EntityKey { EntityKey(projectId: projectId, id: id) }
    struct Step: Codable, Sendable {
        let id: String; let kind: String?; let title: String; let status: String
        let summary: String?; let verification: String?; let note: String?
    }
    struct Plan: Codable, Sendable { let required: Bool; let state: String }
    struct Review: Codable, Sendable { let state: String; let summary: String?; let requestedAt: Int64; let finishedAt: Int64? }
    struct Merge: Codable, Sendable { let key: String; let position: Int?; let reason: String?; let whenReady: Bool; let settle: Bool }
    struct Check: Codable, Sendable { let state: String; let command: String; let logAvailable: Bool }
}
struct RemoteNeed: Codable, Sendable {
    let projectId: String; let taskId: String; let workspaceId: String; let needId: String; let runId: String?
    let kind: String; let prompt: String; let textReply: Bool; let options: [Option]
    /// Unix ms when the need was first seen; nil when the Mac did not send it.
    let since: Int64?
    var key: EntityKey { EntityKey(projectId: projectId, id: needId) }
    var source: EntityKey { EntityKey(projectId: projectId, id: taskId) }
    struct Option: Codable, Sendable { let optionId: String; let label: String; let semantic: String; let action: String? }
}
struct TerminalControl: Codable, Sendable {
    let controller: Controller?; let idleDeadline: Int64?; let size: Size
    struct Controller: Codable, Sendable { let kind: String; let deviceId: String?; let name: String? }
    struct Size: Codable, Sendable { let rows: Int; let cols: Int }
}
struct RemoteTerminal: Codable, Sendable {
    let projectId: String; let id: String; let workspaceId: String; let kind: String
    let title: String; let status: String; let runId: String; let savedScreen: Bool; let control: TerminalControl
    var key: EntityKey { EntityKey(projectId: projectId, id: id) }
}
struct RemoteSnapshot: Codable, Versioned, Sendable {
    let version: Int; let machineId: String; var capturedAt: Int64; let scope: ReadScope; var cursor: RemoteCursor
    var projects: [RemoteProject]; var tasks: [RemoteTask]; var needs: [RemoteNeed]; var terminals: [RemoteTerminal]
}
struct AttentionEvent: Decodable, Versioned, Sendable {
    let version: Int; let eventId: String; let machineId: String; let projectId: String; let taskId: String
    let kind: String; let at: Int64; let identity: [String: String]; let target: String
    var semanticId: String { "\(machineId)/\(projectId)/\(taskId)/\(kind)/\(identity.sorted { $0.key < $1.key })" }
}
struct NavigationTarget: Codable, Versioned, Equatable, Sendable {
    let version: Int; let machineId: String; let projectId: String; let taskId: String; let needId: String?
    static func decode(_ opaque: String) throws -> Self {
        var value = opaque.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        value += String(repeating: "=", count: (4 - value.count % 4) % 4)
        guard value.count <= 8192, let data = Data(base64Encoded: value) else { throw CoreError.invalidIdentity }
        let target = try Wire.decode(Self.self, from: data)
        guard UUID(uuidString: target.machineId) != nil, Wire.projectIdIsValid(target.projectId),
              !target.taskId.isEmpty, !target.taskId.contains("/"), target.taskId.utf8.count <= 256 else {
            throw CoreError.invalidIdentity
        }
        return target
    }
}
enum RemoteEvent: Decodable, Sendable {
    case snapshot(RemoteSnapshot), ready(Ready), changes(Changes), heartbeat(Heartbeat), snapshotRequired(Required)
    case unknown
    struct Ready: Decodable, Versioned, Sendable {
        let version: Int; let machineId: String; let scope: ReadScope; let from: RemoteCursor; let head: RemoteCursor
    }
    struct Changes: Decodable, Sendable {
        let cursor: RemoteCursor; let at: Int64; let projects: [RemoteProject]; let tasks: [RemoteTask]
        let needs: [RemoteNeed]; let terminals: [RemoteTerminal]; let removed: [Removal]; let attention: [AttentionEvent]
        struct Removal: Decodable, Sendable { let entity: String; let projectId: String; let id: String }
    }
    struct Heartbeat: Decodable, Sendable { let at: Int64; let cursor: RemoteCursor }
    struct Required: Decodable, Sendable { let reason: String; let cursor: RemoteCursor }
    enum CodingKeys: String, CodingKey { case type, snapshot }
    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "snapshot":
            let s = try c.decode(RemoteSnapshot.self, forKey: .snapshot)
            guard s.version == 1 else { throw CoreError.unsupportedVersion }; self = .snapshot(s)
        case "ready":
            let r = try Ready(from: decoder)
            guard r.version == 1 else { throw CoreError.unsupportedVersion }; self = .ready(r)
        case "changes": self = .changes(try Changes(from: decoder))
        case "heartbeat": self = .heartbeat(try Heartbeat(from: decoder))
        case "snapshot_required": self = .snapshotRequired(try Required(from: decoder))
        default: self = .unknown
        }
    }
}
