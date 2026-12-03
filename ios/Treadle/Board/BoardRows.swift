import SwiftUI

enum BoardProgress {
    static func text(_ progress: Progress) -> String { "\(progress.done)/\(progress.total) steps" }
}

struct BoardWorkspaceRow: View {
    let item: BoardWorkspaceItem
    let summary: BoardWorkspaceSummary
    var now = Date()
    let action: () -> Void
    @ScaledMetric(relativeTo: .body) private var padding: CGFloat = 16

    var body: some View {
        let mark = StatusMark(task: item.task)
        let time = BoardAge.label(item.lastActivity, now: now)
        Button(action: action) {
            HStack(spacing: 12) {
                mark.large
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        workspaceTitle
                        if let time {
                            Text(time).font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk)
                        }
                    }
                    HStack(spacing: 5) {
                        mark.attentionMark(font: .subheadline)
                        Text("\(item.task.workspaceStatus.name) · \(item.projectName)")
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
                }
                .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
                MacIconView(.chevronRight).foregroundStyle(Color(uiColor: .tertiaryLabel))
            }
            .foregroundStyle(Color.primary)
            .padding(.vertical, padding)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(summary.needsYou ? "Needs you" : summary.unseen ? "Unseen attention" : "")
        .accessibilityIdentifier("board-task-\(item.task.projectId)-\(item.task.id)")
        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
        .listRowSeparator(.visible, edges: .bottom)
    }

    @ViewBuilder private var workspaceTitle: some View {
        if let title = item.task.chatTitle, !title.isEmpty {
            WorkspaceTitleLayout {
                Text(item.name).font(.body.weight(.semibold)).lineLimit(1)
                Text(title).font(.body).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            Text(item.name).font(.body.weight(.semibold)).lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct BoardAgentRow: View {
    let agent: RemoteTask
    let presentation: BoardAgentPresentation
    var indent: CGFloat = 0
    var client: RemoteClient? = nil
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 8) {
                AgentRowMark(key: agent.key, status: presentation.status, client: client,
                             revision: agent.context.runId ?? agent.context.taskRevision)
                VStack(alignment: .leading, spacing: 2) {
                    Text(presentation.name).font(.subheadline).lineLimit(1)
                        .foregroundStyle(["hibernated", "paused"].contains(presentation.status?.key ?? "") ? TreadleTheme.secondaryInk : .primary)
                    if let status = presentation.status { StatusLabel(status: status, context: .agent, agent: agent.id, showsMark: false) }
                }.frame(maxWidth: .infinity, alignment: .leading)
                StatusMark(key: presentation.status?.key ?? "unknown", context: .agent).trailingMark
            }
            .foregroundStyle(Color.primary).padding(.leading, indent)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityElement(children: .combine)
        .listRowInsets(EdgeInsets(top: 0, leading: 12, bottom: 0, trailing: 16))
        .accessibilityIdentifier("board-agent-\(agent.projectId)-\(agent.id)")
    }
}

struct BoardSnapshotNotice: View {
    let store: SnapshotStore
    var body: some View {
        if store.connection != .connected, let snapshot = store.snapshot {
            VStack(alignment: .leading, spacing: 4) {
                Text("Cached snapshot · not verified now").font(.subheadline)
                Text(Date(timeIntervalSince1970: Double(snapshot.capturedAt) / 1000), format: .dateTime.month().day().hour().minute())
                    .font(.caption)
            }.foregroundStyle(TreadleTheme.secondaryInk).accessibilityElement(children: .combine)
        }
    }
}

struct BoardSourceRow: View {
    let task: RemoteTask
    let catalog: BoardCatalog
    let navigate: (EntityKey) -> Void
    var body: some View {
        if let source = catalog.source(of: task) {
            if let agent = catalog.task(source) {
                TreadleRow(title: "From \(source.id)", subtitle: agent.title, icon: .terminal) { navigate(source) }
            } else { Text("Source \(source.id) is no longer in this snapshot.").font(.subheadline) }
        }
    }
}

struct BoardSteps: View {
    let steps: [RemoteTask.Step]
    var body: some View {
        if steps.isEmpty { Text("No steps") }
        ForEach(steps, id: \.id) { step in
            VStack(alignment: .leading, spacing: 4) {
                Text(step.title).font(.subheadline).lineLimit(2)
                Text("\(step.id) · \(step.status)").font(.caption).foregroundStyle(TreadleTheme.secondaryInk)
                let details = [step.summary, step.verification, step.note].compactMap { $0 }.joined(separator: "\n")
                if !details.isEmpty { CompactText(text: details, title: "Step \(step.id)") }
            }.padding(.vertical, 4)
        }
    }
}

#if DEBUG
struct BoardHarness: View {
    let store: SnapshotStore
    var client: RemoteClient? = nil
    var body: some View { BoardView(store: store, macName: "Fixture Mac", client: client, sampleData: true) }
}
#endif
