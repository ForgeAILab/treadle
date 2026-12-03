import SwiftUI
import XCTest
@testable import Treadle

@MainActor final class CompactScreenTests: XCTestCase {
    func testCaptureCompactScreens() async throws {
        let rig = try await DecisionTestRig()
        let workspace = try rig.task("t42").key
        rig.transport.agentIdentities = [workspace: "codex", try rig.task("t43").key: "claude"]
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let previous = scene.windows.first { $0.isKeyWindow }
        let window = UIWindow(windowScene: scene)
        defer {
            window.isHidden = true; window.rootViewController = nil; window.windowScene = nil
            previous?.makeKeyAndVisible()
        }
        let documents = try XCTUnwrap(FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first)
        for dark in [false, true] {
            for screen in ["board", "needs", "merge", "workspace", "icons"] {
                let content = Group {
                    switch screen {
                    case "board":
                        BoardView(store: rig.session.store, sampleData: true,
                                  filter: BoardTestSupport.alpha, decisions: rig.session)
                    case "needs":
                        NavigationStack {
                            BoardInboxView(store: rig.session.store, macName: "Fixture Mac", sampleData: true) { _ in }
                        }
                    case "merge": MergeView(session: rig.session, macName: "Fixture Mac", sampleData: true)
                    case "icons":
                        NavigationStack {
                            List {
                                Text("Sample data").font(.caption)
                                ForEach(["codex", "claude", "grok", "pi", "smith"], id: \.self) { cli in
                                    HStack(spacing: 8) {
                                        StatusMark(key: "working", context: .agent, cli: cli).leading
                                        Text("\(cli) · Working")
                                    }.frame(minHeight: 44)
                                        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
                                }
                                ForEach(["ready", "working", "waiting", "blocked", "check_waiting", "merged", "settled_merged"], id: \.self) { key in
                                    HStack(spacing: 8) {
                                        StatusMark(key: key).leading
                                        Text(key)
                                        Spacer()
                                        StatusMark(key: key).trailingMark
                                    }.frame(minHeight: 44)
                                        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
                                }
                            }
                            .font(.subheadline).listStyle(.plain)
                            .navigationTitle("Mac marks").navigationBarTitleDisplayMode(.inline)
                        }
                    default:
                        NavigationStack {
                            BoardWorkspaceStatusView(store: rig.session.store, key: workspace,
                                                     client: rig.session.client, decisions: rig.session)
                        }
                    }
                }
                let name = "\(screen)-\(dark ? "dark" : "light")"
                window.overrideUserInterfaceStyle = dark ? .dark : .light
                window.rootViewController = UIHostingController(rootView: content
                    .environment(\.dynamicTypeSize, .large).preferredColorScheme(dark ? .dark : .light))
                window.makeKeyAndVisible()
                try await Task.sleep(for: .milliseconds(700))
                window.layoutIfNeeded()
                let attachment = XCTAttachment(image: UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                })
                attachment.name = name; attachment.lifetime = .keepAlways; add(attachment)
                if FileManager.default.fileExists(atPath: documents.appendingPathComponent("compact-capture-enabled").path) {
                    try Data(name.utf8).write(to: documents.appendingPathComponent("compact-capture-ready"), options: .atomic)
                    var captured = false
                    for _ in 0..<150 {
                        if (try? String(contentsOf: documents.appendingPathComponent("compact-capture-done"), encoding: .utf8)) == name {
                            captured = true; break
                        }
                        try await Task.sleep(for: .milliseconds(100))
                    }
                    XCTAssertTrue(captured, "Capture \(name) before changing screens")
                }
            }
        }
    }
}
