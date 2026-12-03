import SwiftUI

struct NeedsView: View {
    let session: DecisionSession
    let macName: String
    var sampleData = false
    var alerts: ForegroundAlerts? = nil
    let openTerminal: (EntityKey) -> Void
    @State private var selection: RemoteNeed?

    var body: some View {
        NavigationStack {
            List {
                Section {
                    if sampleData { MacLabel("Sample data", .testTube) }
                    ConnectionHeader(name: macName, state: session.store.connection,
                                     capturedAt: session.store.snapshot?.capturedAt)
                    Text("All projects").font(.subheadline)
                }
                if let snapshot = session.store.snapshot, snapshot.scope == .all {
                    let groups = NeedGroup.all(in: snapshot)
                    if groups.isEmpty {
                        LoadStateView(state: session.store.connection == .connected
                                      ? .empty("Nothing needs you") : .error("Reconnect to check what needs you"))
                    }
                    ForEach(groups) { group in
                        Section(group.project.name) {
                            ForEach(group.needs, id: \.key) { need in
                                let task = snapshot.tasks.first { $0.key == need.source }
                                TreadleRow(title: task?.title ?? need.taskId,
                                           subtitle: task?.workspaceStatus.name ?? "Needs you",
                                           mark: StatusMark(need: need, task: task)) { selection = need }
                                .contentShape(Rectangle()).onTapGesture { selection = need }
                                .accessibilityIdentifier("need-\(need.projectId)-\(need.needId)")
                            }
                        }
                    }
                } else {
                    LoadStateView(state: .loading("Loading all projects…"))
                }
                if session.store.connection != .connected {
                    ActionButton(title: "Refresh", pending: session.refreshing) {
                        session.store.start(scope: .all)
                    }
                }
            }
            .font(.subheadline).environment(\.defaultMinListRowHeight, 44)
            .environment(\.statusMarkSurface, Color(uiColor: .secondarySystemGroupedBackground))
            .navigationTitle("Needs you").navigationBarTitleDisplayMode(.inline)
            .refreshable { _ = await session.refresh(scope: .all) }
            .task { if session.store.scope != .all { session.store.start(scope: .all) } }
            .navigationDestination(isPresented: Binding(get: { selection != nil }, set: { if !$0 { selection = nil } })) {
                if let selection {
                    NeedDetailView(need: selection, session: session, alerts: alerts, openTerminal: openTerminal)
                        .id(selection.key)
                }
            }
        }
    }
}

struct NeedDetailView: View {
    @State private var inspectedNeed: RemoteNeed
    @State private var inspectedTask: RemoteTask?
    let session: DecisionSession
    var alerts: ForegroundAlerts? = nil
    let openTerminal: (EntityKey) -> Void
    @State private var sentText: String?

    init(need: RemoteNeed, session: DecisionSession, alerts: ForegroundAlerts? = nil,
         openTerminal: @escaping (EntityKey) -> Void) {
        _inspectedNeed = State(initialValue: need)
        _inspectedTask = State(initialValue: session.store.snapshot?.tasks.first { $0.key == need.source })
        self.session = session; self.alerts = alerts; self.openTerminal = openTerminal
    }

    private var draft: Binding<String> {
        Binding(get: { session.actions.drafts[inspectedNeed.key] ?? "" },
                set: { session.actions.drafts[inspectedNeed.key] = $0 })
    }
    private var changed: Bool {
        guard let current = session.store.snapshot?.tasks.first(where: { $0.key == inspectedNeed.source }),
              let task = inspectedTask else { return true }
        return current.context.expected(for: .tell) != task.context.expected(for: .tell)
            || session.store.snapshot?.needs.contains { $0.key == inspectedNeed.key } != true
    }

