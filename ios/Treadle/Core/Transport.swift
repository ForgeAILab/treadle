import Foundation

struct RemoteOrigin: Equatable, Sendable {
    let value: String
    init(_ value: String) throws {
        guard let c = URLComponents(string: value), c.scheme == "https", let host = c.host,
              Self.isTailscaleAddress(host), let port = c.port, (1...65535).contains(port),
              c.user == nil, c.password == nil, c.path.isEmpty, c.query == nil, c.fragment == nil,
              value == "https://\(host):\(port)", c.url != nil else { throw CoreError.invalidOrigin }
        self.value = value
    }
    private static func isTailscaleAddress(_ host: String) -> Bool {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return false }
        let bytes = parts.compactMap { UInt8($0) }
        guard bytes.count == 4, zip(parts, bytes).allSatisfy({ String($0.1) == $0.0 }),
              bytes[0] == 100, (64...127).contains(bytes[1]) else { return false }
        return !(bytes[1] == 100 && (bytes[2] == 0 || bytes[2] == 100))
            && !(bytes[1] == 115 && (92...93).contains(bytes[2]))
    }
    func request(_ segments: [String], method: String = "GET", bearer: String?,
                 project: String? = nil, query: [URLQueryItem] = [], body: Data? = nil,
                 websocket: Bool = false) throws -> URLRequest {
        guard !segments.isEmpty, segments.allSatisfy({ !$0.isEmpty && $0 != "." && $0 != ".." }),
              !query.contains(where: { $0.name.lowercased() == "token" }),
              project == nil || Wire.projectIdIsValid(project!) else { throw CoreError.invalidIdentity }
        var c = URLComponents(string: value)!
        if websocket { c.scheme = "wss" }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
        c.percentEncodedPath = "/" + segments.map { $0.addingPercentEncoding(withAllowedCharacters: allowed)! }.joined(separator: "/")
        c.queryItems = query.isEmpty ? nil : query
        guard let url = c.url else { throw CoreError.invalidOrigin }
        var r = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30)
        r.httpMethod = method
        r.httpBody = body
        if let bearer {
            guard Wire.secretIsValid(bearer) else { throw CoreError.invalidIdentity }
            r.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization")
        }
        if let project { r.setValue(project, forHTTPHeaderField: "X-Treadle-Project") }
        if body != nil { r.setValue("application/json", forHTTPHeaderField: "Content-Type") }
        return r
    }
}

struct RemoteIdentity: Equatable, Sendable {
    let origin: RemoteOrigin
    let tlsSpkiSha256: String
    init(origin: String, tlsSpkiSha256: String) throws {
        self.origin = try RemoteOrigin(origin)
        guard Wire.secretIsValid(tlsSpkiSha256) else { throw CoreError.invalidIdentity }
        self.tlsSpkiSha256 = tlsSpkiSha256
    }
}

