import SwiftUI
import UIKit
import XCTest
@testable import Treadle

@MainActor final class BoardViewTests: XCTestCase {
    private var window: UIWindow?
    private var previousWindow: UIWindow?
    override func tearDown() {
        window?.isHidden = true; window?.rootViewController = nil; window?.windowScene = nil; window = nil
        previousWindow?.makeKeyAndVisible(); previousWindow = nil
        super.tearDown()
    }
    private func host<V: View>(_ view: V, dark: Bool = false, typeSize: DynamicTypeSize = .accessibility3) async throws {
        let animations = UIView.areAnimationsEnabled
        UIView.setAnimationsEnabled(false)
        defer { UIView.setAnimationsEnabled(animations) }
        if previousWindow == nil { previousWindow = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).first { $0.isKeyWindow } }
        window?.isHidden = true; window?.rootViewController = nil; window?.windowScene = nil
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let next = UIWindow(windowScene: scene)
        next.frame = scene.coordinateSpace.bounds
        next.overrideUserInterfaceStyle = dark ? .dark : .light
        next.rootViewController = UIHostingController(rootView: view.environment(\.dynamicTypeSize, typeSize)
            .preferredColorScheme(dark ? .dark : .light).transaction { $0.disablesAnimations = true })
        next.makeKeyAndVisible(); window = next
        next.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(700))
    }
    private func navigation(_ controller: UIViewController?) -> UINavigationController? {
        if let controller = controller as? UINavigationController { return controller }
        for child in controller?.children ?? [] { if let found = navigation(child) { return found } }
        return nil
    }
    private func title() -> String? { navigation(window?.rootViewController)?.navigationBar.topItem?.title }
    private func scrollViews(_ view: UIView) -> [UIScrollView] {
        ((view as? UIScrollView).map { [$0] } ?? []) + view.subviews.flatMap(scrollViews)
    }
    private func segmentedControl(_ view: UIView) -> UISegmentedControl? {
        if let control = view as? UISegmentedControl { return control }
        return view.subviews.compactMap(segmentedControl).first
    }
    private func scroll(_ offset: CGFloat) async throws {
        let list = try XCTUnwrap(window.flatMap { scrollViews($0).first { $0.contentSize.height > $0.bounds.height } })
        list.setContentOffset(CGPoint(x: 0, y: min(offset, max(0, list.contentSize.height - list.bounds.height))), animated: false)
        window?.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(500))
    }
    /// Lists estimate unseen row heights, so step to the end until the offset settles.
    private func scrollToEnd() async throws {
        let list = try XCTUnwrap(window.flatMap { scrollViews($0).max { $0.contentSize.height < $1.contentSize.height } })
        for _ in 0..<6 {
            let end = max(0, list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height)
            list.setContentOffset(CGPoint(x: 0, y: end), animated: false)
            window?.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(150))
        }
    }
    private func capture(_ name: String) async throws {
        let view = try XCTUnwrap(window)
        let image = UIGraphicsImageRenderer(bounds: view.bounds).image { _ in view.drawHierarchy(in: view.bounds, afterScreenUpdates: true) }
        let attachment = XCTAttachment(image: image); attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
        let directory = FileManager.default.temporaryDirectory
        guard FileManager.default.fileExists(atPath: directory.appendingPathComponent("t275-capture-enabled").path) else { return }
        let ready = directory.appendingPathComponent("t275-capture-ready")
        let ack = directory.appendingPathComponent("t275-capture-ack")
        try Data(name.utf8).write(to: ready, options: .atomic)
        // Keep this scene stable until simctl has captured and acknowledged it.
        for _ in 0..<300 {
            if (try? String(contentsOf: ack, encoding: .utf8)) == name {
                try FileManager.default.removeItem(at: ready)
                return
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTFail("External simulator capture did not acknowledge \(name)")
    }
    func testWorkspaceDetailsDoNotFetchTerminalOrReportBytes() async throws {
        let (_, transport, client, store) = try BoardTestSupport.context()
        try await store.refresh(); transport.requests = []
        let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        try await host(BoardView(store: store, client: client, initialPath: [.workspace(owner)]))
        XCTAssertEqual(title(), "Shared fixture workspace")
        assertOnlyAgentIdentityReads(transport)
    }
    func testBetaDetailsRemainQualifiedByProject() async throws {
        let (_, transport, client, store) = try BoardTestSupport.context()
        try await store.refresh(); transport.requests = []
        let beta = EntityKey(projectId: BoardTestSupport.beta, id: "t42")
        try await host(NavigationStack { BoardWorkspaceView(store: store, key: beta, client: client) { _ in } })
        XCTAssertEqual(title(), "Same ID in another project")
        assertOnlyAgentIdentityReads(transport)
    }
    func testChangesPickerFetchesOnlyDiffAndHasNoInlinePatch() async throws {
        let (_, transport, client, store) = try BoardTestSupport.context()
        try await store.refresh(); transport.requests = []
        let key = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        try await host(NavigationStack { BoardWorkspaceView(store: store, key: key, client: client) { _ in } })
        try await scroll(350)
        assertOnlyAgentIdentityReads(transport)
        transport.requests = []; transport.scripted = [try BoardTestSupport.diff()]
        let control = try XCTUnwrap(window.flatMap(segmentedControl))
        control.selectedSegmentIndex = 1
        control.sendActions(for: .valueChanged)
        try await scroll(650)
        XCTAssertEqual(transport.requests.map { $0.url!.path }, ["/api/tasks/t42/diff"])
        XCTAssertFalse(window.map { scrollViews($0).contains { $0.contentSize.width > $0.bounds.width } } ?? true)
    }
    private func assertOnlyAgentIdentityReads(_ transport: FixtureTransport, file: StaticString = #filePath, line: UInt = #line) {
        for request in transport.requests {
            XCTAssertEqual(request.httpMethod, "GET", file: file, line: line)
            XCTAssertTrue(["/api/tasks/t42", "/api/tasks/t43"].contains(request.url?.path),
                          "Only agent identity reads are allowed; no report, patch or terminal fetch", file: file, line: line)
        }
    }
    func testCaptureBoardStatesAndDetailInBothAppearances() async throws {
        let (fixtures, transport, client, store) = try BoardTestSupport.context()
        try await store.refresh()
        for dark in [false, true] {
            let appearance = dark ? "dark" : "light"
            try await host(BoardHarness(store: store, client: client), dark: dark)
            XCTAssertEqual(title(), "Workspaces")
            try await capture("board-\(appearance)-large")
            let owner = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
            try await host(NavigationStack { BoardWorkspaceView(store: store, key: owner, client: client) { _ in } }, dark: dark)
            try await scroll(350)
            try await capture("steps-\(appearance)-large")
            transport.scripted = [try BoardTestSupport.diff(patch: "diff --git a/code.swift b/code.swift\n@@ -1 +1 @@\n-let count = 0\n+let count = aVeryLongFixtureFunctionName(argument: anotherLongFixtureArgument)\n")]
            try await host(NavigationStack { BoardWorkspaceView(store: store, key: owner, client: client, initialContent: .changes) { _ in } }, dark: dark)
            try await scroll(700)
            try await capture("changes-\(appearance)-large")
        }
        let (_, _, _, loading) = try BoardTestSupport.context()
        try await host(BoardHarness(store: loading)); try await capture("loading-light-large")
        let (_, emptyTransport, _, empty) = try BoardTestSupport.context()
        emptyTransport.scripted = [HTTPReply(status: 200, data: try fixtures.data("session.json")), HTTPReply(status: 200, data: try fixtures.data("snapshots/empty.json"))]
        try await empty.refresh()
        XCTAssertEqual(BoardContentState(snapshot: empty.snapshot, connection: empty.connection), .empty)
        try await host(BoardHarness(store: empty)); try await capture("empty-light-large")
        let (_, offlineTransport, _, offline) = try BoardTestSupport.context()
        offlineTransport.failWith = CoreError.disconnected; offline.start()
        for _ in 0..<100 where offline.connection == .connecting { await Task.yield() }
        try await host(BoardHarness(store: offline)); try await capture("offline-light-large"); offline.stop()
        let (_, _, _, cached) = try BoardTestSupport.context()
        try cached.restoreCached(fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json"))
        try await host(BoardHarness(store: cached), dark: true); try await capture("cached-dark-large")
        transport.scripted = [try BoardTestSupport.report()]
        let retained = EntityKey(projectId: BoardTestSupport.alpha, id: "t47")
        let (_, _, _, absentStore) = try BoardTestSupport.context()
        try await host(NavigationStack { BoardWorkspaceView(store: absentStore, key: retained, client: client, reportExpanded: true) { _ in } }, dark: true)
        try await scroll(400)
        for _ in 0..<20 where title() != "Retained fixture report" { try await Task.sleep(for: .milliseconds(50)) }
        XCTAssertEqual(title(), "Retained fixture report")
        try await capture("retained-report-dark-large")
    }

    func testCaptureWorkspaceListInBothAppearancesAndTheLargestText() async throws {
        let (fixtures, _, client, store) = try BoardTestSupport.context()
        try await store.refresh()
        try store.restoreCached(BoardTestSupport.timedSnapshot(fixtures))
        let catalog = BoardCatalog(snapshot: try XCTUnwrap(store.snapshot))
        XCTAssertEqual(catalog.workspaceList().prefix(3).map(\.name), ["t42", "t42", "t45"])
        XCTAssertEqual(catalog.workspaceList().suffix(2).map(\.name), ["t46", "t49"])
        for (dark, size, name) in [(false, DynamicTypeSize.large, "light"), (true, .large, "dark"),
                                   (true, .accessibility5, "dark-largest"), (false, .accessibility5, "light-largest")] {
            try await host(BoardView(store: store, macName: "Fixture Mac", client: client, sampleData: true),
                           dark: dark, typeSize: size)
            XCTAssertEqual(title(), "Workspaces")
            try await capture("workspaces-\(name)")
            if size == .large {
                try await scrollToEnd()
                try await capture("workspaces-\(name)-end")
            }
            try await host(BoardView(store: store, macName: "Fixture Mac", client: client, sampleData: true,
                                     initialPath: [.inbox]), dark: dark, typeSize: size)
            XCTAssertEqual(title(), "Needs you")
            XCTAssertEqual(navigation(window?.rootViewController)?.navigationBar.backItem?.title, "Workspaces")
            try await capture("inbox-\(name)")
            if size == .large {
                try await host(BoardView(store: store, macName: "Fixture Mac", client: client, sampleData: true,
                                         filter: BoardTestSupport.home), dark: dark, typeSize: size)
                try await capture("workspaces-home-\(name)")
                try await host(BoardView(store: store, macName: "Fixture Mac", client: client, sampleData: true,
                                         search: "fixture beta"), dark: dark, typeSize: size)
                try await capture("workspaces-search-\(name)")
                try await host(NavigationStack { BoardUnpairedView(pair: {}) }, dark: dark, typeSize: size)
                try await capture("unpaired-\(name)")
            }
        }
    }

    func testCaptureTerminalHeaderWithIdentityNameAndStatus() async throws {
        let rig = try await DecisionTestRig()
        let owner = try rig.task("t42").key
        rig.transport.agentIdentities = [owner: "claude", try rig.task("t43").key: "codex"]
        for (dark, size, name) in [(false, DynamicTypeSize.large, "light"), (true, .large, "dark"), (true, .accessibility5, "dark-largest")] {
            try await host(NavigationStack {
                BoardWorkspaceTerminalView(store: rig.session.store, client: rig.session.client, workspace: owner)
            }, dark: dark, typeSize: size)
            XCTAssertEqual(title(), "t42", "The terminal's title is the workspace name")
            try await capture("terminal-header-\(name)")
        }
    }
}
