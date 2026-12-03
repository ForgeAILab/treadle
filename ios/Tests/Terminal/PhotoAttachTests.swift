import ImageIO
import UniformTypeIdentifiers
import UIKit
import XCTest
@testable import Treadle

@MainActor final class PhotoAttachTests: XCTestCase {
    override func setUp() async throws { TerminalDrafts.shared.clear() }
    override func tearDown() async throws { TerminalDrafts.shared.clear() }

    private func image(_ color: UIColor = .red) -> UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 24, height: 36)).image { context in
            color.setFill(); context.fill(CGRect(x: 0, y: 0, width: 24, height: 36))
        }
    }
    private func start(kind: String = "agent") async throws -> (TerminalFixture, TerminalInputModel) {
        let fixture = try TerminalFixture(), original = fixture.terminal
        let terminal = RemoteTerminal(projectId: original.projectId, id: original.id, workspaceId: original.workspaceId,
                                      kind: kind, title: original.title, status: original.status, runId: original.runId,
                                      savedScreen: false, control: original.control)
        let session = TerminalSession(client: try fixture.client(), terminal: terminal)
        session.start()
        await eventually { session.hasExport }
        return (fixture, TerminalInputModel(session: session))
    }
    private func input(_ fixture: TerminalFixture) throws -> [String: Any] {
        let request = try XCTUnwrap(fixture.requests.last { $0.url!.path.hasSuffix("/input") })
        return try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(request.httpBody)) as? [String: Any])
    }

    func testUploadOrderTypesProjectAndOneMessageWithReturn() async throws {
        let (fixture, model) = try await start()
        defer { model.session.stop() }
        let png = try XCTUnwrap(image().pngData()), jpeg = try XCTUnwrap(image(.blue).jpegData(compressionQuality: 1))
        XCTAssertTrue(model.attach(png)); XCTAssertTrue(model.attach(jpeg))
        model.draft = "Look at these"
        await model.send()?.value
        let requests = fixture.requests.filter { $0.httpMethod == "POST" }
        XCTAssertEqual(requests.map { $0.url!.lastPathComponent }, ["control", "attachments", "attachments", "input"])
        let uploads = requests.filter { $0.url!.lastPathComponent == "attachments" }
        XCTAssertEqual(uploads.map { $0.value(forHTTPHeaderField: "Content-Type") }, ["image/png", "image/jpeg"])
        XCTAssertEqual(uploads.first?.httpBody, png)
        for request in uploads {
            XCTAssertEqual(request.url!.path, "/api/remote/v1/terminals/\(model.session.terminal.id)/attachments")
            XCTAssertEqual(request.value(forHTTPHeaderField: "X-Treadle-Project"), model.session.terminal.projectId)
            XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer \(fixture.credential.token)")
        }
        let sent = try input(fixture)
        XCTAssertEqual(sent["text"] as? String, "Look at these\n\n/workspace/.treadle/attachments/image-1.png\n/workspace/.treadle/attachments/image-2.png")
        XCTAssertEqual(sent["paste"] as? Bool, true); XCTAssertEqual(sent["enter"] as? Bool, true)
        XCTAssertEqual(model.draft, ""); XCTAssertTrue(model.images.isEmpty)
    }

    func testImagesAloneAndDuplicateSendWhileUploading() async throws {
        let (fixture, model) = try await start()
        defer { model.session.stop() }
        XCTAssertTrue(model.attach(try XCTUnwrap(image().pngData())))
        XCTAssertTrue(model.canSend)
        var pending: CheckedContinuation<Void, Never>?
        fixture.uploadHook = { await withCheckedContinuation { pending = $0 } }
        let send = try XCTUnwrap(model.send())
        await eventually { pending != nil }
        XCTAssertTrue(model.sending); XCTAssertFalse(model.canSend); XCTAssertNil(model.send())
        XCTAssertNotNil(model.uploadProgress)
        fixture.uploadHook = nil; pending?.resume()
        await send.value
        XCTAssertEqual(try input(fixture)["text"] as? String, "/workspace/.treadle/attachments/image-1.png")
    }

    func testFailureKeepsAllImagesAndTextAndRetryUploadsEverythingAgain() async throws {
        let (fixture, model) = try await start()
        defer { model.session.stop() }
        for _ in 0..<3 { XCTAssertTrue(model.attach(try XCTUnwrap(image().pngData()))) }
        let ids = model.images.map(\.id)
        model.draft = "Keep this"
        fixture.uploadFailureAt = 2
        await model.send()?.value
        XCTAssertEqual(model.images.map(\.id), ids); XCTAssertEqual(model.draft, "Keep this")
        XCTAssertNotNil(model.session.message)
        XCTAssertFalse(fixture.requests.contains { $0.url!.path.hasSuffix("/input") })
        XCTAssertEqual(fixture.requests.filter { $0.url!.path.hasSuffix("/attachments") }.count, 2)
        fixture.uploadFailureAt = nil; fixture.inputError = CoreError.disconnected
        await model.send()?.value
        XCTAssertEqual(model.images.map(\.id), ids); XCTAssertEqual(model.draft, "Keep this")
        XCTAssertEqual(fixture.requests.filter { $0.url!.path.hasSuffix("/attachments") }.count, 5)
        fixture.inputError = nil
        await model.send()?.value
        XCTAssertTrue(model.images.isEmpty)
        XCTAssertEqual(fixture.requests.filter { $0.url!.path.hasSuffix("/attachments") }.count, 8)
    }

    func testNoUploadWithoutControlOrOnShellAndHideStopsRemainingUploads() async throws {
        let (fixture, model) = try await start()
        defer { model.session.stop() }
        let png = try XCTUnwrap(image().pngData())
        XCTAssertTrue(model.attach(png)); XCTAssertTrue(model.attach(png))
        fixture.takeoverFailure = HTTPReply(status: 409, data: Data(#"{"error":{"code":"control_busy","message":"Busy"}}"#.utf8))
        await model.send()?.value
        XCTAssertFalse(fixture.requests.contains { $0.url!.path.hasSuffix("/attachments") })
        fixture.takeoverFailure = nil
        fixture.uploadHook = { model.hide() }
        await model.send()?.value
        XCTAssertEqual(model.images.count, 2)
        XCTAssertEqual(fixture.requests.filter { $0.url!.path.hasSuffix("/attachments") }.count, 1)
        XCTAssertFalse(fixture.requests.contains { $0.url!.path.hasSuffix("/input") })
        let (_, shell) = try await start(kind: "shell")
        defer { shell.session.stop() }
        XCTAssertFalse(shell.attach(png)); XCTAssertFalse(shell.canAttach)
    }

    func testLimitsPNGPreservationAndHEICConversionWithoutResizing() throws {
        let fixture = try TerminalFixture()
        let model = TerminalInputModel(session: TerminalSession(client: try fixture.client(), terminal: fixture.terminal))
        let original = image(), png = try XCTUnwrap(original.pngData())
        let attachment = try TerminalAttachment(data: png)
        XCTAssertEqual(attachment.data, png); XCTAssertEqual(attachment.contentType, "image/png")
        let heic = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(heic, UTType.heic.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(original.cgImage), nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        let converted = try TerminalAttachment(data: heic as Data)
        XCTAssertEqual(converted.contentType, "image/jpeg")
        let decoded = try XCTUnwrap(UIImage(data: converted.data))
        XCTAssertEqual(decoded.cgImage?.width, original.cgImage?.width)
        XCTAssertEqual(decoded.cgImage?.height, original.cgImage?.height)
        var oversized = png
        oversized.append(Data(count: TerminalAttachment.maxBytes + 1 - png.count))
        XCTAssertFalse(model.attach(oversized))
        XCTAssertEqual(model.notice, "Images must be 10 MB or smaller")
        var boundary = png
        boundary.append(Data(count: TerminalAttachment.maxBytes - png.count))
        XCTAssertTrue(model.attach(boundary), "Exactly 10 MiB is allowed")
        for _ in 0..<3 { XCTAssertTrue(model.attach(png)) }
        XCTAssertFalse(model.canAttach); XCTAssertFalse(model.attach(png)); XCTAssertEqual(model.images.count, 4)
        model.removeImage(model.images[1].id)
        XCTAssertTrue(model.canAttach); XCTAssertTrue(model.attach(png))
    }

    func testDraftSurvivesHideAndReopenAndForgetClearsImagesWithText() async throws {
        let (_, model) = try await start()
        defer { model.session.stop() }
        XCTAssertTrue(model.attach(try XCTUnwrap(image().pngData())))
        model.draft = "Draft"; let ids = model.images.map(\.id)
        model.hide(); model.show()
        let reopened = TerminalInputModel(session: model.session)
        XCTAssertEqual(reopened.images.map(\.id), ids); XCTAssertEqual(reopened.draft, "Draft")
        TerminalDrafts.shared.clear()
        XCTAssertTrue(reopened.images.isEmpty); XCTAssertEqual(reopened.draft, "")
    }

    func testClearingDraftsDuringUploadStopsTheMessageAndDoesNotRestoreImages() async throws {
        let (fixture, model) = try await start()
        defer { model.session.stop() }
        XCTAssertTrue(model.attach(try XCTUnwrap(image().pngData())))
        model.draft = "Forget this"
        fixture.uploadHook = { TerminalDrafts.shared.clear() }
        await model.send()?.value
        XCTAssertFalse(fixture.requests.contains { $0.url!.path.hasSuffix("/input") })
        XCTAssertTrue(model.images.isEmpty); XCTAssertEqual(model.draft, "")
    }
}
