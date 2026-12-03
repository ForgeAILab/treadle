import Foundation

struct BoardCatalog {
    let snapshot: RemoteSnapshot

    var projects: [RemoteProject] {
        let home = BoardHome.folder(in: snapshot.projects)?.projectId
        return snapshot.projects.filter { $0.projectId != home }
    }
    func task(_ key: EntityKey) -> RemoteTask? {
        snapshot.tasks.first { $0.key == key }
    }
    func ownerKey(for key: EntityKey) -> EntityKey {
        guard let workspace = task(key)?.workspace, workspace != key.id else { return key }
        let owner = EntityKey(projectId: key.projectId, id: workspace)
        return task(owner).map { $0.settled ? key : owner } ?? key
    }
    func workspaces(in project: String) -> [RemoteTask] {
        snapshot.tasks.filter {
            !$0.settled && $0.projectId == project && ownerKey(for: $0.key) == $0.key
        }
    }
    func agents(in workspace: EntityKey) -> [RemoteTask] {
        let members = snapshot.tasks.filter { $0.projectId == workspace.projectId && ($0.key == workspace || $0.workspace == workspace.id) }
        return members.filter { $0.key == workspace } + members.filter { $0.key != workspace }
    }
    func visibleAgents(in workspace: EntityKey) -> [RemoteTask] {
        let agentTerminals = Set(terminals(in: workspace).filter { $0.kind == "agent" }.map(\.key))
        return agents(in: workspace).filter { task in
            task.hasTerminal || agentTerminals.contains(task.key) ||
                task.workspaceStatus.agents.contains { $0.task == task.id }
        }
    }
    func source(of task: RemoteTask) -> EntityKey? {
        guard let id = task.workspaceStatus.sourceTask, id != task.id else { return nil }
        return EntityKey(projectId: task.projectId, id: id)
    }
    func terminals(in workspace: EntityKey) -> [RemoteTerminal] {
        snapshot.terminals.filter {
            $0.projectId == workspace.projectId && ($0.workspaceId == workspace.id || ($0.kind == "agent" && $0.key == workspace))
        }
    }
    func mainTerminal(in workspace: EntityKey) -> RemoteTerminal? {
        let terminals = terminals(in: workspace)
        return terminals.first { $0.kind == "agent" && $0.key == workspace }
            ?? terminals.first { $0.kind == "agent" }
            ?? terminals.first
    }

    func agentPresentation(_ agent: RemoteTask, in workspace: EntityKey) -> BoardAgentPresentation {
        let status = task(workspace)?.workspaceStatus.agents.first { $0.task == agent.id }
            ?? agent.workspaceStatus.agents.first { $0.task == agent.id }
        let need = snapshot.needs.first { $0.source == agent.key }
        let ownSource = agent.workspaceStatus.sourceTask == nil || agent.workspaceStatus.sourceTask == agent.id
        let ownStatus = status?.status ?? (ownSource ? agent.workspaceStatus : nil)
        let canonicalNeed = status.map { $0.needs ?? $0.status?.needs } ?? ownStatus?.needs
        return BoardAgentPresentation(name: agent.label.flatMap { $0.isEmpty ? nil : $0 } ?? agent.title,
                                      profile: status?.who, status: ownStatus,
                                      prompt: need?.prompt ?? canonicalNeed?.prompt,
                                      needsYou: need != nil || canonicalNeed != nil)
    }

    func summary(for workspace: RemoteTask, attention: [AttentionEvent] = [], unseenEventIds: Set<String>? = nil) -> BoardWorkspaceSummary {
        let agents = agents(in: workspace.key)
        let presentations = agents.map { agentPresentation($0, in: workspace.key) }
        let keys = Set(agents.map(\.key))
        let need = snapshot.needs.first {
            $0.projectId == workspace.projectId && ($0.workspaceId == workspace.id || keys.contains($0.source))
        }
        let event = attention.filter {
            $0.machineId == snapshot.machineId && $0.projectId == workspace.projectId &&
                keys.contains(EntityKey(projectId: $0.projectId, id: $0.taskId))
        }.max { $0.at < $1.at }
        return BoardWorkspaceSummary(
            needsYou: need != nil || workspace.workspaceStatus.needs != nil || presentations.contains { $0.needsYou } ||
                ["held", "conflicts", "check_failed", "setup_failed", "stuck", "blocked"].contains(workspace.workspaceStatus.key),
            unseen: event.map { unseenEventIds?.contains($0.semanticId) ?? true } ?? false
        )
    }

    var attentionWorkspaces: Set<EntityKey> {
        Set(projects.flatMap { workspaces(in: $0.projectId) }.filter { summary(for: $0).needsYou }.map(\.key))
    }

    func workspace(for target: NavigationTarget) -> EntityKey {
        if let need = snapshot.needs.first(where: {
            $0.projectId == target.projectId && $0.taskId == target.taskId && (target.needId == nil || $0.needId == target.needId)
        }) { return workspace(for: need) }
        return ownerKey(for: EntityKey(projectId: target.projectId, id: target.taskId))
    }

    func workspace(for need: RemoteNeed) -> EntityKey {
        let workspace = EntityKey(projectId: need.projectId, id: need.workspaceId)
        return task(workspace).map { $0.settled ? need.source : workspace } ?? need.source
    }
}

struct BoardAgentPresentation {
    let name: String
    let profile: String?
    let status: WorkspaceStatus?
    let prompt: String?
    let needsYou: Bool
}

struct BoardWorkspaceSummary {
    let needsYou: Bool
    let unseen: Bool
}

enum BoardContentState: Equatable {
    case loading, empty, unavailable(String), content(cached: Bool)

    init(snapshot: RemoteSnapshot?, connection: SnapshotStore.Connection) {
        if let snapshot, !snapshot.projects.isEmpty {
            self = .content(cached: connection != .connected)
        } else if connection == .connected, snapshot != nil {
            self = .empty
        } else {
            switch connection {
            case .offline(let message), .pairingRequired(let message): self = .unavailable(message)
            case .stopped, .connecting: self = .loading
            case .connected: self = .loading
            }
        }
    }
}

enum BoardRoute: Hashable {
    case workspace(EntityKey), inbox, agent(EntityKey), terminal(BoardTerminalTarget)
}

struct BoardTerminalTarget: Hashable {
    let key: EntityKey
    let workspace: EntityKey
    let kind: String
    let title: String
    let savedScreen: Bool

    init(_ terminal: RemoteTerminal) {
        key = terminal.key
        workspace = EntityKey(projectId: terminal.projectId, id: terminal.workspaceId)
        kind = terminal.kind; title = terminal.title; savedScreen = terminal.savedScreen
    }
}

struct BoardWorkspaceSelection: Identifiable, Hashable {
    let workspace: EntityKey
    var terminal: EntityKey? = nil
    var id: EntityKey { workspace }
}

enum BoardHome {
    /// The Home folder: the non-git "scratch" project, shown as Home.
    static func folder(in projects: [RemoteProject]) -> RemoteProject? {
        projects.first { !$0.git && $0.name.caseInsensitiveCompare("scratch") == .orderedSame }
    }
}
