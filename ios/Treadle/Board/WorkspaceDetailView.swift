import SwiftUI

struct BoardWorkspaceView: View {
    let store: SnapshotStore
    let key: EntityKey
    let navigate: (BoardRoute) -> Void
    let decisions: DecisionSession?
    let alerts: ForegroundAlerts?
    @State private var reader: BoardWorkspaceReader
    @State private var selection = Content.steps
    @State private var reportOpen = false
    @State private var evidenceOpen = false
    @State private var lastTask: RemoteTask?
    @State private var selectedFile: BoardDiffFile?
    @State private var selectedChange: BoardDiffFile?
    enum Content: Hashable { case steps, changes }

    init(store: SnapshotStore, key: EntityKey, client: RemoteClient? = nil,
         initialContent: Content = .steps, reportExpanded: Bool = false,
         decisions: DecisionSession? = nil, alerts: ForegroundAlerts? = nil, navigate: @escaping (BoardRoute) -> Void) {
        self.store = store; self.key = key; self.navigate = navigate
        self.decisions = decisions; self.alerts = alerts
        _reader = State(initialValue: BoardWorkspaceReader(key: key, client: client))
        _selection = State(initialValue: initialContent)
        _reportOpen = State(initialValue: reportExpanded)
    }
    private var catalog: BoardCatalog? { store.snapshot.map(BoardCatalog.init) }
    private var currentTask: RemoteTask? { catalog?.task(key) }
    private var task: RemoteTask? { currentTask ?? lastTask }
    private var settled: Bool { currentTask?.settled ?? (reader.report.value?.settledAt != nil) }

