import SwiftUI
import UIKit

struct BoardView: View {
    let store: SnapshotStore
    var macName = "Mac"
    var client: RemoteClient? = nil
    var sampleData = false
    var decisions: DecisionSession? = nil
    var alerts: ForegroundAlerts? = nil
    var showSettings: (() -> Void)? = nil
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @State private var navigation: BoardNavigation
    @State private var filter: String?
    @State private var search: String
    @State private var refreshError: String?
    @State private var attention = BoardAttention()

    init(store: SnapshotStore, macName: String = "Mac", client: RemoteClient? = nil, sampleData: Bool = false,
         initialPath: [BoardRoute] = [], filter: String? = nil, search: String = "", decisions: DecisionSession? = nil,
         alerts: ForegroundAlerts? = nil, showSettings: (() -> Void)? = nil, navigation: BoardNavigation? = nil) {
        self.store = store; self.macName = macName; self.client = client; self.sampleData = sampleData
        self.decisions = decisions; self.alerts = alerts; self.showSettings = showSettings
        _filter = State(initialValue: filter); _search = State(initialValue: search)
        _navigation = State(initialValue: navigation ?? BoardNavigation(initialPath: initialPath,
            catalog: store.snapshot.map(BoardCatalog.init)))
    }

    private var catalog: BoardCatalog? { store.snapshot.map(BoardCatalog.init) }
    /// The picked project while it is still open; otherwise every project.
    private var activeFilter: String? {
        guard let filter, catalog?.listProjects.contains(where: { $0.projectId == filter }) == true else { return nil }
        return filter
    }

    var body: some View {
        HStack(spacing: 0) {
            workspaceStack.frame(width: navigation.split ? 380 : nil)
            if navigation.split {
                Divider()
                NavigationStack {
                    if let selection = navigation.terminalSelection {
                        terminalView(selection)
                    } else if let key = navigation.statusSelection {
                        statusView(key)
                    } else { BoardSplitPlaceholder() }
                }
                .id(navigation.selectedWorkspace)
            }
        }
        .onAppear {
            navigation.setSizeClass(horizontalSizeClass)
            attention.attach(to: store)
            if store.scope != .all { store.start(scope: .all) }
        }
        .onChange(of: horizontalSizeClass) { _, size in navigation.setSizeClass(size) }
        .onDisappear { if navigation.split || navigation.terminalSelection == nil { navigation.terminalLifetime.pause() } }
        .fullScreenCover(item: Binding(get: { navigation.split ? nil : navigation.terminalSelection }, set: {
            if $0 == nil && !navigation.split { navigation.closeTerminal() }
        })) { selection in
            NavigationStack { terminalView(selection) }
        }
    }

    private var workspaceStack: some View {
        NavigationStack(path: Binding(get: { navigation.path }, set: {
            navigation.path = $0; navigation.pathChanged()
        })) {
            workspaces
                .navigationDestination(for: BoardRoute.self) { route in
                    switch route {
                    case .workspace(let key):
                        statusView(key)
                    case .inbox:
                        BoardInboxView(store: store, macName: macName, sampleData: sampleData,
                            selectedWorkspace: navigation.split ? navigation.selectedWorkspace : nil) { navigation.openStatus($0) }
                    case .agent, .terminal: EmptyView()
                    }
                }
        }
    }

    private func terminalView(_ selection: BoardWorkspaceSelection) -> some View {
        BoardWorkspaceTerminalView(store: store, client: client, workspace: selection.workspace, selected: selection.terminal,
            decisions: decisions, alerts: alerts, lifetime: navigation.terminalLifetime,
            showsBack: !navigation.split, selectionChanged: { navigation.openTerminal(workspace: selection.workspace, terminal: $0) })
    }

    private func statusView(_ key: EntityKey) -> some View {
        BoardWorkspaceStatusView(store: store, key: key, client: client, decisions: decisions, alerts: alerts,
            openTerminal: { navigation.openTerminal(workspace: key, terminal: $0) })
    }