    var body: some View {
        Form {
            DecisionConnectionWarning(session: session)
            Section {
                Text(inspectedTask?.title ?? inspectedNeed.taskId).font(.subheadline.weight(.semibold)).lineLimit(2)
                if let snapshot = session.store.snapshot {
                    Text(NeedActions.agent(for: inspectedNeed, snapshot: snapshot)).font(.caption).lineLimit(1)
                }
                CompactText(text: inspectedNeed.prompt, title: "Request")
            }
            if let task = inspectedTask, ["approve_plan", "review", "merge_held"].contains(inspectedNeed.kind) {
                Section("Context") {
                    StatusLabel(status: task.workspaceStatus)
                    if inspectedNeed.kind == "merge_held" {
                        NavigationLink("Inspect merge") {
                            MergeDetailView(model: MergeDetailModel(key: task.key, session: session))
                        }
                        .frame(minHeight: 44)
                    } else {
                        NavigationLink(inspectedNeed.kind == "review" ? "Review work" : "Review plan") {
                            ApprovalDetailView(model: ApprovalDetailModel(key: task.key, session: session,
                                                                         isReview: inspectedNeed.kind == "review"))
                        }.frame(minHeight: 44)
                    }
                }
            }
            if !inspectedNeed.options.isEmpty {
                Section(inspectedNeed.kind == "permission" ? "Permission" : "Options") {
                    ForEach(inspectedNeed.options, id: \.optionId) { option in
                        if option.semantic == "open_terminal", option.action == nil {
                            ActionButton(title: option.label) { openTerminal(inspectedNeed.source) }
                        } else if option.action == "answer_need" {
                            ActionButton(title: option.label, pending: session.actions.isPending,
                                         role: option.semantic == "deny" ? .destructive : nil) {
                                guard let task = inspectedTask else { return }
                                do {
                                    let action = try RemoteAction.answer(option: option, need: inspectedNeed, task: task)
                                    Task { await session.submit(action, need: inspectedNeed) }
                                } catch { session.report(error) }
                            }.disabled(!session.canAct || changed)
                        } else { Text(option.label) }
                    }
                }
            }
            if inspectedNeed.textReply {
                Section("Reply") {
                    TextField("Write a reply", text: draft, axis: .vertical)
                        .lineLimit(2...6)
                        .disabled(session.actions.isPending)
                        .accessibilityIdentifier("need-reply-draft")
                    ActionButton(title: "Send reply", pending: session.actions.isPending) {
                        guard let task = inspectedTask else { return }
                        do {
                            let text = draft.wrappedValue
                            let action = try NeedActions.reply(text, need: inspectedNeed, task: task)
                            sentText = text
                            Task {
                                await session.submit(action, need: inspectedNeed)
                                session.clearVerifiedReply(need: inspectedNeed, sentText: text)
                            }
                        } catch { session.report(error) }
                    }
                    .disabled(!session.canAct || changed || draft.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("send-need-reply")
                }
            }
            if changed { Section { Text("This request changed. Refresh and read it again before answering.") } }
            DecisionFeedback(session: session, refreshed: {
                if let need = session.store.snapshot?.needs.first(where: { $0.key == inspectedNeed.key }) {
                    inspectedNeed = need
                    inspectedTask = session.store.snapshot?.tasks.first { $0.key == need.source }
                }
            }, lookedUp: {
                if let sentText { session.clearVerifiedReply(need: inspectedNeed, sentText: sentText) }
            })
        }
        .compactDetails()
        .navigationTitle(inspectedNeed.kind == "permission" ? "Permission" : "Needs you")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { alerts?.answering = inspectedNeed.source }
        .onDisappear { if alerts?.answering == inspectedNeed.source { alerts?.answering = nil } }
    }
}

struct DecisionConnectionWarning: View {
    let session: DecisionSession
    var body: some View {
        if session.store.connection != .connected {
            Section {
                ConnectionHeader(name: session.client.credential.name, state: session.store.connection,
                                 capturedAt: session.store.snapshot?.capturedAt)
            }
        }
    }
}

struct DecisionFeedback: View {
    let session: DecisionSession
    var refreshed: () -> Void = {}
    var lookedUp: () -> Void = {}
    var body: some View {
        Section {
            if let text = session.resultText { Text(text).accessibilityIdentifier("decision-result") }
            if session.ownsResult {
                Text("Request \(session.requestId ?? "")").font(.caption).textSelection(.enabled)
                ActionButton(title: "Check result") { Task { await session.lookup(); lookedUp() } }
                    .disabled(session.refreshing)
            }
            ActionButton(title: "Refresh", pending: session.refreshing) {
                Task { if await session.refresh() { refreshed() } }
            }.disabled(session.actions.isPending)
        }
    }
}
