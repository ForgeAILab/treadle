import Foundation

struct BoardTerminalSearchItem: Identifiable {
    let terminal: RemoteTerminal
    let workspace: BoardWorkspaceItem
    var id: EntityKey { terminal.key }
}

struct BoardSearchResults {
    let workspaces: [BoardWorkspaceItem]
    let terminals: [BoardTerminalSearchItem]
    var isEmpty: Bool { workspaces.isEmpty && terminals.isEmpty }
}

extension BoardCatalog {
    func searchResults(project: String? = nil, query: String) -> BoardSearchResults {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return BoardSearchResults(workspaces: [], terminals: []) }
        let terminals = workspaceList(project: project).flatMap { workspace in
            let main = mainTerminal(in: workspace.key)
            let rawProject = snapshot.projects.first { $0.projectId == workspace.task.projectId }?.name
            return terminals(in: workspace.key).compactMap { terminal -> BoardTerminalSearchItem? in
                if terminal.kind == "agent", terminal.key == main?.key { return nil }
                let haystack = [terminal.title, task(terminal.key)?.chatTitle, workspace.name, workspace.projectName, rawProject]
                guard haystack.contains(where: { $0?.localizedCaseInsensitiveContains(query) ?? false }) else { return nil }
                return BoardTerminalSearchItem(terminal: terminal, workspace: workspace)
            }
        }
        return BoardSearchResults(workspaces: workspaceList(project: project, search: query), terminals: terminals)
    }

    /// Shared by the terminal picker, header and search results.
    func terminalPresentation(_ terminal: RemoteTerminal, in workspace: EntityKey, cli: String? = nil) -> (mark: StatusMark, name: String) {
        if terminal.kind == "agent", let agent = task(terminal.key),
           let status = agentPresentation(agent, in: workspace).status {
            return (StatusMark(status: status, context: .agent, cli: cli), status.name)
        }
        let mark = terminal.kind == "agent"
            ? StatusMark(key: terminal.status, context: .agent, cli: cli) : StatusMark(terminal: terminal)
        let words = terminal.status.replacingOccurrences(of: "_", with: " ")
        return (mark, words.prefix(1).uppercased() + words.dropFirst())
    }
}