    private var workspaces: some View {
        TimelineView(.everyMinute) { timeline in
            List {
                switch BoardContentState(snapshot: store.snapshot, connection: store.connection) {
                case .loading: LoadStateView(state: .loading("Loading workspaces…"))
                case .empty:
                    if search.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        LoadStateView(state: .empty("No open projects"))
                    } else { ContentUnavailableView.search(text: search) }
                case .unavailable(let message):
                    if case .pairingRequired = store.connection { BoardUnpairedView(pair: showSettings) }
                    else { LoadStateView(state: .error(message), retry: retry) }
                case .content:
                    if let catalog {
                        if search.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            if catalog.workspaceList(project: activeFilter).isEmpty {
                                LoadStateView(state: .empty("No unsettled workspaces"))
                            }
                            ForEach(catalog.workspaceSections(project: activeFilter)) { section in
                                if let title = section.title {
                                    Section {
                                        workspaceRows(section.items, catalog: catalog, now: timeline.date)
                                    } header: { sectionHeader(title) }
                                } else {
                                    workspaceRows(section.items, catalog: catalog, now: timeline.date)
                                }
                            }
                        } else {
                            let results = catalog.searchResults(project: activeFilter, query: search)
                            if results.isEmpty { ContentUnavailableView.search(text: search) }
                            if !results.workspaces.isEmpty {
                                Section {
                                    workspaceRows(results.workspaces, catalog: catalog, now: timeline.date)
                                } header: { sectionHeader("Workspaces") }
                            }
                            if !results.terminals.isEmpty {
                                Section {
                                    ForEach(results.terminals) { item in
                                        BoardTerminalSearchRow(item: item, catalog: catalog, client: client) {
                                            attention.opened(item.workspace.key, catalog: catalog)
                                            navigation.openTerminal(workspace: item.workspace.key, terminal: item.terminal.key)
                                        }
                                        .listRowBackground(BoardSelectionBackground(selected: navigation.split && navigation.terminalSelection?.terminal == item.terminal.key))
                                        .accessibilityAddTraits(navigation.split && navigation.terminalSelection?.terminal == item.terminal.key ? .isSelected : [])
                                    }
                                } header: { sectionHeader("Terminals") }
                            }
                        }
                    }
                }
                if let refreshError { LoadStateView(state: .error(refreshError), retry: retry) }
            }
            .listStyle(.plain).environment(\.defaultMinListRowHeight, 44)
        }
        .navigationTitle("Workspaces").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if let showSettings {
                ToolbarItem(placement: .topBarLeading) {
                    Button(action: showSettings) { BarIcon(.settings).frame(minWidth: 44, minHeight: 44) }
                        .accessibilityLabel("Mac connection")
                        .accessibilityIdentifier("board-mac-settings")
                }
            }
            ToolbarItem(placement: .principal) { titleMenu }
            ToolbarItem(placement: .topBarTrailing) { inboxButton }
        }
        .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search workspaces and terminals")
        .refreshable {
            do { try await BoardConnection.refresh(store); refreshError = nil }
            catch { refreshError = error.localizedDescription }
        }
    }

    private func sectionHeader(_ title: String) -> some View {
        Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(TreadleTheme.secondaryInk)
            .textCase(nil)
    }

    private func workspaceRows(_ items: [BoardWorkspaceItem], catalog: BoardCatalog, now: Date) -> some View {
        ForEach(items) { item in
            BoardWorkspaceRow(item: item,
                summary: catalog.summary(for: item.task, attention: attention.events, unseenEventIds: attention.unseenEventIds),
                now: now) { open(item, catalog: catalog) }
            .contextMenu {
                Button { navigation.openStatus(item.key) } label: { Label("Workspace details", image: MacIcon.info.asset) }
                Button { UIPasteboard.general.string = item.task.branch } label: { Label("Copy branch", image: MacIcon.copy.asset) }
                    .disabled(item.task.branch == nil)
            }
            .listRowBackground(BoardSelectionBackground(selected: navigation.split && navigation.selectedWorkspace == item.key))
            .accessibilityAddTraits(navigation.split && navigation.selectedWorkspace == item.key ? .isSelected : [])
        }
    }

    private var title: String { activeFilter.flatMap { catalog?.projectName($0) } ?? "All projects" }
    private var connectionLine: String {
        (sampleData ? "Sample data · " : "") + ConnectionHeader.line(store.connection, name: macName)
    }

    private var titleMenu: some View {
        Menu {
            Button { filter = nil } label: { choice("All projects", selected: activeFilter == nil) }
                .accessibilityIdentifier("board-switch-all")
            ForEach(catalog?.listProjects ?? [], id: \.projectId) { project in
                Button { filter = project.projectId } label: {
                    choice(catalog?.projectName(project.projectId) ?? project.name, selected: activeFilter == project.projectId)
                }
                .accessibilityIdentifier("board-switch-\(project.projectId)")
            }
        } label: {
            VStack(spacing: 1) {
                HStack(spacing: 4) {
                    Text(title).font(.body.weight(.semibold)).lineLimit(1)
                    MacIconView(.chevronDown)
                }
                Text(connectionLine).font(.caption).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
            }
            .foregroundStyle(Color.primary).frame(minHeight: 44)
        }
        .accessibilityLabel("Project filter: \(title)")
        .accessibilityValue(connectionLine)
        .accessibilityIdentifier("board-project-switcher")
    }

    @ViewBuilder private func choice(_ name: String, selected: Bool) -> some View {
        if selected { Label(name, image: MacIcon.check.asset) } else { Text(name) }
    }

    private var inboxButton: some View {
        let count = store.snapshot?.needs.count ?? 0
        return Button { navigation.path.append(.inbox) } label: {
            BarIcon(.inbox)
                .overlay(alignment: .topTrailing) {
                    if count > 0 {
                        Text("\(count)").font(.caption2.weight(.semibold)).monospacedDigit().foregroundStyle(.white)
                            .padding(.horizontal, 5).frame(minWidth: 18, minHeight: 18)
                            .background(Capsule().fill(Color.red))
                            .fixedSize().offset(x: 9, y: -8)
                    }
                }
                .frame(minWidth: 44, minHeight: 44)
        }
        .accessibilityLabel("Needs you")
        .accessibilityValue(count > 0 ? "\(count)" : "None")
        .accessibilityIdentifier("board-inbox")
    }

    private func open(_ item: BoardWorkspaceItem, catalog: BoardCatalog) {
        attention.opened(item.key, catalog: catalog)
        if let terminal = catalog.mainTerminal(in: item.key) {
            navigation.openTerminal(workspace: item.key, terminal: terminal.key)
        } else { navigation.openStatus(item.key) }
    }

    private func retry() { refreshError = nil; store.start(scope: .all) }
}
