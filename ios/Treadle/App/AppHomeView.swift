import SwiftUI

enum AppTab: String, CaseIterable, Hashable {
    case workspaces, merge
    var title: String { self == .workspaces ? "Workspaces" : "Merge" }
    var icon: MacIcon { self == .workspaces ? .list : .gitMerge }
}

struct AppHomeView: View {
    @Bindable var model: ConnectionModel
    @State private var settings = false
    @State private var tab = AppTab.workspaces

    var body: some View {
        Group {
            if let mac = model.selected, let store = model.store,
               let client = model.client, let decisions = model.decisions {
                TabView(selection: $tab) {
                    BoardView(store: store, macName: mac.name, client: client, sampleData: model.fixtureMode,
                              decisions: decisions, alerts: model.alerts, showSettings: { settings = true })
                        .tabItem { Label(AppTab.workspaces.title, image: AppTab.workspaces.icon.asset) }
                        .tag(AppTab.workspaces)
                    VStack(spacing: 0) {
                        macHeader(mac: mac, store: store)
                        MergeView(session: decisions, macName: mac.name, sampleData: model.fixtureMode)
                    }
                    .tabItem { Label(AppTab.merge.title, image: AppTab.merge.icon.asset) }
                    .tag(AppTab.merge)
                }
                .id(mac.machineId)
                .onChange(of: store.connection) { _, connection in model.connectionChanged(connection) }
            } else { ConnectionView(model: model) }
        }
        .sheet(isPresented: $settings) { ConnectionView(model: model, canDismiss: true) }
        .fullScreenCover(item: $model.destination) { destination in
            if let session = model.decisions {
                NavigationStack {
                    AttentionDestination(target: destination.target, session: session,
                                         alerts: model.alerts)
                }
                .fullScreenCover(item: $model.terminal, onDismiss: { model.closeTerminal() }) { terminal in
                    NavigationStack { terminalDestination(terminal) }
                }
            }
        }
        .fullScreenCover(item: Binding(get: { model.destination == nil ? model.terminal : nil },
                                      set: { if $0 == nil { model.closeTerminal() } }),
                         onDismiss: { model.closeTerminal() }) { terminal in
            NavigationStack { terminalDestination(terminal) }
        }
        .alert("Connection", isPresented: Binding(get: { model.error != nil }, set: { if !$0 { model.error = nil } })) {
            Button("OK") { model.error = nil }
        } message: { Text(model.error ?? "") }
    }
    @ViewBuilder private func terminalDestination(_ terminal: AppTerminal) -> some View {
        if let store = model.store, let client = model.client {
            let descriptor = terminal.session.terminal
            BoardWorkspaceTerminalView(store: store, client: client,
                workspace: EntityKey(projectId: descriptor.projectId, id: descriptor.workspaceId),
                session: terminal.session, decisions: model.decisions, alerts: model.alerts)
        }
    }
    private func macHeader(mac: PairedMac, store: SnapshotStore) -> some View {
        VStack(spacing: 0) {
            Button { settings = true } label: {
                HStack(spacing: 8) {
                    ConnectionHeader(name: mac.name, state: store.connection,
                                     capturedAt: store.snapshot?.capturedAt)
                    Spacer(minLength: 0)
                    MacIconView(.settings)
                }
                .padding(.horizontal, 16).frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Mac connection and pairing")
            .accessibilityIdentifier("mac-settings")
            Menu {
                Button("All projects") { store.start(scope: .all) }
                ForEach(store.snapshot.map { BoardCatalog(snapshot: $0).projects } ?? [], id: \.projectId) { project in
                    Button(project.name) { tab = .workspaces; store.start(scope: .projects([project.projectId])) }
                }
            } label: {
                MacLabel(scopeName(store), .folder)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .padding(.horizontal, 16).contentShape(Rectangle())
            }
            .accessibilityLabel("Project scope: \(scopeName(store))")
            Divider()
        }
        .background(Color(uiColor: .systemBackground))
    }
    private func scopeName(_ store: SnapshotStore) -> String {
        if store.scope == .all { return "All projects" }
        return store.snapshot.map { BoardCatalog(snapshot: $0).projects.map(\.name).joined(separator: ", ") }.flatMap { $0.isEmpty ? nil : $0 } ?? "Selected projects"
    }
}

private struct AttentionDestination: View {
    let target: NavigationTarget
    let session: DecisionSession
    let alerts: ForegroundAlerts
    @Environment(\.dismiss) private var dismiss
    @ViewBuilder var body: some View {
        if let snapshot = session.store.snapshot {
            let catalog = BoardCatalog(snapshot: snapshot)
            let workspace = catalog.workspace(for: target)
            if catalog.task(workspace) != nil {
                BoardWorkspaceStatusView(store: session.store, key: workspace, client: session.client,
                                         decisions: session, alerts: alerts, showsClose: true)
            } else { unavailable }
        } else { unavailable }
    }
    private var unavailable: some View {
        ContentUnavailableView {
            MacLabel("Workspace unavailable", .terminal)
        } description: {
            Text("This work is no longer in the current snapshot.")
        } actions: {
            Button("Back") { dismiss() }
        }
    }
}
