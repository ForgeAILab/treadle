import SwiftUI
import UIKit
import XCTest
@testable import Treadle

@MainActor final class StatusMarkTests: XCTestCase {
    func testStatusMarksMatchMacTable() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let design = try String(contentsOf: root.appendingPathComponent("app/DESIGN.md"), encoding: .utf8)
        let table = try XCTUnwrap(design.components(separatedBy: "<!-- status-marks:start -->").last?
            .components(separatedBy: "<!-- status-marks:end -->").first)
        var rules = 0
        for line in table.split(separator: "\n") where line.hasPrefix("| ") {
            let fields = line.split(separator: "|").map { $0.trimmingCharacters(in: .whitespaces) }
            guard fields.count == 7 else { continue }
            guard let context = StatusMark.Context(rawValue: fields[0]) else { continue }
            rules += 1
            let icon = fields[2] == "CLI logo" ? MacIcon.openai : try XCTUnwrap(MacIcon.allCases.first {
                $0.rawValue.replacingOccurrences(of: "-", with: "").lowercased() == fields[2].lowercased()
            })
            let ink = fields[3] == "CLI colour" || fields[3] == "row ink" ? StatusMark.ColourRole.row
                : try XCTUnwrap(StatusMark.ColourRole(rawValue: fields[3].lowercased()))
            let dot = fields[4] == "none" ? nil : StatusMark.ColourRole(rawValue: fields[4].lowercased())
            let trailing = fields[5] == "none" ? nil : fields[5] == "Clock (MUTED)" ? "clock" : fields[5]
            for key in fields[1].components(separatedBy: ", ") {
                let mark = StatusMark(key: key, context: context, cli: "codex")
                let label = "\(fields[0])/\(key)"
                XCTAssertEqual(mark.icon, icon, label)
                XCTAssertEqual(mark.colourRole, ink, label)
                XCTAssertEqual(mark.dot, dot, label)
                XCTAssertEqual(mark.trailing, trailing, label)
                for scheme in [ColorScheme.light, .dark] {
                    XCTAssertNotNil(try render(mark, scheme: scheme))
                }
            }
        }
        XCTAssertEqual(rules, 34, "Cover every matching Mac row, not Specs-only or desktop-only rows")
    }

    func testContractFixturesAndUnknownStatesStayNeutral() throws {
        let fixtures = try MobileFixtures()
        let files = try XCTUnwrap(FileManager.default.enumerator(at: fixtures.root, includingPropertiesForKeys: nil))
        var count = 0
        func walk(_ value: Any) throws {
            if let object = value as? [String: Any] {
                if let key = object["key"] as? String, object["detail"] != nil, object["colour"] != nil {
                    let status = try Wire.decode(WorkspaceStatus.self, from: JSONSerialization.data(withJSONObject: object))
                    let mark = StatusMark(status: status)
                    XCTAssertNotNil(UIImage(named: mark.icon.asset), key)
                    count += 1
                    for agent in status.agents where agent.status != nil {
                        let own = try XCTUnwrap(agent.status)
                        for scheme in [ColorScheme.light, .dark] {
                            XCTAssertEqual(try render(StatusLabel(status: status, context: .agent, agent: agent.task), scheme: scheme),
                                           try render(StatusLabel(status: own, context: .agent), scheme: scheme))
                        }
                    }
                }
                for child in object.values { try walk(child) }
            } else if let array = value as? [Any] { for child in array { try walk(child) } }
        }
        for case let file as URL in files where file.pathExtension == "json" {
            try walk(JSONSerialization.jsonObject(with: Data(contentsOf: file)))
        }
        XCTAssertGreaterThan(count, 12)
        for context in StatusMark.Context.allCases {
            let unknown = StatusMark(key: "future_status", colour: "green", context: context)
            XCTAssertNil(unknown.dot); XCTAssertNil(unknown.trailing)
        }
        XCTAssertEqual(StatusMark(key: "working", colour: "red").dot, .green,
                       "The Mac row table defines badge ink, independently of the status text colour")
    }

    func testWaitingChecksMergeAndVerifiedNeeds() throws {
        let snapshot = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        for task in snapshot.tasks {
            let mark = StatusMark(task: task)
            if task.id == "root" { XCTAssertEqual(mark.icon, .house) }
            if task.workspaceStatus.checkSlotWait == true {
                let check = RemoteTask.Check(state: "passed", command: "fixture-check", logAvailable: true)
                XCTAssertEqual(StatusMark(check: check, workspaceStatus: task.workspaceStatus).dot, .muted)
                XCTAssertEqual(StatusMark(status: task.workspaceStatus).trailing, "clock")
            }
        }
        for need in snapshot.needs {
            XCTAssertEqual(StatusMark(need: need).dot, .amber)
            XCTAssertEqual(StatusMark(need: need).trailing, "◐")
        }
        XCTAssertEqual(StatusMark(key: "ready").dot, .muted)
        XCTAssertEqual(StatusMark(key: "merge_queued").dot, .muted)
        XCTAssertEqual(StatusMark(key: "merging").dot, .green)
        XCTAssertTrue(StatusMark(key: "merged").mergedCheck)
        XCTAssertNil(StatusMark(key: "settled_merged").dot)
        XCTAssertEqual(StatusMark(key: "settled_merged").icon, .gitMerge)
        XCTAssertEqual(StatusMark(key: "conflicts").trailing, "!")
    }

    func testBadgeRingUsesTheOwningRowSurface() throws {
        let mark = StatusMark(key: "working")
        for scheme in [ColorScheme.light, .dark] {
            XCTAssertNotEqual(try render(mark.leading.environment(\.statusMarkSurface, .red), scheme: scheme),
                              try render(mark.leading.environment(\.statusMarkSurface, .blue), scheme: scheme))
        }
    }

    private struct RecoveryCases: Decodable {
        let cases: [Case]
        struct Case: Decodable {
            let name: String
            let workspaceStatus: WorkspaceStatus
            let needsYou: Bool
        }
    }

    func testRecoveryFixturesKeepMarksSeparateFromHumanNeeds() throws {
        let fixtures = try MobileFixtures()
        let cases = try fixtures.decode(RecoveryCases.self, "status/recovery.json").cases
        XCTAssertEqual(Set(cases.map(\.name)), ["agent_error", "retrying"])
        for entry in cases {
            let snapshot = try recoverySnapshot(fixtures, status: entry.workspaceStatus)
            let catalog = BoardCatalog(snapshot: snapshot)
            for task in snapshot.tasks {
                XCTAssertEqual(catalog.summary(for: task).needsYou, entry.needsYou, entry.name)
                XCTAssertEqual(catalog.agentPresentation(task, in: task.key).needsYou, entry.needsYou, entry.name)
            }
            XCTAssertEqual(catalog.workspaces(in: BoardTestSupport.alpha).filter { catalog.summary(for: $0).needsYou }.count,
                           entry.needsYou ? 2 : 0, entry.name)
            for context in [StatusMark.Context.defaultWorkspace, .task, .agent] {
                for cli in ["codex", "claude", "smith"] {
                    let mark = StatusMark(status: entry.workspaceStatus, context: context, cli: cli)
                    let ink: StatusMark.ColourRole = context != .agent && entry.name == "retrying" ? .muted : .amber
                    XCTAssertEqual(mark.dot, ink)
                    XCTAssertEqual(mark.trailing, "◐")
                    if context == .agent {
                        XCTAssertEqual(mark.colourRole, StatusMark(key: "working", context: .agent, cli: cli).colourRole)
                    } else { XCTAssertEqual(mark.colourRole, ink) }
                    for scheme in [ColorScheme.light, .dark] {
                        XCTAssertEqual(try render(mark.trailingMark, scheme: scheme),
                                       try render(Text("◐").font(.caption).foregroundStyle(ink.ink), scheme: scheme))
                    }
                }
            }
        }
    }

    func testCaptureRecoveryRows() async throws {
        let rig = try await DecisionTestRig()
        let cases = try rig.fixtures.decode(RecoveryCases.self, "status/recovery.json").cases
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let previous = scene.windows.first { $0.isKeyWindow }
        let window = UIWindow(windowScene: scene)
        defer {
            window.isHidden = true; window.rootViewController = nil; window.windowScene = nil
            previous?.makeKeyAndVisible()
        }
        for entry in cases {
            let snapshot = try recoverySnapshot(rig.fixtures, status: entry.workspaceStatus)
            let catalog = BoardCatalog(snapshot: snapshot)
            let root = try XCTUnwrap(snapshot.tasks.first { $0.id == "root" })
            let workspace = try XCTUnwrap(snapshot.tasks.first { $0.id == "t42" })
            let rows = catalog.workspaceList()
            let rootRow = try XCTUnwrap(rows.first { $0.task.id == "root" })
            let workspaceRow = try XCTUnwrap(rows.first { $0.task.id == "t42" })
            rig.transport.agentIdentities = [root.key: "claude", workspace.key: "codex"]
            for dark in [false, true] {
                let content = NavigationStack {
                    List {
                        Text("Sample data · \(entry.name)").font(.caption)
                        Section("Default workspace") {
                            BoardWorkspaceRow(item: rootRow, summary: catalog.summary(for: root), action: {})
                        }
                        Section("Workspace / branch") {
                            BoardWorkspaceRow(item: workspaceRow, summary: catalog.summary(for: workspace), action: {})
                        }
                        Section("Agent / Reviewer agent") {
                            BoardAgentRow(agent: workspace, presentation: catalog.agentPresentation(workspace, in: workspace.key),
                                          client: rig.session.client, action: {})
                            BoardAgentRow(agent: root, presentation: catalog.agentPresentation(root, in: root.key),
                                          client: rig.session.client, action: {})
                        }
                    }.listStyle(.plain).font(.subheadline)
                        .navigationTitle("Recovery marks").navigationBarTitleDisplayMode(.inline)
                }
                window.overrideUserInterfaceStyle = dark ? .dark : .light
                window.rootViewController = UIHostingController(rootView: content
                    .environment(\.dynamicTypeSize, .large).preferredColorScheme(dark ? .dark : .light))
                window.makeKeyAndVisible()
                try await Task.sleep(for: .milliseconds(700))
                window.layoutIfNeeded()
                let attachment = XCTAttachment(image: UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                })
                attachment.name = "recovery-\(entry.name)-\(dark ? "dark" : "light")"
                attachment.lifetime = .keepAlways; add(attachment)
            }
        }
    }

    private func recoverySnapshot(_ fixtures: MobileFixtures, status: WorkspaceStatus) throws -> RemoteSnapshot {
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: fixtures.data("snapshots/all-open.json")) as? [String: Any])
        let tasks = try XCTUnwrap(json["tasks"] as? [[String: Any]])
        json["tasks"] = try tasks.filter {
            $0["project_id"] as? String == BoardTestSupport.alpha && ["root", "t42"].contains($0["id"] as? String ?? "")
        }.map { task in
            var task = task
            let id = try XCTUnwrap(task["id"] as? String)
            var own = try XCTUnwrap(JSONSerialization.jsonObject(with: Wire.encode(status)) as? [String: Any])
            own["agents"] = []; own["source_task"] = id
            var workspace = own
            workspace["agents"] = [["task": id, "who": "codex", "now": status.name,
                                     "needs": own["needs"] ?? NSNull(), "colour": status.colour, "status": own]]
            task["workspace_status"] = workspace
            return task
        }
        json["needs"] = []; json["terminals"] = []
        json["projects"] = try XCTUnwrap(json["projects"] as? [[String: Any]]).filter { $0["project_id"] as? String == BoardTestSupport.alpha }
        return try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testAgentIdentityUsesQualifiedDetailReadAndNeverGuessesFromProfile() async throws {
        let (_, transport, client, _) = try BoardTestSupport.context()
        let key = EntityKey(projectId: BoardTestSupport.alpha, id: "t42")
        transport.scripted = [try BoardTestSupport.reply(["id": "t42", "agent": "claude", "profile": "my-custom-profile"])]
        let cli = try await AgentRowMark.identity(key: key, client: client)
        XCTAssertEqual(MacIcon.agent(cli), .claude)
        XCTAssertEqual(transport.requests.last?.value(forHTTPHeaderField: "X-Treadle-Project"), key.projectId)
        XCTAssertEqual(transport.requests.last?.url?.path, "/api/tasks/t42")
        XCTAssertEqual(MacIcon.agent("codex-ios"), .terminal)
        XCTAssertEqual(MacIcon.agent(nil), .terminal)
        transport.scripted = [try BoardTestSupport.reply(["id": "other", "agent": "codex"])]
        do { _ = try await AgentRowMark.identity(key: key, client: client); XCTFail("Reject a mismatched identity") }
        catch { XCTAssertEqual(error as? CoreError, .invalidIdentity) }
        for (cli, icon) in [("codex", MacIcon.openai), ("claude", .claude), ("pi", .pi), ("grok", .grok), ("smith", .hammer)] {
            XCTAssertEqual(StatusMark(key: "working", context: .agent, cli: cli).icon, icon)
            XCTAssertEqual(StatusMark(key: "waiting", context: .agent, cli: cli).trailing, "◐")
        }
    }

    private func render<V: View>(_ view: V, scheme: ColorScheme) throws -> Data {
        let renderer = ImageRenderer(content: ZStack { Color.clear; view }.frame(width: 80, height: 64)
            .environment(\.colorScheme, scheme))
        return try XCTUnwrap(renderer.uiImage?.pngData())
    }
}
