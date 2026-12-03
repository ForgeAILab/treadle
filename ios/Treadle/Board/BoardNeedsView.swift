import SwiftUI

struct BoardInboxView: View {
    let store: SnapshotStore
    let macName: String
    var sampleData = false
    var selectedWorkspace: EntityKey? = nil
    let open: (EntityKey) -> Void

    var body: some View {
        TimelineView(.everyMinute) { timeline in
            List {
                if sampleData { MacLabel("Sample data", .testTube) }
                if let snapshot = store.snapshot, snapshot.scope == .all {
                    let items = BoardCatalog(snapshot: snapshot).inbox
                    Section {
                        if items.isEmpty { LoadStateView(state: .empty("Nothing needs you")) }
                        ForEach(items) { item in
                            BoardInboxRow(item: item, now: timeline.date) { open(item.workspace) }
                                .listRowBackground(BoardSelectionBackground(selected: selectedWorkspace == item.workspace))
                                .accessibilityAddTraits(selectedWorkspace == item.workspace ? .isSelected : [])
                        }
                    } header: {
                        Text("All projects · oldest first").font(.footnote).textCase(nil)
                            .foregroundStyle(TreadleTheme.secondaryInk)
                    }
                } else { LoadStateView(state: .loading("Loading all projects…")) }
                if store.connection != .connected {
                    ConnectionHeader(name: macName, state: store.connection, capturedAt: store.snapshot?.capturedAt)
                    ActionButton(title: "Reconnect") { store.start(scope: .all) }
                }
            }
            .listStyle(.plain).environment(\.defaultMinListRowHeight, 44)
        }
        .navigationTitle("Needs you").navigationBarTitleDisplayMode(.inline)
        .refreshable { try? await BoardConnection.refresh(store) }
        .onAppear { if store.scope != .all { store.start(scope: .all) } }
    }
}

struct BoardInboxRow: View {
    let item: BoardInboxItem
    var now = Date()
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                HStack(alignment: .top, spacing: 12) {
                    StatusMark(need: item.need, task: item.task).large
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(item.name).font(.body.weight(.semibold)).lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            if let age = BoardAge.label(item.need.since, now: now, showsNow: false) {
                                Text(age).font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk)
                            }
                        }
                        Text(verbatim: CompactText.preview(item.need.prompt)).font(.subheadline).lineLimit(2)
                            .multilineTextAlignment(.leading)
                        Text(item.projectName).font(.footnote).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
                    }
                    .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
                }
                MacIconView(.chevronRight).foregroundStyle(Color(uiColor: .tertiaryLabel))
            }
            .foregroundStyle(Color.primary)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("need-\(item.need.projectId)-\(item.need.needId)")
        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
        .listRowSeparator(.hidden, edges: .top)
    }
}

struct BoardUnpairedView: View {
    var pair: (() -> Void)? = nil
    var body: some View {
        ContentUnavailableView {
            MacLabel("Pair a Mac", .monitor)
        } description: {
            Text("Pair with your Mac to see its workspaces and terminals.")
        } actions: {
            if let pair { Button("Pair a Mac", action: pair).frame(minHeight: 44) }
        }
    }
}