    var body: some View {
        List {
            if let decisions {
                let needs = store.snapshot?.needs.filter {
                    $0.projectId == key.projectId && ($0.workspaceId == key.id || $0.source == key)
                } ?? []
                if !needs.isEmpty {
                    Section("Needs you") {
                        ForEach(needs, id: \.key) { need in
                            NavigationLink {
                                NeedDetailView(need: need, session: decisions, alerts: alerts,
                                               openTerminal: { navigate(.agent($0)) })
                            } label: {
                                Text(CompactText.preview(need.prompt)).lineLimit(3)
                            }
                        }
                    }
                }
            }
            Section {
                BoardSnapshotNotice(store: store)
                if currentTask == nil {
                    Text("Workspace is absent from this snapshot. Available report facts are retained.").font(.subheadline)
                }
                if let task {
                    Text(task.title).font(.subheadline.weight(.semibold)).lineLimit(2)
                    if currentTask == nil { Text("Last observed state").font(.caption) }
                    StatusLabel(status: task.workspaceStatus, context: task.id == "root" ? .defaultWorkspace : .task)
                    CompactText(text: task.workspaceStatus.detail, title: "Workspace status")
                    Text(BoardProgress.text(task.progress)).font(.caption)
                    if !task.workspaceStatus.merge.name.isEmpty { Text(task.workspaceStatus.merge.name) }
                    if let catalog { BoardSourceRow(task: task, catalog: catalog) { navigate(.agent($0)) } }
                }
            }
            Section {
                SecondaryPicker(title: "Workspace content", choices: [(.steps, "Steps"), (.changes, "Changes")], selection: $selection)
                    .accessibilityIdentifier("board-content-picker")
            }
            if selection == .steps {
                Section("Steps") {
                    if let task { BoardSteps(steps: task.steps) }
                    else { Text("Open Report for retained steps.") }
                }
            } else {
                Section("Changes") {
                    if let diff = reader.changes.value {
                        BoardChangesSummary(diff: diff) { selectedChange = $0 }
                    }
                    BoardResourceContents(resource: reader.changes, read: reader.loadChanges) { _ in EmptyView() }
                }
            }
            Section {
                DisclosureGroup("Report", isExpanded: $reportOpen) {
                    if reportOpen {
                        BoardResourceContents(resource: reader.report, read: reader.loadReport) { report in reportContents(report) }
                    }
                }.frame(minHeight: 44)
            }
            if let catalog, !catalog.visibleAgents(in: key).isEmpty {
                Section("Agents") {
                    ForEach(catalog.visibleAgents(in: key), id: \.key) { agent in
                        BoardAgentRow(agent: agent, presentation: catalog.agentPresentation(agent, in: key), client: reader.client) { navigate(.agent(agent.key)) }
                    }
                }
            }
            Section("Checks") {
                if let check = task?.check {
                    StatusLabel(check: check, workspaceStatus: task?.workspaceStatus, showsCommand: false)
                        .font(.caption)
                    BoardCode(text: check.command)
                    if !check.logAvailable { Text("No retained check log").font(.subheadline) }
                } else { Text("No check in this snapshot") }
                BoardLogDisclosure(key: key, kind: "check", client: reader.client)
            }
            Section("Merge log") { BoardLogDisclosure(key: key, kind: "merge", client: reader.client) }
            Section {
                DisclosureGroup("Evidence", isExpanded: $evidenceOpen) {
                    if evidenceOpen {
                        BoardResourceContents(resource: reader.evidence, read: reader.loadEvidence) { evidence in
                            if evidence.isEmpty { Text("No retained evidence") }
                            ForEach(evidence) { item in
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(item.label ?? item.kind).font(.subheadline).lineLimit(2)
                                    if let step = item.step { Text("Step \(step)").font(.caption) }
                                    if let plain = item.plain { BoardCode(text: plain) }
                                    else { Text("Image retained on Mac").font(.subheadline) }
                                }
                            }
                        }
                    }
                }.frame(minHeight: 44)
            }
            Section("Terminals") {
                let terminals = catalog?.terminals(in: key) ?? []
                if terminals.isEmpty { Text("No terminals in this snapshot") }
                ForEach(terminals, id: \.key) { terminal in
                    TreadleRow(title: terminal.title, subtitle: "\(terminal.status) · \(terminal.savedScreen ? "Saved screen" : "Open terminal")",
                               mark: StatusMark(terminal: terminal)) {
                        navigate(.terminal(BoardTerminalTarget(terminal)))
                    }
                }
            }
        }
        .compactDetails()
        .navigationTitle(task?.title ?? reader.report.value?.title ?? "Workspace \(key.id)")
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: store.snapshot?.cursor, initial: true) { if let currentTask { lastTask = currentTask } }
        .sheet(item: $selectedFile) { file in
            NavigationStack {
                BoardFileView(key: key, file: file, settled: settled, client: reader.client)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { selectedFile = nil }.frame(minHeight: 44) } }
            }
        }
        .sheet(item: $selectedChange) { file in
            NavigationStack {
                BoardFileDiffView(key: key, file: file, patch: reader.changes.value?.patch ?? "", settled: settled, client: reader.client)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { selectedChange = nil }.frame(minHeight: 44) } }
            }
        }
    }
    private func fileSummary(_ file: BoardDiffFile) -> String {
        "+\(file.insertions) −\(file.deletions)" + (file.note.map { " · \($0)" } ?? "")
    }
    @ViewBuilder private func reportContents(_ report: BoardReport) -> some View {
        Text(report.title).font(.subheadline).lineLimit(2)
        if let branch = report.branch { Text(branch).font(.caption).lineLimit(1) }
        Text(BoardProgress.text(report.progress)).font(.caption)
        Text(report.diff.text).font(.caption)
        if let at = report.settledAt {
            Text("Settled \(Date(timeIntervalSince1970: Double(at) / 1000), format: .dateTime.month().day().hour().minute())")
        }
        if let cleanup = report.cleanup { CompactText(text: cleanup, title: "Cleanup") }
        ForEach(report.agents) { agent in
            VStack(alignment: .leading, spacing: 4) {
                Text(agent.title).font(.subheadline).lineLimit(2)
                Text("\(agent.task) · recorded \(agent.status)").font(.caption)
                BoardSteps(steps: agent.steps)
            }
        }
        ForEach(report.files) { file in
            if settled { TreadleRow(title: file.path, subtitle: fileSummary(file), icon: .fileText) { selectedFile = file } }
            else { Text("\(file.path) · \(fileSummary(file))").font(.subheadline) }
        }
        ForEach(report.commits) { commit in
            VStack(alignment: .leading, spacing: 4) {
                CompactText(text: commit.subject, title: "Commit")
                Text(String(commit.sha.prefix(12))).font(.caption.monospaced()).textSelection(.enabled)
            }
        }
    }
}

struct BoardResourceContents<Value, Content: View>: View {
    let resource: BoardResource<Value>
    let read: () async -> Void
    @ViewBuilder let content: (Value) -> Content
    @State private var attempt = 0
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let value = resource.value { content(value) }
            if let at = resource.fetchedAt {
                Text("Read \(at, format: .dateTime.hour().minute().second())").font(.caption).foregroundStyle(TreadleTheme.secondaryInk)
            }
            if resource.loading { LoadStateView(state: .loading("Loading…")) }
            if let error = resource.error { LoadStateView(state: .error(error)) }
            if !resource.loading {
                ActionButton(title: resource.error == nil && resource.value != nil ? "Refresh" : "Retry") { attempt += 1 }
            }
        }.task(id: attempt) { if attempt > 0 || resource.value == nil { await read() } }
    }
}

