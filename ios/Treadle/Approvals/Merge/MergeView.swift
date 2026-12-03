import SwiftUI

struct MergeView: View {
    let session: DecisionSession
    let macName: String
    var sampleData = false
    @State private var selection: EntityKey?
    var body: some View {
        NavigationStack {
            List {
                Section {
                    if sampleData { MacLabel("Sample data", .testTube) }
                    ConnectionHeader(name: macName, state: session.store.connection,
                                     capturedAt: session.store.snapshot?.capturedAt)
                }
                if let snapshot = session.store.snapshot {
                    let queue = MergeActions.queue(in: snapshot)
                    let workspaces = MergeActions.owners(in: snapshot).filter { task in !queue.contains { $0.key == task.key } }
                    if queue.isEmpty && workspaces.isEmpty {
                        LoadStateView(state: session.store.connection == .connected ? .empty("Nothing to merge")
                                      : .error("Reconnect to check the merge queue"))
                    }
                    Section("Queue") {
                        ForEach(queue, id: \.key) { task in mergeRow(task, snapshot: snapshot) }
                    }
                    Section("Workspaces") {
                        ForEach(workspaces, id: \.key) { task in mergeRow(task, snapshot: snapshot) }
                    }
                } else { LoadStateView(state: .loading("Loading merge queue…")) }
            }
            .font(.subheadline).environment(\.defaultMinListRowHeight, 44)
            .environment(\.statusMarkSurface, Color(uiColor: .secondarySystemGroupedBackground))
            .navigationTitle("Merge").navigationBarTitleDisplayMode(.inline)
            .refreshable { _ = await session.refresh() }
            .navigationDestination(isPresented: Binding(get: { selection != nil }, set: { if !$0 { selection = nil } })) {
                if let selection { MergeDetailView(model: MergeDetailModel(key: selection, session: session)).id(selection) }
            }
        }
    }
    private func mergeRow(_ task: RemoteTask, snapshot: RemoteSnapshot) -> some View {
        let project = snapshot.projects.first { $0.projectId == task.projectId }?.name ?? task.projectId
        let position = task.merge.position.map { " · Queue \($0)" } ?? ""
        return TreadleRow(title: task.title,
                         subtitle: "\(project) · \(task.workspaceStatus.name)\(position)",
                         mark: StatusMark(task: task),
                         action: { selection = task.key }) {
            if task.merge.whenReady { AutoCapsule() }
        }
        .contentShape(Rectangle()).onTapGesture { selection = task.key }
    }
}

struct AutoCapsule: View {
    var body: some View {
        Text("Auto").font(.caption).padding(.horizontal, 8).padding(.vertical, 4)
            .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
    }
}

