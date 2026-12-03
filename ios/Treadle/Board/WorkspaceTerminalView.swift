import SwiftUI
import UIKit

struct BoardWorkspaceTerminalView: View {
    let store: SnapshotStore
    let client: RemoteClient?
    let workspace: EntityKey
    let initialSession: TerminalSession?
    let requestedTerminal: EntityKey?
    var decisions: DecisionSession? = nil
    var alerts: ForegroundAlerts? = nil
    var lifetime: BoardTerminalLifetime? = nil
    var showsBack = true
    var selectionChanged: ((EntityKey) -> Void)? = nil
    @State private var selected: EntityKey?
    @State private var identities: [EntityKey: String] = [:]
    @State private var details = false
    @Environment(\.dismiss) private var dismiss

    init(store: SnapshotStore, client: RemoteClient?, workspace: EntityKey, selected: EntityKey? = nil,
         session: TerminalSession? = nil, decisions: DecisionSession? = nil, alerts: ForegroundAlerts? = nil,
         lifetime: BoardTerminalLifetime? = nil, showsBack: Bool = true, selectionChanged: ((EntityKey) -> Void)? = nil) {
        self.store = store; self.client = client; self.workspace = workspace
        initialSession = session; self.decisions = decisions; self.alerts = alerts
        requestedTerminal = selected
        self.lifetime = lifetime; self.showsBack = showsBack; self.selectionChanged = selectionChanged
        _selected = State(initialValue: selected ?? session?.terminal.key)
    }

    private var catalog: BoardCatalog? { store.snapshot.map(BoardCatalog.init) }
    private var title: String {
        catalog?.task(workspace).map(BoardCatalog.workspaceName) ?? terminal?.title ?? "Terminal"
    }
    private var terminals: [RemoteTerminal] { catalog?.terminals(in: workspace) ?? [] }
    private var otherNeedsCount: Int { catalog?.attentionWorkspaces.subtracting([workspace]).count ?? 0 }
    private var terminal: RemoteTerminal? {
        if let selected { return terminals.first { $0.key == selected } ?? (initialSession?.terminal.key == selected ? initialSession?.terminal : nil) }
        return catalog?.mainTerminal(in: workspace)
    }
    private var identityReads: String {
        terminals.filter { $0.kind == "agent" }.map { "\($0.projectId)/\($0.id)/\($0.runId)" }.joined(separator: ",")
    }

    var body: some View {
        Group {
            if let terminal, let client {
                if let initialSession, initialSession.terminal.key == terminal.key {
                    BoardTerminalContent(session: initialSession, savedScreen: terminal.savedScreen, workspaceName: title)
                } else if let lifetime {
                    BoardTerminalContent(content: lifetime.content(client: client, terminal: terminal),
                                         savedScreen: terminal.savedScreen, workspaceName: title)
                        .id("\(terminal.projectId)/\(terminal.id)/\(terminal.runId)/\(terminal.savedScreen)")
                } else {
                    BoardTerminalContent(client: client, terminal: terminal, workspaceName: title)
                        .id("\(terminal.projectId)/\(terminal.id)/\(terminal.runId)/\(terminal.savedScreen)")
                }
            } else {
                ContentUnavailableView {
                    MacLabel("No terminal available", .terminal)
                } description: { Text("This agent has no terminal in the current snapshot.") }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden()
        .toolbar {
            if showsBack { ToolbarItem(placement: .topBarLeading) {
                Button { dismiss() } label: {
                    HStack(spacing: 4) {
                        MacIconView(.chevronLeft)
                        if otherNeedsCount > 0 { Text("\(otherNeedsCount)").font(.subheadline) }
                    }.fixedSize().frame(minWidth: 44, minHeight: 44)
                }
                    .accessibilityLabel(otherNeedsCount > 0 ? "Back, \(otherNeedsCount) other workspaces need you" : "Back")
                    .accessibilityHint(otherNeedsCount > 0 ? "\(otherNeedsCount) other workspaces need you" : "Return to workspaces")
                    .accessibilityIdentifier("board-terminal-back")
            } }
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(title).font(.body.weight(.semibold)).lineLimit(1).foregroundStyle(.primary)
                        .accessibilityIdentifier("board-terminal-title")
                    if let terminal { subtitle(terminal) }
                }
            }
            ToolbarItem(placement: .topBarTrailing) { menu }
        }
        .navigationDestination(isPresented: $details) {
            BoardWorkspaceStatusView(store: store, key: workspace, client: client, decisions: decisions, alerts: alerts,
                                     openTerminal: { key in selected = key; details = false })
        }
        .task(id: identityReads) { await readIdentities() }
        .onChange(of: selected) { _, key in if let key { selectionChanged?(key) } }
        .onChange(of: requestedTerminal) { _, key in selected = key; details = false }
        .onChange(of: details) { _, shown in if shown { lifetime?.pause() } }
    }

    private func subtitle(_ terminal: RemoteTerminal) -> some View {
        let status = presentation(terminal)
        return HStack(spacing: 4) {
            MacIconView(status.mark.icon).foregroundStyle(status.mark.colourRole.ink)
            Text(terminal.title)
            Text("·")
            status.mark.attentionMark(font: .caption)
            Text(status.name)
        }
        .font(.caption).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("board-terminal-subtitle")
    }

    private var menu: some View {
        Menu {
            Section(title) {
                ForEach(terminals, id: \.key) { item in
                    let status = presentation(item)
                    Toggle(isOn: Binding(get: { terminal?.key == item.key }, set: { if $0 { selected = item.key } })) {
                        Text(item.title + (item.savedScreen ? " · Saved screen" : ""))
                        Text(status.name)
                        menuImage(status.mark)
                    }
                    .accessibilityIdentifier("board-terminal-\(item.projectId)-\(item.id)")
                }
            }
            Section {
                Button { details = true } label: { Label("Workspace details", image: MacIcon.info.asset) }
                    .accessibilityIdentifier("board-terminal-details")
            }
        } label: {
            BarIcon(.layers).frame(minWidth: 44, minHeight: 44)
        }
        .accessibilityLabel("Terminals")
        .accessibilityValue(terminal?.title ?? "None")
        .accessibilityIdentifier("board-terminal-picker")
    }

    /// One terminal's mark, whose icon is its identity (agent logo or Terminal), and its status name.
    private func presentation(_ terminal: RemoteTerminal) -> (mark: StatusMark, name: String) {
        if let catalog {
            return catalog.terminalPresentation(terminal, in: workspace, cli: identities[terminal.key])
        }
        let mark = terminal.kind == "agent"
            ? StatusMark(key: terminal.status, context: .agent, cli: identities[terminal.key]) : StatusMark(terminal: terminal)
        let words = terminal.status.replacingOccurrences(of: "_", with: " ")
        return (mark, words.prefix(1).uppercased() + words.dropFirst())
    }

    private func menuImage(_ mark: StatusMark) -> Image {
        guard [.claude, .green].contains(mark.colourRole), let image = UIImage(named: mark.icon.asset) else { return mark.icon.image }
        return Image(uiImage: image.withTintColor(UIColor(mark.colourRole.ink), renderingMode: .alwaysOriginal))
    }

    private func readIdentities() async {
        guard let client else { return }
        for item in terminals where item.kind == "agent" && identities[item.key] == nil {
            let cli = try? await AgentRowMark.identity(key: item.key, client: client)
            guard !Task.isCancelled else { return }
            if let cli { identities[item.key] = cli }
        }
    }
}
