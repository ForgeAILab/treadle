import SwiftUI
import Observation

@MainActor @Observable final class BoardNavigation {
    var path: [BoardRoute]
    private(set) var split = false
    private(set) var terminalSelection: BoardWorkspaceSelection?
    private(set) var statusSelection: EntityKey?
    let terminalLifetime = BoardTerminalLifetime()

    init(initialPath: [BoardRoute] = [], catalog: BoardCatalog? = nil) {
        path = initialPath.filter {
            switch $0 { case .workspace, .inbox: true; case .agent, .terminal: false }
        }
        switch initialPath.last {
        case .agent(let key):
            terminalSelection = BoardWorkspaceSelection(workspace: catalog?.ownerKey(for: key) ?? key, terminal: key)
        case .terminal(let target):
            terminalSelection = BoardWorkspaceSelection(workspace: target.workspace, terminal: target.key)
        case .workspace(let key): statusSelection = key
        default: break
        }
    }

    var selectedWorkspace: EntityKey? { terminalSelection?.workspace ?? statusSelection }
    var showsPlaceholder: Bool { selectedWorkspace == nil }

    func setSizeClass(_ size: UserInterfaceSizeClass?) {
        let next = size == .regular
        guard next != split else { return }
        split = next
        if next {
            path.removeAll { if case .workspace = $0 { true } else { false } }
        } else if terminalSelection == nil, let statusSelection {
            path.append(.workspace(statusSelection))
        }
    }

    func openTerminal(workspace: EntityKey, terminal: EntityKey?) {
        if terminalSelection?.workspace != workspace { terminalLifetime.stop() }
        statusSelection = nil
        terminalSelection = BoardWorkspaceSelection(workspace: workspace, terminal: terminal)
    }

    func openStatus(_ key: EntityKey) {
        terminalLifetime.stop(); terminalSelection = nil
        statusSelection = key
        if !split { path.append(.workspace(key)) }
    }

    func closeTerminal() {
        terminalLifetime.stop(); terminalSelection = nil
        pathChanged()
    }

    func pathChanged() {
        guard !split, terminalSelection == nil else { return }
        if case .workspace(let key) = path.last { statusSelection = key }
        else { statusSelection = nil }
    }
}

struct BoardSplitPlaceholder: View {
    var body: some View {
        Text("Select a workspace")
            .font(.body).foregroundStyle(TreadleTheme.secondaryInk)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color(uiColor: .systemBackground))
            .accessibilityIdentifier("board-select-workspace")
    }
}

struct BoardSelectionBackground: View {
    let selected: Bool
    @Environment(\.colorScheme) private var appearance

    var body: some View {
        if selected {
            Color(uiColor: .secondarySystemBackground).id(appearance)
        }
    }
}