struct MergeDetailView: View {
    @State var model: MergeDetailModel
    @State private var confirmCancel = false
    var body: some View {
        Form {
            DecisionConnectionWarning(session: model.session)
            if let task = model.task {
                Section {
                    Text(task.title).font(.subheadline.weight(.semibold)).lineLimit(2)
                    StatusLabel(status: task.workspaceStatus)
                    if let reason = task.merge.reason { CompactText(text: reason, title: "Merge status") }
                    if let check = task.check { StatusLabel(check: check, workspaceStatus: task.workspaceStatus) }
                    if let position = model.checkPosition { Text("Check queue \(position)") }
                    NavigationLink("Check log") { RetainedLogView(key: model.key, kind: "check", client: model.session.client) }
                        .frame(minHeight: 44)
                    NavigationLink("Merge log") { RetainedLogView(key: model.key, kind: "merge", client: model.session.client) }
                        .frame(minHeight: 44)
                    if MergeActions.hasAuthorization(task) {
                        ActionButton(title: "Cancel merge", role: .destructive) {
                            if MergeActions.cancelNeedsConfirmation(task) { confirmCancel = true }
                            else { Task { await model.submit(.cancel) } }
                        }
                            .disabled(!model.canCancel)
                    }
                }
            }
            if model.loading { LoadStateView(state: .loading("Loading merge preview…")) }
            if let error = model.error { LoadStateView(state: .error(error)) { Task { await model.load() } } }
            if let preview = model.preview {
                Section("Preview") {
                    LabeledContent("Branch", value: preview.report.branch ?? model.task?.branch ?? "Unavailable")
                    LabeledContent("Base", value: preview.base)
                    Text("Head \(preview.headSha)").font(.caption.monospaced()).textSelection(.enabled)
                    Text("Base \(preview.baseSha)").font(.caption.monospaced()).textSelection(.enabled)
                    CompactText(text: preview.conflictPreview, title: "Conflict preview")
                    ForEach(Array(preview.blockers.enumerated()), id: \.offset) { _, blocker in CompactText(text: blocker, title: "Merge blocker") }
                }
                Section("Files") {
                    ForEach(preview.report.files, id: \.path) { file in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(file.path).textSelection(.enabled)
                            Text("+\(file.insertions)  −\(file.deletions)").font(.caption)
                        }
                    }
                }
                Section("Review and checks") {
                    ForEach(preview.tasks) { task in
                        Text(task.title).font(.subheadline).lineLimit(2)
                        CompactText(text: task.review?.summary ?? "No review recorded", title: "Review summary")
                        if let state = task.review?.state { Text(state.capitalized).font(.caption) }
                    }
                    ForEach(Array(preview.checks.enumerated()), id: \.offset) { _, check in BoardCode(text: check) }
                }
                Section("Merge") {
                    if ["held", "conflicts", "failed", "check_failed"].contains(model.task?.merge.key ?? "") {
                        ActionButton(title: "Retry", pending: model.session.actions.isPending) { Task { await model.submit(.retry) } }
                            .disabled(!model.canAct)
                    } else if let task = model.task, !MergeActions.hasAuthorization(task) {
                        HStack {
                            ActionButton(title: "Merge", pending: model.session.actions.isPending) { Task { await model.submit(.merge) } }
                                .disabled(!model.canAct)
                            Menu {
                                Button("Merge, keep workspace") { Task { await model.submit(.merge, settle: false) } }
                            } label: {
                                MacIconView(.chevronDown).frame(minWidth: 44, minHeight: 44)
                            }
                            .accessibilityLabel("Merge options")
                            .disabled(!model.canAct)
                        }
                        .buttonStyle(.borderless)
                        Button { Task { await model.submit(.mergeWhenReady) } } label: {
                            HStack(spacing: 8) { MacIconView(.gitMerge); AutoCapsule() }
                                .frame(minWidth: 44, minHeight: 44)
                        }
                        .accessibilityLabel("Merge when ready")
                        .disabled(!model.canAct)
                    }
                }
                if model.changed { Section { Text("The tree or merge preview changed. Refresh and inspect it again.") } }
            }
            DecisionFeedback(session: model.session, refreshed: { Task { await model.load() } })
        }
        .compactDetails()
        .navigationTitle("Merge preview")
        .navigationBarTitleDisplayMode(.inline)
        .task { if model.preview == nil { await model.load() } }
        .confirmationDialog("Cancel merge", isPresented: $confirmCancel, titleVisibility: .visible) {
            Button("Cancel merge", role: .destructive) {
                confirmCancel = false
                Task { await model.submit(.cancel) }
            }
        } message: {
            Text("Cancellation can remain pending while a Git action completes.")
        }
    }
}

struct RetainedLogView: View {
    @State private var model: RetainedLogModel
    init(key: EntityKey, kind: String, client: RemoteClient) {
        _model = State(initialValue: RetainedLogModel(key: key, kind: kind, client: client))
    }
    var body: some View {
        List {
            if model.loading { LoadStateView(state: .loading("Reading log…")) }
            if let error = model.error { LoadStateView(state: .error(error)) { Task { await model.read() } } }
            BoardCode(text: String(decoding: model.bytes, as: UTF8.self))
            if model.eof { Text("End of current log").font(.caption) }
            ActionButton(title: model.eof ? "Refresh log" : "Read more", pending: model.loading) { Task { await model.read() } }
        }
        .compactDetails()
        .navigationTitle(model.kind == "check" ? "Check log" : "Merge log").navigationBarTitleDisplayMode(.inline)
        .task { await model.read() }
    }
}