struct HTTPReply: Sendable { let status: Int; let data: Data; var retryAfter: Int? = nil }
enum SocketMessage: Sendable {
    case text(String), binary(Data)
}
@MainActor protocol RemoteSocket: AnyObject, Sendable {
    func receive() async throws -> SocketMessage
    func send(_ bytes: Data) async throws
    func sendText(_ text: String) async throws
    func close()
}
@MainActor protocol RemoteTransport: Sendable {
    func bound(to identity: RemoteIdentity) throws -> any RemoteTransport
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply
    func open(_ request: URLRequest) throws -> any RemoteSocket
}
#if DEBUG
extension RemoteTransport {
    func bound(to identity: RemoteIdentity) throws -> any RemoteTransport { self }
}
#endif
@MainActor final class HTTPSTransport: RemoteTransport {
    private let session: URLSession?
    let trust: PinnedSessionDelegate?
    init(identity: RemoteIdentity? = nil) {
        guard let identity else { session = nil; trust = nil; return }
        let trust = PinnedSessionDelegate(identity: identity)
        self.trust = trust
        let configuration = URLSessionConfiguration.ephemeral
        configuration.urlCache = nil
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.connectionProxyDictionary = [:]
        session = URLSession(configuration: configuration, delegate: trust, delegateQueue: nil)
    }
    deinit { session?.invalidateAndCancel() }
    func bound(to identity: RemoteIdentity) throws -> any RemoteTransport {
        if let trust {
            guard trust.identity == identity else { throw CoreError.identityChanged }
            return self
        }
        return HTTPSTransport(identity: identity)
    }
    private func session(for request: URLRequest, scheme: String) throws -> URLSession {
        guard let session, let trust else { throw CoreError.invalidIdentity }
        if let failure = trust.failure { throw failure }
        guard let url = request.url, let c = URLComponents(url: url, resolvingAgainstBaseURL: false),
              c.scheme == scheme, c.user == nil, c.password == nil, c.fragment == nil,
              let host = c.host, let port = c.port,
              "https://\(host):\(port)" == trust.identity.origin.value else { throw CoreError.identityChanged }
        return session
    }
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply {
        do {
            let session = try session(for: request, scheme: "https")
            let (bytes, response) = try await session.bytes(for: request)
            guard let response = response as? HTTPURLResponse else { throw CoreError.invalidResponse }
            if let failure = trust?.failure { throw failure }
            guard !(300...399).contains(response.statusCode) else { throw CoreError.invalidResponse }
            guard response.expectedContentLength <= limit else { throw CoreError.oversizedResponse }
            var data = Data()
            for try await byte in bytes {
                guard data.count < limit else { throw CoreError.oversizedResponse }
                data.append(byte)
            }
            return HTTPReply(status: response.statusCode, data: data,
                             retryAfter: response.value(forHTTPHeaderField: "Retry-After").flatMap(Int.init))
        } catch { throw trust?.failure ?? error }
    }
    func open(_ request: URLRequest) throws -> any RemoteSocket {
        let session = try session(for: request, scheme: "wss")
        let task = session.webSocketTask(with: request)
        task.maximumMessageSize = 8 * 1024 * 1024
        task.resume()
        return WebSocket(task: task, trust: trust!)
    }
}
@MainActor final class WebSocket: RemoteSocket {
    let task: URLSessionWebSocketTask
    let trust: PinnedSessionDelegate
    init(task: URLSessionWebSocketTask, trust: PinnedSessionDelegate) { self.task = task; self.trust = trust }
    func receive() async throws -> SocketMessage {
        if let failure = trust.failure { throw failure }
        let timeout = Task { @MainActor in
            try await Task.sleep(for: .seconds(60))
            task.cancel(with: .goingAway, reason: nil)
        }
        defer { timeout.cancel() }
        do {
            switch try await task.receive() {
            case .data(let data): return .binary(data)
            case .string(let string): return .text(string)
            @unknown default: throw CoreError.invalidResponse
            }
        } catch {
            if let failure = trust.failure { throw failure }
            if task.closeCode.rawValue == 4001 || (task.response as? HTTPURLResponse)?.statusCode == 401 { throw CoreError.revoked }
            throw error
        }
    }
    func send(_ bytes: Data) async throws {
        if let failure = trust.failure { throw failure }
        guard bytes.count <= 65536 else { throw CoreError.oversizedResponse }
        do { try await task.send(.data(bytes)) } catch { throw trust.failure ?? error }
    }
    func sendText(_ text: String) async throws {
        if let failure = trust.failure { throw failure }
        guard text.utf8.count <= 65536 else { throw CoreError.oversizedResponse }
        do { try await task.send(.string(text)) } catch { throw trust.failure ?? error }
    }
    func close() { task.cancel(with: .goingAway, reason: nil) }
}

