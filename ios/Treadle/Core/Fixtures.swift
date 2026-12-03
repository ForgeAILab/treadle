#if DEBUG
import Foundation

struct MobileFixtures {
    let root: URL
    init(bundle: Bundle = .main) throws {
        guard let root = bundle.url(forResource: "mobile", withExtension: nil) else { throw CoreError.invalidResponse }
        self.root = root
    }
    func data(_ path: String) throws -> Data {
        guard !path.hasPrefix("/"), !path.split(separator: "/").contains("..") else { throw CoreError.invalidResponse }
        return try Data(contentsOf: root.appendingPathComponent(path))
    }
    func decode<T: Decodable>(_ type: T.Type, _ path: String) throws -> T { try Wire.decode(type, from: data(path)) }
    func response(_ file: String, named name: String) throws -> HTTPReply {
        let document = try JSONSerialization.jsonObject(with: data(file)) as? [String: Any]
        let cases = document?["cases"] as? [[String: Any]]
        guard let response = cases?.first(where: { $0["name"] as? String == name })?["response"] as? [String: Any],
              let body = response["body"], let status = response["status"] as? Int else { throw CoreError.invalidResponse }
        return HTTPReply(status: status, data: try JSONSerialization.data(withJSONObject: body, options: [.sortedKeys]))
    }
}
@MainActor final class FixtureTransport: RemoteTransport {
    let fixtures: MobileFixtures
    var requests: [URLRequest] = []
    var scripted: [HTTPReply] = []
    var delay: Duration?
    var messages: [Data] = []
    var failWith: (any Error)?
    private(set) var identities: [RemoteIdentity] = []
    private(set) var sockets: [FixtureSocket] = []
    init(fixtures: MobileFixtures) { self.fixtures = fixtures }
    func bound(to identity: RemoteIdentity) throws -> any RemoteTransport { identities.append(identity); return self }
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply {
        await Task.yield()
        if let delay { try await Task.sleep(for: delay) }
        try Task.checkCancellation()
        requests.append(request)
        if let failWith { throw failWith }
        let reply: HTTPReply
        if !scripted.isEmpty { reply = scripted.removeFirst() }
        else {
            switch request.url?.path {
            case "/api/remote/v1/session": reply = HTTPReply(status: 200, data: try fixtures.data("session.json"))
            case "/api/remote/v1/snapshot":
                let selected = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)?.queryItems?.contains { $0.name == "projects" } == true
                reply = HTTPReply(status: 200, data: try fixtures.data(selected ? "snapshots/selected-project.json" : "snapshots/all-open.json"))
            default: throw CoreError.invalidResponse
            }
        }
        guard reply.data.count <= limit else { throw CoreError.oversizedResponse }
        return reply
    }
    func open(_ request: URLRequest) throws -> any RemoteSocket {
        requests.append(request)
        if let failWith { throw failWith }
        let socket = FixtureSocket(messages: messages.map { .text(String(decoding: $0, as: UTF8.self)) }); sockets.append(socket); return socket
    }
}
@MainActor final class FixtureSocket: RemoteSocket {
    var messages: [SocketMessage]
    private(set) var sent: [Data] = []
    private(set) var sentText: [String] = []
    private(set) var closed = false
    init(messages: [SocketMessage]) { self.messages = messages }
    func receive() async throws -> SocketMessage {
        await Task.yield()
        try Task.checkCancellation()
        guard !closed else { throw CoreError.disconnected }
        if !messages.isEmpty { return messages.removeFirst() }
        try await Task.sleep(for: .seconds(3600))
        throw CoreError.disconnected
    }
    func send(_ bytes: Data) async throws { guard !closed else { throw CoreError.disconnected }; sent.append(bytes) }
    func sendText(_ text: String) async throws { guard !closed else { throw CoreError.disconnected }; sentText.append(text) }
    func close() { closed = true }
}
#endif
