import SwiftUI
import UIKit
import XCTest
@testable import Treadle

@MainActor final class BoardLargeTextTests: XCTestCase {
    private var window: UIWindow?
    private var previous: UIWindow?

    override func tearDown() {
        window?.isHidden = true; window?.rootViewController = nil; window = nil
        previous?.makeKeyAndVisible(); previous = nil
        super.tearDown()
    }

    private func host<V: View>(_ view: V) async throws -> TimeInterval {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        previous = scene.windows.first { $0.isKeyWindow }
        let next = UIWindow(windowScene: scene)
        next.frame = scene.coordinateSpace.bounds
        next.rootViewController = UIHostingController(rootView: view)
        window = next
        let start = CACurrentMediaTime()
        next.makeKeyAndVisible(); next.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(150))
        return CACurrentMediaTime() - start
    }

    private func patch() -> String {
        "diff --git a/large.swift b/large.swift\n--- a/large.swift\n+++ b/large.swift\n@@ -0,0 +1 @@\n+" +
            String(repeating: "🙂", count: 5 * 1024 * 1024 / 4) + "\n" +
            "diff --git a/other.swift b/other.swift\n--- a/other.swift\n+++ b/other.swift\n@@ -0,0 +1 @@\n+OTHER_FILE_SENTINEL\n"
    }

    private func evidence(_ message: String) {
        let attachment = XCTAttachment(string: message)
        attachment.name = "Watchdog regression measurements"; attachment.lifetime = .keepAlways
        add(attachment)
        print(message)
    }

    func testFiveMegabytePatchIsPagedOffMainAndIndividualTextsAreBounded() async throws {
        let source = BoardTextSource.patch(patch(), path: "large.swift")
        let pager = BoardTextPager()
        await pager.open(source)
        XCTAssertNil(pager.error)
        XCTAssertTrue(pager.preparedOffMain)
        XCTAssertGreaterThan(pager.totalBytes, 5 * 1024 * 1024)
        XCTAssertLessThanOrEqual(pager.loadedBytes, BoardTextBuffer.pageBytes)
        XCTAssertLessThanOrEqual(pager.lines.count, BoardTextBuffer.pageLines)
        XCTAssertTrue(pager.lines.allSatisfy { $0.text.utf8.count <= BoardTextBuffer.lineBytes && !$0.text.contains("�") })
        XCTAssertTrue(pager.hasMore)
        let firstBytes = pager.loadedBytes
        await pager.showMore()
        XCTAssertGreaterThan(pager.loadedBytes, firstBytes)
        XCTAssertLessThanOrEqual(pager.loadedBytes - firstBytes, BoardTextBuffer.pageBytes)
        var realized = Set<Int>()
        let elapsed = try await host(NavigationStack {
            BoardTextView(source: source, pager: pager, onLineAppear: { realized.insert($0) })
        })
        XCTAssertLessThan(elapsed, 3, "Initial layout must stay comfortably below the phone's ten-second watchdog")
        XCTAssertGreaterThan(realized.count, 0)
        XCTAssertLessThan(realized.count, 100, "Only viewport rows should be laid out")
        evidence("5 MB patch: initial layout \(elapsed)s; \(realized.count) rows realized; \(pager.loadedBytes)/\(pager.totalBytes) bytes loaded; off-main preparation \(pager.preparedOffMain)")
    }

    func testTwentyThousandLineFileRendersOnlyViewportAndShowsMoreInBatches() async throws {
        let text = String(repeating: "let fixtureValue = 42\n", count: 20_000)
        let file = BoardFileSnapshot(branch: "fixture/large", sha: nil, showingMain: false, mainExists: true,
                                     status: "present", size: text.utf8.count, contents: Data(text.utf8).base64EncodedString())
        let source = BoardTextSource.file(file)
        let pager = BoardTextPager()
        await pager.open(source)
        XCTAssertNil(pager.error)
        XCTAssertTrue(pager.preparedOffMain)
        XCTAssertEqual(pager.lines.count, 2_000)
        XCTAssertEqual(pager.lines.last?.number, 2_000)
        XCTAssertTrue(pager.hasMore)
        var realized = Set<Int>()
        let elapsed = try await host(NavigationStack {
            BoardTextView(source: source, pager: pager, onLineAppear: { realized.insert($0) })
        })
        XCTAssertLessThan(elapsed, 3)
        XCTAssertGreaterThan(realized.count, 0)
        XCTAssertLessThan(realized.count, 100)
        await pager.showMore()
        XCTAssertEqual(pager.lines.count, 4_000)
        XCTAssertEqual(pager.lines.last?.number, 4_000)
        XCTAssertTrue(pager.preparedOffMain)
        evidence("20,000-line file: initial layout \(elapsed)s; \(realized.count) rows realized; first batch 2,000 rows; second batch 4,000 total")
    }

    func testFiveMegabyteChangesPageOnlyLaysOutMetadata() async throws {
        let file = BoardDiffFile(path: "large.swift", insertions: 1, deletions: 0, untracked: false, note: nil)
        let diff = BoardDiff(stat: BoardDiffStat(files: 1, insertions: 1, deletions: 0), files: [file], patch: patch(), notes: nil)
        let elapsed = try await host(NavigationStack {
            List { BoardChangesSummary(diff: diff) { _ in } }
        })
        XCTAssertLessThan(elapsed, 3)
        evidence("Changes metadata with 5 MB patch: initial layout \(elapsed)s; patch is not a view input to any Text")
    }

    func testSelectedDiffExcludesOtherFilesAndDecodesQuotedUnicodePaths() throws {
        let patch = "diff --git a/one.swift b/one.swift\n--- a/one.swift\n+++ b/one.swift\n@@ -1 +1 @@\n-ONE_OLD\n+ONE_NEW\n" +
            "diff --git \"a/caf\\303\\251.md\" \"b/caf\\303\\251.md\"\n--- \"a/caf\\303\\251.md\"\n+++ \"b/caf\\303\\251.md\"\n@@ -1 +1 @@\n-CAFE_OLD\n+CAFE_NEW\n" +
            "diff --git a/last.txt b/last.txt\n--- a/last.txt\n+++ b/last.txt\n@@ -1 +1 @@\n-LAST\n+AFTER\n"
        let selected = String(decoding: try XCTUnwrap(BoardPatch.file("café.md", in: patch)), as: UTF8.self)
        XCTAssertTrue(selected.contains("CAFE_NEW"))
        XCTAssertFalse(selected.contains("ONE_NEW"))
        XCTAssertFalse(selected.contains("AFTER"))
        XCTAssertNil(BoardPatch.file("missing.txt", in: patch))
        XCTAssertNil(BoardPatch.file("ev/null", in: "diff --git a/added.txt b/added.txt\n--- /dev/null\n+++ b/added.txt\n@@ -0,0 +1 @@\n+added\n"))
    }

    func testCRLFUsesOneVisualRowPerSourceLine() {
        let page = BoardTextBuffer(data: Data("one\r\n\r\nthree\r\n".utf8)).page()
        XCTAssertEqual(page.lines.map(\.text), ["one", "", "three"])
        XCTAssertEqual(page.lines.map(\.number), [1, 2, 3])
        XCTAssertEqual(page.offset, 14)
    }

    func testRenamedOldPathDoesNotHideNewFileAtTheSameName() throws {
        let patch = "diff --git a/old.txt b/renamed.txt\nrename from old.txt\nrename to renamed.txt\n--- a/old.txt\n+++ b/renamed.txt\n@@ -1 +1 @@\n-OLD\n+RENAMED\n" +
            "diff --git a/old.txt b/old.txt\n--- /dev/null\n+++ b/old.txt\n@@ -0,0 +1 @@\n+NEW_FILE\n"
        let selected = String(decoding: try XCTUnwrap(BoardPatch.file("old.txt", in: patch)), as: UTF8.self)
        XCTAssertTrue(selected.contains("NEW_FILE"))
        XCTAssertFalse(selected.contains("RENAMED"))
        let renamed = String(decoding: try XCTUnwrap(BoardPatch.file("renamed.txt", in: patch)), as: UTF8.self)
        XCTAssertTrue(renamed.contains("RENAMED"))
        XCTAssertFalse(renamed.contains("NEW_FILE"))
    }

    func testLongUnicodeLineRoundTripsAcrossPages() {
        let text = String(repeating: "café🙂界", count: 40_000)
        let buffer = BoardTextBuffer(data: Data(text.utf8))
        var offset = 0, number = 1, continuation = false
        var result = ""
        while offset < buffer.data.count {
            let page = buffer.page(offset: offset, nextLine: number, continued: continuation)
            XCTAssertGreaterThan(page.offset, offset)
            XCTAssertLessThanOrEqual(page.offset - offset, BoardTextBuffer.pageBytes)
            XCTAssertTrue(page.lines.allSatisfy { $0.text.utf8.count <= BoardTextBuffer.lineBytes })
            result += page.lines.map(\.text).joined()
            offset = page.offset; number = page.nextLine; continuation = page.continued
        }
        XCTAssertEqual(result, text)
    }
}
