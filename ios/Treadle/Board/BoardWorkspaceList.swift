import Foundation

struct BoardWorkspaceItem: Identifiable {
    let task: RemoteTask
    let name: String
    let projectName: String
    let lastActivity: Int64?
    var key: EntityKey { task.key }
    var id: EntityKey { task.key }
    var isMerged: Bool { task.workspaceStatus.key == "merged" }
}

struct BoardInboxItem: Identifiable {
    let need: RemoteNeed
    let workspace: EntityKey
    let task: RemoteTask?
    let name: String
    let projectName: String
    var id: EntityKey { need.key }
}

struct BoardWorkspaceSection: Identifiable {
    let title: String?
    let items: [BoardWorkspaceItem]
    var id: String { title ?? "all" }
}

extension BoardCatalog {
    /// The title menu's projects: the Home folder first, then every other open project.
    var listProjects: [RemoteProject] {
        (BoardHome.folder(in: snapshot.projects).map { [$0] } ?? []) + projects
    }

    func projectName(_ projectId: String) -> String {
        if BoardHome.folder(in: snapshot.projects)?.projectId == projectId { return "Home" }
        return snapshot.projects.first { $0.projectId == projectId }?.name ?? projectId
    }

    /// The Mac's rule: Default, else the label, else the branch without `treadle/`, else the title.
    static func workspaceName(_ task: RemoteTask) -> String {
        if task.id == "root" { return "Default" }
        if let label = task.label?.trimmingCharacters(in: .whitespaces), !label.isEmpty { return label }
        if let branch = task.branch.map(Self.shortBranch), !branch.isEmpty { return branch }
        return task.title
    }

    static func shortBranch(_ branch: String) -> String {
        branch.hasPrefix("treadle/") ? String(branch.dropFirst("treadle/".count)) : branch
    }

    func lastActivity(in workspace: EntityKey) -> Int64? {
        agents(in: workspace).compactMap(\.lastProgressAt).max()
    }

    func workspaceList(project: String? = nil, search: String = "") -> [BoardWorkspaceItem] {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let items = snapshot.projects.filter { project == nil || $0.projectId == project }.flatMap { project in
            workspaces(in: project.projectId).map { task in
                BoardWorkspaceItem(task: task, name: Self.workspaceName(task), projectName: projectName(project.projectId),
                                   lastActivity: lastActivity(in: task.key))
            }
        }
        return items.filter { query.isEmpty || matches($0, query) }.sorted(by: Self.precedes)
    }

    func workspaceSections(project: String? = nil) -> [BoardWorkspaceSection] {
        let items = workspaceList(project: project)
        let needsYou = items.filter { ["◐", "!"].contains(StatusMark(task: $0.task).trailing ?? "") }
        guard !needsYou.isEmpty else { return [BoardWorkspaceSection(title: nil, items: items)] }
        let attentionKeys = Set(needsYou.map(\.key))
        return [BoardWorkspaceSection(title: "Needs you", items: needsYou),
                BoardWorkspaceSection(title: "Everything else", items: items.filter { !attentionKeys.contains($0.key) })]
    }

    var inbox: [BoardInboxItem] {
        let items = snapshot.needs.map { need in
            let key = self.workspace(for: need)
            let task = self.task(key) ?? self.task(need.source)
            return BoardInboxItem(need: need, workspace: key, task: task,
                                  name: task.map(Self.workspaceName) ?? need.workspaceId,
                                  projectName: projectName(need.projectId))
        }
        return zip(items.indices, items).sorted { left, right in
            switch (left.1.need.since, right.1.need.since) {
            case let (a?, b?) where a != b: a < b
            case (_?, nil): true
            case (nil, _?): false
            default: left.0 < right.0
            }
        }.map(\.1)
    }

    private func matches(_ item: BoardWorkspaceItem, _ query: String) -> Bool {
        let task = item.task
        let raw = snapshot.projects.first { $0.projectId == task.projectId }?.name
        let haystack = [item.name, task.id == "root" ? nil : task.id, task.branch.map(Self.shortBranch), task.title,
                        task.chatTitle, item.projectName, raw]
        return haystack.contains { $0?.localizedCaseInsensitiveContains(query) ?? false }
    }

    private static func precedes(_ left: BoardWorkspaceItem, _ right: BoardWorkspaceItem) -> Bool {
        func group(_ item: BoardWorkspaceItem) -> Int { item.isMerged ? 2 : item.lastActivity == nil ? 1 : 0 }
        if group(left) != group(right) { return group(left) < group(right) }
        switch (left.lastActivity, right.lastActivity) {
        case let (a?, b?) where a != b: return a > b
        case (_?, nil): return true
        case (nil, _?): return false
        default: break
        }
        for (a, b) in [(left.name, right.name), (left.projectName, right.projectName), (left.task.id, right.task.id)] {
            let order = a.localizedStandardCompare(b)
            if order != .orderedSame { return order == .orderedAscending }
        }
        return false
    }
}

enum BoardAge {
    /// The Mac's age format: `4m`, `6h`, `2d`; "now" under a minute unless `showsNow` is false.
    static func label(_ at: Int64?, now: Date, showsNow: Bool = true) -> String? {
        guard let at else { return nil }
        let seconds = max(0, now.timeIntervalSince1970 - Double(at) / 1000)
        if showsNow && seconds < 60 { return "now" }
        let minutes = Int(seconds) / 60
        if minutes < 60 { return "\(minutes)m" }
        if minutes < 1440 { return "\(minutes / 60)h" }
        return "\(minutes / 1440)d"
    }
}