struct BoardCode: View {
    let text: String
    var body: some View {
        CompactText(text: text, monospaced: true)
            .accessibilityIdentifier("board-open-text")
    }
}

struct BoardChangesSummary: View {
    let diff: BoardDiff
    let selectFile: (BoardDiffFile) -> Void
    var body: some View {
        Text(diff.stat.text).font(.subheadline)
        ForEach(diff.notes ?? [], id: \.self) { BoardCode(text: $0).font(.subheadline) }
        ForEach(diff.files) { file in
            TreadleRow(title: file.path, subtitle: "+\(file.insertions) −\(file.deletions)", icon: .fileText) { selectFile(file) }
                .accessibilityIdentifier("board-change-\(file.path)")
        }
    }
}

struct BoardFileDiffView: View {
    let key: EntityKey
    let file: BoardDiffFile
    let patch: String
    let settled: Bool
    let client: RemoteClient?
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("+\(file.insertions) −\(file.deletions)").font(.subheadline).padding(.horizontal, 16)
            if settled {
                NavigationLink("View saved file") { BoardFileView(key: key, file: file, settled: true, client: client) }
                    .frame(minHeight: 44).padding(.horizontal, 16)
            }
            BoardTextView(source: .patch(patch, path: file.path))
        }
        .navigationTitle(file.path).navigationBarTitleDisplayMode(.inline)
    }
}

struct BoardFileView: View {
    let key: EntityKey
    let file: BoardDiffFile
    let settled: Bool
    @State private var reader: BoardWorkspaceReader
    init(key: EntityKey, file: BoardDiffFile, settled: Bool, client: RemoteClient?) {
        self.key = key; self.file = file; self.settled = settled
        _reader = State(initialValue: BoardWorkspaceReader(key: key, client: client))
    }
    var body: some View {
        BoardResourceContents(resource: reader.file, read: { await reader.loadFile(path: file.path, settled: settled) }) { snapshot in
            Text(snapshot.showingMain ? "Showing main · saved commit unavailable" : "Saved file · \(snapshot.branch)")
                .font(.subheadline).padding(.horizontal, 16)
            if let sha = snapshot.sha { Text(sha).font(.caption.monospaced()).textSelection(.enabled).padding(.horizontal, 16) }
            if snapshot.status == "present" { BoardTextView(source: .file(snapshot)).layoutPriority(1) }
            else { Text("File \(snapshot.status) · \(snapshot.size) bytes") }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .navigationTitle(file.path).navigationBarTitleDisplayMode(.inline)
    }
}

private struct BoardLogDisclosure: View {
    let kind: String
    @State private var open = false
    @State private var attempt = 0
    @State private var restart = false
    @State private var reader: BoardLogReader
    init(key: EntityKey, kind: String, client: RemoteClient?) {
        self.kind = kind
        _reader = State(initialValue: BoardLogReader(key: key, kind: kind, client: client))
    }
    var body: some View {
        DisclosureGroup("Read \(kind) log", isExpanded: $open) {
            if open {
                VStack(alignment: .leading, spacing: 8) {
                    if reader.fetchedAt != nil {
                        if reader.bytes.isEmpty { Text("Log is empty") }
                        else { BoardCode(text: reader.text) }
                    }
                    if let reset = reader.resetReason { Text("Log \(reset); earlier bytes discarded.").font(.subheadline) }
                    if let error = reader.error { LoadStateView(state: .error(error)) }
                    if reader.loading { LoadStateView(state: .loading("Loading log…")) }
                    if let at = reader.fetchedAt {
                        Text("Read \(at, format: .dateTime.hour().minute().second()) · \(reader.bytes.count) bytes")
                            .font(.caption).foregroundStyle(TreadleTheme.secondaryInk)
                    }
                    if reader.full { Text("Showing the first 256 KiB. Reload to read from the start.").font(.subheadline) }
                    if !reader.loading {
                        if !reader.full {
                            ActionButton(title: reader.error != nil ? "Retry log" : reader.eof ? "Check for more" : "Read more") {
                                restart = false; attempt += 1
                            }
                        }
                        ActionButton(title: "Reload log") { restart = true; attempt += 1 }
                    }
                }.task(id: attempt) { await reader.loadNext(restart: restart) }
            }
        }.frame(minHeight: 44)
    }
}
