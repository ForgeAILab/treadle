import SwiftUI

struct BoardTerminalSearchRow: View {
    let item: BoardTerminalSearchItem
    let catalog: BoardCatalog
    let client: RemoteClient?
    let action: () -> Void
    @State private var cli: String?
    @ScaledMetric(relativeTo: .body) private var padding: CGFloat = 16
    @ScaledMetric(relativeTo: .body) private var iconSize: CGFloat = 24

    var body: some View {
        let terminal = item.terminal
        let status = catalog.terminalPresentation(terminal, in: item.workspace.key, cli: cli)
        Button(action: action) {
            HStack(spacing: 12) {
                status.mark.icon.image.resizable().scaledToFit().frame(width: iconSize, height: iconSize)
                    .foregroundStyle(status.mark.colourRole.ink)
                    .frame(width: iconSize + 8, height: iconSize + 8).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(terminal.title + (terminal.savedScreen ? " · Saved screen" : ""))
                        .font(.body.weight(.semibold)).lineLimit(1)
                    Text("\(status.name) · \(item.workspace.name) · \(item.workspace.projectName)")
                        .font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
                MacIconView(.chevronRight).foregroundStyle(Color(uiColor: .tertiaryLabel))
            }
            .foregroundStyle(Color.primary).padding(.vertical, padding)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityElement(children: .combine)
        .accessibilityIdentifier("board-search-terminal-\(terminal.projectId)-\(terminal.id)")
        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
        .listRowSeparator(.visible, edges: .bottom)
        .task(id: terminal.runId) {
            guard terminal.kind == "agent", let client else { return }
            cli = try? await AgentRowMark.identity(key: terminal.key, client: client)
        }
    }
}
