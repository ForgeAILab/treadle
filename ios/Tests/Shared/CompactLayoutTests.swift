import SwiftUI
import XCTest
@testable import Treadle

@MainActor final class CompactLayoutTests: XCTestCase {
    private func size<V: View>(_ view: V, width: CGFloat = 320, type: DynamicTypeSize = .large) -> CGSize {
        let host = UIHostingController(rootView: view.environment(\.dynamicTypeSize, type))
        return host.sizeThatFits(in: CGSize(width: width, height: 2_000))
    }

    func testWorkspaceRowsAreAbout72PointsOnOneLineEachAndScaleWithDynamicType() throws {
        let snapshot = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        let catalog = BoardCatalog(snapshot: snapshot)
        let item = try XCTUnwrap(catalog.workspaceList().first { $0.task.projectId == BoardTestSupport.alpha && $0.task.id == "t42" })
        let task = item.task
        let summary = catalog.summary(for: task)
        let long = BoardWorkspaceItem(task: task, name: String(repeating: "long-workspace-name-", count: 20),
                                      projectName: String(repeating: "Long project ", count: 20), lastActivity: 1_800_000_000_000)
        let row = BoardWorkspaceRow(item: item, summary: summary, action: {})
        for width: CGFloat in [320, 390] {
            let normal = size(row, width: width)
            XCTAssertEqual(normal.height, 72, accuracy: 3)
            XCTAssertEqual(size(BoardWorkspaceRow(item: long, summary: summary, action: {}), width: width).height,
                           normal.height, accuracy: 1, "The name and status line each stay on one line")
            XCTAssertGreaterThan(size(row, width: width, type: .accessibility3).height, normal.height)
        }
        let presentation = BoardAgentPresentation(name: "Agent", profile: String(repeating: "profile ", count: 40),
            status: task.workspaceStatus, prompt: String(repeating: "prompt\n", count: 50), needsYou: true)
        let agent = BoardAgentRow(agent: task, presentation: presentation, action: {})
        XCTAssertEqual(size(agent).height, 44, accuracy: 1)
        XCTAssertGreaterThan(size(agent, type: .accessibility3).height, size(agent).height)
    }

    func testSharedRowsHaveOneSubtitleLineAndKeepTouchTargets() {
        let short = TreadleRow(title: "Workspace", subtitle: "Working", action: {})
        let long = TreadleRow(title: "Workspace", subtitle: String(repeating: "Status\n", count: 100), action: {})
        XCTAssertEqual(size(short).height, 44, accuracy: 1)
        XCTAssertEqual(size(long).height, size(short).height, accuracy: 1)
        XCTAssertGreaterThan(size(short, type: .accessibility3).height, size(short).height)
    }

    func testTextPreviewsBoundLayoutWithoutLosingFullUnicodeText() async {
        let text = String(repeating: "Long agent output 🙂 with another line.\n", count: 500) + "FULL_TEXT_SENTINEL"
        let compact = CompactText(text: text)
        let preview = CompactText.preview(text)
        XCTAssertTrue(preview.hasSuffix("…"))
        XCTAssertLessThanOrEqual(preview.count, 513)
        XCTAssertFalse(preview.contains("�"))
        XCTAssertLessThanOrEqual(size(compact).height, 70)
        XCTAssertGreaterThan(size(compact, type: .accessibility3).height, size(compact).height)
        let pager = BoardTextPager()
        await pager.open(compact.source)
        XCTAssertEqual(pager.totalBytes, text.utf8.count)
        XCTAssertTrue(pager.lines.contains { $0.text.contains("FULL_TEXT_SENTINEL") })
        let document = PlanDocumentPreview(markdown: "# Plan\n\n" + text, title: "Plan")
        XCTAssertLessThanOrEqual(size(document).height, 70)
        XCTAssertGreaterThan(size(document, type: .accessibility3).height, size(document).height)
    }
}
