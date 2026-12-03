import SwiftUI

enum MacIcon: String, CaseIterable {
    case gitBranch = "git-branch", house, gitMerge = "git-merge", listChecks = "list-checks"
    case terminal, play, folder, clock, triangleAlert = "triangle-alert", settings, circle
    case circleCheck = "circle-check", check, info, copy, fileText = "file-text", list, inbox, monitor
    case testTube = "test-tube-diagonal", chevronDown = "chevron-down", chevronRight = "chevron-right"
    case chevronLeft = "chevron-left", chevronUp = "chevron-up", arrowUp = "arrow-up"
    case arrowDown = "arrow-down", arrowLeft = "arrow-left", arrowRight = "arrow-right"
    case cornerDownLeft = "corner-down-left", layers, x, square, hammer
    case keyboard, mic, clipboardPaste = "clipboard-paste", move, imagePlus = "image-plus"
    case claude = "agent-claude", openai = "agent-openai", grok = "agent-grok", pi = "agent-pi"

    var asset: String { rawValue.hasPrefix("agent-") ? rawValue : "lucide-\(rawValue)" }
    var image: Image { Image(asset).renderingMode(.template) }
    static func agent(_ cli: String?) -> MacIcon {
        switch cli?.lowercased() {
        case "codex", "openai": .openai
        case "claude": .claude
        case "grok": .grok
        case "pi": .pi
        case "smith": .hammer
        default: .terminal
        }
    }
}

struct MacIconView: View {
    let icon: MacIcon
    @ScaledMetric(relativeTo: .caption) private var size = 14
    init(_ icon: MacIcon) { self.icon = icon }
    var body: some View {
        icon.image.resizable().scaledToFit().frame(width: size, height: size).accessibilityHidden(true)
    }
}

struct MacLabel: View {
    let title: String
    let icon: MacIcon
    init(_ title: String, _ icon: MacIcon) { self.title = title; self.icon = icon }
    var body: some View { Label { Text(title) } icon: { MacIconView(icon) } }
}

struct AgentRowMark: View {
    let key: EntityKey
    let status: WorkspaceStatus?
    let client: RemoteClient?
    var revision: String? = nil
    var state: String? = nil
    @State private var cli: String?
    var body: some View {
        StatusMark(key: status?.key ?? state ?? "unknown", context: .agent, cli: cli)
            .leading
            .task(id: "\(key.projectId)/\(key.id)/\(revision ?? "")") {
                cli = nil
                let identity = try? await Self.identity(key: key, client: client)
                guard !Task.isCancelled else { return }
                cli = identity
            }
    }
    private struct Identity: Decodable { let id: String; let agent: String? }
    static func identity(key: EntityKey, client: RemoteClient?) async throws -> String? {
        guard let client else { return nil }
        let identity = try await client.get(Identity.self, path: ["api", "tasks", key.id],
                                            project: key.projectId, limit: BoardWorkspaceReader.detailLimit)
        guard identity.id == key.id else { throw CoreError.invalidIdentity }
        return identity.agent
    }
}

struct TerminalStatusLabel: View {
    let terminal: RemoteTerminal
    let client: RemoteClient
    var body: some View {
        if terminal.kind == "agent" {
            HStack(spacing: 8) {
                AgentRowMark(key: terminal.key, status: nil, client: client,
                             revision: terminal.runId, state: terminal.status)
                Text(terminal.status).font(.caption)
                StatusMark(terminal: terminal).trailingMark
            }
        } else { StatusLabel(terminal: terminal) }
    }
}
