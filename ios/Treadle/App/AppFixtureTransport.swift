#if DEBUG
import Foundation
import UIKit
import UniformTypeIdentifiers

@MainActor final class AppFixtureTransport: RemoteTransport {
    let base: FixtureTransport
    private let fixtures: MobileFixtures
    private let photoMode = ProcessInfo.processInfo.arguments.contains("--photo-attach-fixture")
    private var controllers: Set<EntityKey> = []
    private var uploadedPaths: [String] = []
    init(fixtures: MobileFixtures) {
        self.fixtures = fixtures; base = FixtureTransport(fixtures: fixtures)
        if photoMode {
            if ProcessInfo.processInfo.arguments.contains("--photo-attach-capture") {
                let style: UIUserInterfaceStyle = ProcessInfo.processInfo.arguments.contains("--photo-attach-dark") ? .dark : .light
                Task { @MainActor in
                    for _ in 0..<300 {
                        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
                        if !windows.isEmpty {
                            for window in windows { window.overrideUserInterfaceStyle = style }
                            return
                        }
                        try? await Task.sleep(for: .milliseconds(10))
                    }
                    assertionFailure("Photo capture has no window")
                }
            }
            let image = UIGraphicsImageRenderer(size: CGSize(width: 208, height: 304)).image { context in
                UIColor.white.setFill(); context.fill(CGRect(x: 0, y: 0, width: 208, height: 304))
                UIColor.black.setFill(); UIBezierPath(roundedRect: CGRect(x: 24, y: 32, width: 112, height: 24), cornerRadius: 12).fill()
                UIColor.systemRed.withAlphaComponent(0.2).setFill()
                UIBezierPath(roundedRect: CGRect(x: 24, y: 76, width: 160, height: 56), cornerRadius: 12).fill()
                UIColor.lightGray.setFill()
                for y in [CGFloat(148), 188] { UIBezierPath(roundedRect: CGRect(x: 24, y: y, width: 160, height: 24), cornerRadius: 12).fill() }
                UIColor.systemBlue.setFill(); UIBezierPath(roundedRect: CGRect(x: 24, y: 232, width: 160, height: 40), cornerRadius: 12).fill()
            }
            if let png = image.pngData() {
                UIPasteboard.general.setData(png, forPasteboardType: UTType.png.identifier)
                if ProcessInfo.processInfo.arguments.contains("--photo-attach-capture"),
                   let attachment = try? TerminalAttachment(data: png),
                   let snapshot = try? fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json") {
                    for terminal in snapshot.terminals where terminal.kind == "agent" {
                        TerminalDrafts.shared[terminal.key] = "Signed out again.\nScreenshot attached."
                        TerminalDrafts.shared.setImages([attachment], for: terminal.key)
                    }
                }
            }
        }
    }

    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply {
        if let failure = base.failWith { throw failure }
        let path = request.url?.path ?? ""
        if path.hasSuffix("/control") {
            let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
            guard let terminal = snapshot.terminals.first(where: {
                path.contains("/\($0.id)/") && $0.projectId == request.value(forHTTPHeaderField: "X-Treadle-Project")
            }) else { throw CoreError.invalidIdentity }
            let session = try fixtures.decode(RemoteSession.self, "session.json")
            if request.httpMethod == "POST" { controllers.insert(terminal.key) }
            if request.httpMethod == "DELETE" { controllers.remove(terminal.key) }
            let owns = photoMode ? controllers.contains(terminal.key) : request.httpMethod == "POST"
            let controller: JSONValue = owns
                ? .object(["kind": .string("device"), "device_id": .string(session.device.deviceId), "name": .string("Sample iPhone")]) : .null
            let control: JSONValue = .object([
                "controller": controller, "idle_deadline": request.httpMethod == "POST" ? .number(floor(Date().timeIntervalSince1970 * 1000) + 60000) : .null,
                "size": .object(["cols": .number(Double(terminal.control.size.cols)), "rows": .number(Double(terminal.control.size.rows))])
            ])
            let value: JSONValue = .object(["project_id": .string(terminal.projectId), "target": .string(terminal.id),
                                           "run_id": .string(terminal.runId), "control": control])
            return HTTPReply(status: 200, data: try Wire.encode(value))
        }
        if photoMode, path.hasSuffix("/attachments") || path.hasSuffix("/input") {
            let snapshot = try fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json")
            guard request.httpMethod == "POST", let terminal = snapshot.terminals.first(where: {
                path.contains("/\($0.id)/") && $0.projectId == request.value(forHTTPHeaderField: "X-Treadle-Project")
            }), controllers.contains(terminal.key) else { throw CoreError.invalidIdentity }
            if path.hasSuffix("/attachments") {
                guard let body = request.httpBody, !body.isEmpty, body.count <= 10 * 1024 * 1024,
                      let type = request.value(forHTTPHeaderField: "Content-Type"),
                      ["image/png", "image/jpeg"].contains(type) else {
                    throw CoreError.invalidResponse
                }
                let imagePath = "/sample/workspace/.treadle/attachments/image-\(uploadedPaths.count + 1).png"
                uploadedPaths.append(imagePath)
                return HTTPReply(status: 200, data: try Wire.encode(TerminalAttachmentFixtureReply(path: imagePath)))
            }
            guard let body = request.httpBody,
                  let input = try JSONSerialization.jsonObject(with: body) as? [String: Any],
                  let text = input["text"] as? String, input["paste"] as? Bool == true,
                  input["enter"] as? Bool == true, !uploadedPaths.isEmpty,
                  text.hasSuffix(uploadedPaths.joined(separator: "\n")) else { throw CoreError.invalidResponse }
            uploadedPaths.removeAll()
            return HTTPReply(status: 200, data: Data("{}".utf8))
        }
        // Sample mode deliberately has no approval/action success responses.
        return try await base.send(request, limit: limit)
    }
    func open(_ request: URLRequest) throws -> any RemoteSocket {
        if let failure = base.failWith { throw failure }
        if request.url?.path.hasSuffix("/term") == true {
            let socket = FixtureSocket(messages: [.binary(try fixtures.data("terminal/export.vt"))])
            return socket
        }
        return try base.open(request)
    }
}
private struct TerminalAttachmentFixtureReply: Encodable { let path: String }
#endif
