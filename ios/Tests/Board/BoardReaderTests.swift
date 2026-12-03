import XCTest
@testable import Treadle

@MainActor final class BoardReaderTests: XCTestCase {
    private let key = EntityKey(projectId: BoardTestSupport.alpha, id: "t47")

    func testReadersAreLazyAndReportSurvivesMissingWorktreeAndRefreshFailure() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        let reader = BoardWorkspaceReader(key: key, client: client)
        XCTAssertTrue(transport.requests.isEmpty)
        transport.scripted = [try BoardTestSupport.report()]
        await reader.loadReport()
        XCTAssertEqual(reader.report.value?.title, "Retained fixture report")
        XCTAssertEqual(reader.report.value?.agents.first?.steps.first?.summary, "Retained after worktree removal")
        XCTAssertEqual(transport.requests.last?.url?.path, "/api/tasks/t47/report")
        XCTAssertEqual(transport.requests.last?.value(forHTTPHeaderField: "X-Treadle-Project"), key.projectId)
        XCTAssertNotNil(reader.report.fetchedAt)
        transport.failWith = CoreError.disconnected
        await reader.loadReport()
        XCTAssertNotNil(reader.report.error)
        XCTAssertEqual(reader.report.value?.cleanup, "Worktree removed")
        XCTAssertNil(reader.changes.value)
    }
    func testReportRejectsWrongTaskIdentity() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        transport.scripted = [try BoardTestSupport.report(id: "t42")]
        let reader = BoardWorkspaceReader(key: key, client: client)
        await reader.loadReport()
        XCTAssertNil(reader.report.value)
        XCTAssertNotNil(reader.report.error)
    }
    func testActiveChangesReadOnlyBoundedPatch() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        let reader = BoardWorkspaceReader(key: key, client: client)
        transport.scripted = [try BoardTestSupport.diff()]
        await reader.loadChanges()
        XCTAssertEqual(reader.changes.value?.stat.files, 1)
        XCTAssertEqual(transport.requests.map { $0.url!.path }, ["/api/tasks/t47/diff"])
        await reader.loadFile(path: "README.md", settled: false)
        XCTAssertNotNil(reader.file.error)
        XCTAssertEqual(transport.requests.count, 1)
        transport.scripted = [HTTPReply(status: 200, data: Data(repeating: 32, count: BoardWorkspaceReader.diffLimit + 1))]
        await reader.loadChanges()
        XCTAssertNotNil(reader.changes.error)
        XCTAssertEqual(reader.changes.value?.stat.files, 1)
    }
    func testSettledFileUsesConfinedAPIAndPreservesExactText() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        let reader = BoardWorkspaceReader(key: key, client: client)
        let text = "# Saved report\nA long prose line wraps on the phone.\n"
        transport.scripted = [try BoardTestSupport.reply(["branch": "fixture/retained", "showing_main": false,
            "main_exists": true, "status": "present", "size": text.utf8.count, "contents": Data(text.utf8).base64EncodedString()])]
        await reader.loadFile(path: "docs/saved report.md", settled: true)
        XCTAssertEqual(reader.file.value?.text, text)
        XCTAssertEqual(transport.requests.last?.url?.path, "/api/tasks/t47/file")
        let query = URLComponents(url: try XCTUnwrap(transport.requests.last?.url), resolvingAgainstBaseURL: false)?.queryItems
        XCTAssertEqual(query?.first?.value, "docs/saved report.md")
        for path in ["/etc/passwd", "../secret", "docs/../secret", "..\\secret"] {
            await reader.loadFile(path: path, settled: true)
            XCTAssertNotNil(reader.file.error)
        }
        XCTAssertEqual(transport.requests.count, 1)
    }
    func testC0LogChunksUseOffsetsAndResetOldBuffer() async throws {
        let (fixtures, transport, client, _) = try BoardTestSupport.context()
        let logKey = EntityKey(projectId: key.projectId, id: "t46")
        let reader = BoardLogReader(key: logKey, kind: "check", client: client)
        XCTAssertTrue(transport.requests.isEmpty)
        for name in ["running_check", "running_at_eof", "replaced_log", "truncated_log"] {
            transport.scripted = [try fixtures.response("logs/reads.json", named: name)]
            await reader.loadNext()
            XCTAssertNil(reader.error, name)
        }
        XCTAssertEqual(reader.text, "fixture-check\nPASS\n")
        XCTAssertEqual(reader.nextOffset, 19)
        XCTAssertEqual(reader.resetReason, "truncated")
        let query = URLComponents(url: try XCTUnwrap(transport.requests[1].url), resolvingAgainstBaseURL: false)?.queryItems
        XCTAssertEqual(query?.first { $0.name == "offset" }?.value, "19")
        XCTAssertEqual(query?.first { $0.name == "log_id" }?.value, "log:check:t46:1")
    }
    func testRetainedFailedAndRemovedWorktreeLogsUseC0Responses() async throws {
        let (fixtures, transport, client, _) = try BoardTestSupport.context()
        for (id, kind, name, text) in [("t47", "check", "settled_failed_check", "FAIL\n"), ("t46", "merge", "removed_worktree_merge_log", "LANDED\n")] {
            transport.scripted = [try fixtures.response("logs/reads.json", named: name)]
            let reader = BoardLogReader(key: EntityKey(projectId: key.projectId, id: id), kind: kind, client: client)
            await reader.loadNext()
            XCTAssertEqual(reader.text, text)
            XCTAssertTrue(reader.eof)
        }
    }
    func testLogsRejectForeignIdentityAndBoundAccumulatedBytes() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        let reader = BoardLogReader(key: key, kind: "check", client: client)
        for page in 0..<4 {
            transport.scripted = [try BoardTestSupport.log(key: key, offset: page * BoardLogReader.pageLimit,
                                                          bytes: Data(repeating: 65, count: BoardLogReader.pageLimit))]
            await reader.loadNext()
            XCTAssertNil(reader.error)
        }
        XCTAssertTrue(reader.full)
        await reader.loadNext()
        XCTAssertEqual(transport.requests.count, 4)
        transport.scripted = [try BoardTestSupport.log(key: EntityKey(projectId: BoardTestSupport.beta, id: key.id), offset: 0, bytes: Data())]
        await reader.loadNext(restart: true)
        XCTAssertNotNil(reader.error)
        XCTAssertEqual(reader.bytes.count, BoardLogReader.bufferLimit)
    }
    func testMalformedLogOffsetsCannotAlterDisplayedBytes() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        transport.scripted = [try BoardTestSupport.log(key: key, offset: 99, bytes: Data("wrong offset".utf8))]
        let reader = BoardLogReader(key: key, kind: "check", client: client)
        await reader.loadNext()
        XCTAssertNotNil(reader.error)
        XCTAssertTrue(reader.bytes.isEmpty)
    }
}
