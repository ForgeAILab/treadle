import SwiftUI

struct BoardWorkspaceStatusView: View {
    let store: SnapshotStore
    let key: EntityKey
    let client: RemoteClient?
    var decisions: DecisionSession? = nil
    var alerts: ForegroundAlerts? = nil
    var showsClose = false
    /// Opens an agent or shell in the terminal screen that pushed this page, instead of a new one.
    var openTerminal: ((EntityKey) -> Void)? = nil
    @State private var terminal: BoardWorkspaceSelection?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BoardWorkspaceView(store: store, key: key, client: client, decisions: decisions, alerts: alerts) { route in
            switch route {
            case .agent(let agent):
                if let openTerminal { openTerminal(agent) }
                else { terminal = BoardWorkspaceSelection(workspace: key, terminal: agent) }
            case .terminal(let target):
                if let openTerminal, target.workspace == key { openTerminal(target.key) }
                else { terminal = BoardWorkspaceSelection(workspace: target.workspace, terminal: target.key) }
            case .workspace, .inbox: break
            }
        }
        .accessibilityIdentifier("board-workspace-status")
        .toolbar {
            if showsClose {
                ToolbarItem(placement: .topBarLeading) { Button("Back") { dismiss() } }
            }
        }
        .fullScreenCover(item: $terminal) { selection in
            NavigationStack {
                BoardWorkspaceTerminalView(store: store, client: client, workspace: selection.workspace, selected: selection.terminal,
                                           decisions: decisions, alerts: alerts)
            }
        }
    }
}
