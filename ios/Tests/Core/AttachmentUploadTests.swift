import XCTest
@testable import Treadle

@MainActor final class AttachmentUploadTests: XCTestCase {
    func testRawUploadCanExceedActionLimitAndUsesPinnedClientTransport() async throws {
        let fixture = try TerminalFixture(), client = try fixture.client()
        let bytes = Data([137, 80, 78, 71, 13, 10, 26, 10]) + Data(count: 100_000)
        let path = try await client.uploadAttachment(bytes, contentType: "image/png", target: fixture.terminal.key)
        XCTAssertTrue(path.hasPrefix("/workspace/.treadle/attachments/"))
        let request = try XCTUnwrap(fixture.requests.last)
        XCTAssertEqual(request.httpBody, bytes)
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "image/png")
        XCTAssertEqual(request.value(forHTTPHeaderField: "X-Treadle-Project"), fixture.terminal.projectId)
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer \(fixture.credential.token)")
    }

    func testOversizedOrUnsupportedUploadDoesNotReachTransport() async throws {
        let fixture = try TerminalFixture(), client = try fixture.client()
        for (bytes, type) in [(Data(count: 10 * 1024 * 1024 + 1), "image/png"),
                              (Data([1]), "image/heic"), (Data(), "image/jpeg")] {
            do {
                _ = try await client.uploadAttachment(bytes, contentType: type, target: fixture.terminal.key)
                XCTFail("Invalid upload must be refused")
            } catch {}
        }
        XCTAssertTrue(fixture.requests.isEmpty)
    }
}
