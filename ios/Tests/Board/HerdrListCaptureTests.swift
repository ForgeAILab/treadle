import SwiftUI
import UIKit
import XCTest
@testable import Treadle

@MainActor final class HerdrListCaptureTests: XCTestCase {
    private var window: UIWindow?
    private var previousWindow: UIWindow?

    override func tearDown() {
        window?.isHidden = true; window?.rootViewController = nil; window?.windowScene = nil; window = nil
        previousWindow?.makeKeyAndVisible(); previousWindow = nil
        super.tearDown()
    }

    private func snapshot() throws -> RemoteSnapshot {
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(BoardTestSupport.timedSnapshot(MobileFixtures()))) as? [String: Any])
        json["tasks"] = (json["tasks"] as! [[String: Any]]).map { original in
            var task = original
            let id = task["id"] as? String
            if task["project_id"] as? String == BoardTestSupport.alpha {
                let titles = ["t42": ("auth-refresh", "Keep users signed in"), "t44": ("mobile-design", "Phone layout plan"),
                              "t47": ("resident-memory", "Cap the index memory footprint"), "t46": ("oauth-scopes", ""),
                              "root": ("Default", "Investigate auth refresh")]
                if let (name, title) = id.flatMap({ titles[$0] }) {
                    task["label"] = name; task["chat_title"] = title.isEmpty ? NSNull() : title as Any
                }
            } else if id == "t42" {
                task["label"] = "ios-check-stale-simulators"; task["chat_title"] = "Find leaked simulators"
            }
            return task
        }
        var terminals = json["terminals"] as! [[String: Any]]
        let owner = terminals.first { $0["project_id"] as? String == BoardTestSupport.alpha && $0["id"] as? String == "t42" }!
        for (id, title, kind, workspace, status) in [("auth-shell", "Shell", "shell", "t42", "idle"),
                                                  ("auth-run", "npm run auth:dev", "run", "root", "running")] {
            var terminal = owner
            terminal["id"] = id; terminal["title"] = title; terminal["kind"] = kind
            terminal["workspace_id"] = workspace; terminal["status"] = status
            terminals.append(terminal)
        }
        json["terminals"] = terminals
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testCaptureHerdrListAndSearchInBothAppearancesAndLargestText() async throws {
        let (_, transport, client, store) = try BoardTestSupport.context()
        try await store.refresh()
        let snapshot = try snapshot()
        try store.restoreCached(snapshot)
        let catalog = BoardCatalog(snapshot: snapshot)
        let results = catalog.searchResults(query: "auth")
        XCTAssertEqual(results.workspaces.map(\.name), ["auth-refresh", "Default", "oauth-scopes"])
        XCTAssertEqual(Set(results.terminals.map { $0.terminal.id }), ["t43", "auth-shell", "auth-run"])
        XCTAssertEqual(catalog.terminalPresentation(results.terminals[0].terminal, in: results.terminals[0].workspace.key, cli: "claude").mark.icon, .claude)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        previousWindow = scene.windows.first { $0.isKeyWindow }
        for (dark, size, name) in [(false, DynamicTypeSize.large, "light"), (true, .large, "dark"),
                                   (false, .accessibility5, "light-largest"), (true, .accessibility5, "dark-largest")] {
            for query in ["", "auth"] {
                transport.scripted = query.isEmpty ? [] : [try BoardTestSupport.reply(["id": "t43", "agent": "claude"])]
                window?.isHidden = true; window?.rootViewController = nil; window?.windowScene = nil
                let next = UIWindow(windowScene: scene)
                next.frame = scene.coordinateSpace.bounds
                next.overrideUserInterfaceStyle = dark ? .dark : .light
                next.rootViewController = UIHostingController(rootView:
                    BoardView(store: store, macName: "Fixture Mac", client: client, sampleData: true, search: query)
                        .environment(\.dynamicTypeSize, size).preferredColorScheme(dark ? .dark : .light))
                next.makeKeyAndVisible(); window = next
                try await Task.sleep(for: .milliseconds(800))
                let image = UIGraphicsImageRenderer(bounds: next.bounds).image { _ in next.drawHierarchy(in: next.bounds, afterScreenUpdates: true) }
                let attachment = XCTAttachment(image: image)
                attachment.name = "herdr-\(query.isEmpty ? "workspaces" : "search")-\(name)"
                attachment.lifetime = .keepAlways; add(attachment)
            }
        }
    }
}
