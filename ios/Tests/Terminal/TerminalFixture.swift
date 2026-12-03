import Foundation
import XCTest
@testable import Treadle

@MainActor final class TerminalFixtureSocket: RemoteSocket {
    var frames: [SocketMessage]
    private var waiter: CheckedContinuation<SocketMessage, any Error>?
    private(set) var closed = false
    private(set) var sent: [String] = []
    var onSend: ((String) -> Void)?
    init(_ frames: [SocketMessage]) { self.frames = frames }
    func push(_ frame: SocketMessage) {
        if let waiter { self.waiter = nil; waiter.resume(returning: frame) }
        else { frames.append(frame) }
    }
    func receive() async throws -> SocketMessage {
        try Task.checkCancellation()
        guard !closed else { throw CoreError.disconnected }
        if !frames.isEmpty { return frames.removeFirst() }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { waiter = $0 }
        } onCancel: { Task { @MainActor [weak self] in self?.close() } }
    }
    func send(_ bytes: Data) async throws { XCTFail("Terminal input must use JSON text frames") }
    func sendText(_ text: String) async throws {
        guard !closed else { throw CoreError.disconnected }
        sent.append(text)
        onSend?(text)
    }
    func close() {
        closed = true
        waiter?.resume(throwing: CoreError.disconnected); waiter = nil
    }
    func fail(_ error: any Error) { waiter?.resume(throwing: error); waiter = nil }
}

@MainActor final class TerminalFixture: RemoteTransport {
    let fixtures: MobileFixtures
    let terminal: RemoteTerminal
    let credential: PairedMac
    private(set) var requests: [URLRequest] = []
    private(set) var sockets: [TerminalFixtureSocket] = []
    var nextFrames: [SocketMessage]
    var takeoverFailure: HTTPReply?
    var inputFailure: HTTPReply?
    var inputError: (any Error)?
    var inputHook: (() async -> Void)?
    var uploadHook: (() async throws -> Void)?
    var uploadFailureAt: Int?
    private var uploads = 0
    var postHook: (() -> Void)?
    var controlBody: Data
    var acknowledgeResize = false

    init() throws {
        fixtures = try MobileFixtures()
        let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
        terminal = try XCTUnwrap(snapshot.terminals.first { $0.id == "t43" })
        let session = try fixtures.decode(RemoteSession.self, "session.json")
        credential = PairedMac(machineId: session.machineId, deviceId: session.device.deviceId,
                               name: session.machineName, origin: session.origin,
                               token: "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM",
                               tlsSpkiSha256: try fixtures.decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
        controlBody = try fixtures.response("terminal/exchanges.json", named: "watch_control").data
        nextFrames = [.binary(try fixtures.data("terminal/export.vt"))]
    }
    func client() throws -> RemoteClient { try RemoteClient(credential: credential, transport: self) }
    func open(_ request: URLRequest) throws -> any RemoteSocket {
        requests.append(request)
        let socket = TerminalFixtureSocket(nextFrames)
        socket.onSend = { [weak self, weak socket] text in
            guard let self, self.acknowledgeResize,
                  let resize = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
                  resize["type"] as? String == "resize",
                  var state = try? JSONSerialization.jsonObject(with: self.controlBody) as? [String: Any],
                  var control = state["control"] as? [String: Any] else { return }
            control["size"] = ["cols": resize["cols"], "rows": resize["rows"]]
            state["control"] = control
            if let data = try? JSONSerialization.data(withJSONObject: state) {
                self.controlBody = data
                state["type"] = "control"
                if let event = try? JSONSerialization.data(withJSONObject: state) {
                    socket?.push(.text(String(decoding: event, as: UTF8.self)))
                }
            }
        }
        sockets.append(socket); return socket
    }
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply {
        requests.append(request)
        if request.url!.path.hasSuffix("/attachments") {
            uploads += 1
            try await uploadHook?()
            if uploadFailureAt == uploads {
                return HTTPReply(status: 413, data: Data(#"{"error":{"code":"attachment_too_large","message":"Images must be 10 MB or smaller"}}"#.utf8))
            }
            return HTTPReply(status: 200, data: Data("{\"path\":\"/workspace/.treadle/attachments/image-\(uploads).png\"}".utf8))
        }
        if request.url!.path.hasSuffix("/control") {
            switch request.httpMethod {
            case "POST":
                if let takeoverFailure { return takeoverFailure }
                let response = try fixtures.response("terminal/exchanges.json", named: "take_type_control")
                controlBody = response.data
                postHook?()
                await Task.yield()
                return response
            case "DELETE":
                controlBody = try fixtures.response("terminal/exchanges.json", named: "watch_control").data
                return HTTPReply(status: 200, data: Data("{}".utf8))
            default: return HTTPReply(status: 200, data: controlBody)
            }
        }
        if request.url!.path.hasSuffix("/input") {
            await inputHook?()
            if let inputError { throw inputError }
            if let inputFailure { return inputFailure }
        }
        return HTTPReply(status: 200, data: Data("{}".utf8))
    }
    func scenario(_ name: String) throws -> Data {
        let data = try fixtures.data("terminal/scenarios.json")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let cases = try XCTUnwrap(root["cases"] as? [[String: Any]])
        return try JSONSerialization.data(withJSONObject: XCTUnwrap(cases.first { $0["name"] as? String == name }))
    }
    func controlFrame(_ name: String) throws -> SocketMessage {
        let item = try XCTUnwrap(JSONSerialization.jsonObject(with: scenario(name)) as? [String: Any])
        let frame = try XCTUnwrap(item["server_text_frame"] ?? item["expected_server_frame"])
        return .text(String(decoding: try JSONSerialization.data(withJSONObject: frame), as: UTF8.self))
    }
}

@MainActor func eventually(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
    for _ in 0..<200 {
        if condition() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
    XCTFail("Condition not reached", file: file, line: line)
}