struct RemoteFailure: Decodable, Error, LocalizedError, Sendable {
    let error: Body
    struct Body: Decodable, Sendable {
        let code: String; let message: String; let current: Current?; let details: JSONValue?
    }
    struct Current: Decodable, Sendable {
        let projectId: String; let taskId: String; let context: ActionContext
        let workspaceStatus: WorkspaceStatus; let need: RemoteNeed?
    }
    var errorDescription: String? { error.message }
}
@MainActor final class RemoteClient {
    static let base = ["api", "remote", "v1"]
    let credential: PairedMac
    let transport: any RemoteTransport
    let origin: RemoteOrigin
    init(credential: PairedMac, transport: any RemoteTransport) throws {
        let identity = try credential.identity()
        self.credential = credential; self.transport = try transport.bound(to: identity); origin = identity.origin
    }
    static func checked<T: Decodable>(_ type: T.Type, reply: HTTPReply) throws -> T {
        if reply.status == 401 { throw CoreError.revoked }
        guard (200...299).contains(reply.status) else { throw try Wire.decode(RemoteFailure.self, from: reply.data) }
        return try Wire.decode(type, from: reply.data)
    }
    func get<T: Decodable>(_ type: T.Type, path: [String], project: String? = nil,
                           query: [URLQueryItem] = [], limit: Int = 2 * 1024 * 1024) async throws -> T {
        let r = try origin.request(path, bearer: credential.token, project: project, query: query)
        return try Self.checked(type, reply: await transport.send(r, limit: limit))
    }
    func session() async throws -> RemoteSession {
        let s = try await get(RemoteSession.self, path: Self.base + ["session"])
        guard s.machineId == credential.machineId, s.origin == credential.origin,
              s.device.deviceId == credential.deviceId, s.device.revokedAt == nil, s.device.scope.isV1 else { throw CoreError.invalidIdentity }
        return s
    }
    func snapshot(scope: ReadScope) async throws -> RemoteSnapshot {
        let s = try await get(RemoteSnapshot.self, path: Self.base + ["snapshot"], query: scope.query(), limit: 8 * 1024 * 1024)
        guard s.machineId == credential.machineId, s.scope == scope.normalized else { throw CoreError.invalidIdentity }
        return s
    }
    func events(scope: ReadScope, since: RemoteCursor?) throws -> any RemoteSocket {
        var query = try scope.query()
        if let since { query.append(URLQueryItem(name: "since", value: "\(since.epoch):\(since.seq)")) }
        return try transport.open(origin.request(Self.base + ["events"], bearer: credential.token, query: query, websocket: true))
    }
    func terminal(path: [String], project: String) throws -> any RemoteSocket {
        try transport.open(origin.request(path, bearer: credential.token, project: project, websocket: true))
    }
    func perform(_ action: RemoteAction) async throws -> ActionOutcome {
        let data = try Wire.encode(action)
        guard data.count <= 65536 else { throw CoreError.oversizedResponse }
        let request = try origin.request(Self.base + ["actions"], method: "POST", bearer: credential.token, body: data)
        let outcome = try Self.checked(ActionOutcome.self, reply: await transport.send(request, limit: 2 * 1024 * 1024))
        try outcome.validate(for: action)
        return outcome
    }
    func uploadAttachment(_ data: Data, contentType: String, target: EntityKey) async throws -> String {
        guard !data.isEmpty, data.count <= 10 * 1024 * 1024 else { throw CoreError.oversizedResponse }
        guard ["image/png", "image/jpeg"].contains(contentType) else { throw CoreError.invalidResponse }
        var request = try origin.request(Self.base + ["terminals", target.id, "attachments"], method: "POST",
                                         bearer: credential.token, project: target.projectId, body: data)
        request.setValue(contentType, forHTTPHeaderField: "Content-Type")
        let reply = try Self.checked(TerminalAttachmentReply.self, reply: await transport.send(request, limit: 65536))
        guard reply.path.hasPrefix("/"), !reply.path.contains(where: { $0.isNewline || $0 == "\0" }) else {
            throw CoreError.invalidResponse
        }
        return reply.path
    }
    func outcome(for action: RemoteAction) async throws -> ActionOutcome {
        let outcome = try await get(ActionOutcome.self, path: Self.base + ["actions", action.requestId])
        try outcome.validate(for: action)
        return outcome
    }
}
