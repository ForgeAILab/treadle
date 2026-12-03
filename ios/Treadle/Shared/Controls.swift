import SwiftUI

enum TreadleTheme {
    static let secondaryInk = Color.primary.opacity(0.72)
    static let amber = adaptive(light: 0x9C6500, dark: 0xDEC184)
    static let green = adaptive(light: 0x2C763B, dark: 0xA1C181)
    static let claude = adaptive(light: 0xB74723, dark: 0xFF7043)

    private static func adaptive(light: UInt32, dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: CGFloat((rgb >> 16) & 255) / 255, green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }
}

struct TreadleRow<Trailing: View>: View {
    let title: String
    var subtitle: String? = nil
    var icon: MacIcon = .chevronRight
    var mark: StatusMark? = nil
    let action: () -> Void
    @ViewBuilder var trailing: () -> Trailing
    var body: some View {
        HStack(spacing: 8) {
            Button(action: action) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if let mark { mark.leading }
                    else { MacIconView(icon) }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title).font(.subheadline).lineLimit(1)
                        if let subtitle { Text(subtitle).font(.caption).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if let mark { mark.trailingMark }
                }
                .padding(.vertical, 4)
                .frame(minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            trailing().frame(minHeight: 44)
        }
        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
    }
}
extension TreadleRow where Trailing == EmptyView {
    init(title: String, subtitle: String? = nil, icon: MacIcon = .chevronRight, mark: StatusMark? = nil,
         action: @escaping () -> Void) {
        self.title = title; self.subtitle = subtitle; self.icon = icon; self.mark = mark
        self.action = action; trailing = { EmptyView() }
    }
}
struct StatusLabel: View {
    let name: String
    let detail: String
    let mark: StatusMark
    private var showsStatus = true
    private var showsDetail = false
    private var showsMark = true
    init(status: WorkspaceStatus, context: StatusMark.Context = .task, agent: String? = nil, showsDetail: Bool = false,
         showsMark: Bool = true) {
        let presentation = context == .agent
            ? status.agents.first(where: { $0.task == agent })?.status ?? status : status
        name = presentation.name; detail = presentation.detail; mark = StatusMark(status: presentation, context: context)
        showsStatus = context != .agent || !["ready", "merge_queued", "merging", "held", "conflicts", "check_failed", "merged", "settled"].contains(presentation.key)
        self.showsDetail = showsDetail
        self.showsMark = showsMark
    }
    init(check: RemoteTask.Check, workspaceStatus: WorkspaceStatus? = nil, showsCommand: Bool = true) {
        let state = workspaceStatus?.checkSlotWait == true ? workspaceStatus?.name ?? check.state : check.state
        name = showsCommand ? "\(check.command): \(state)" : state
        detail = ""; mark = StatusMark(check: check, workspaceStatus: workspaceStatus)
    }
    init(terminal: RemoteTerminal) {
        name = terminal.status; detail = ""; mark = StatusMark(terminal: terminal)
    }
    var body: some View {
        if showsStatus {
            HStack(spacing: 8) {
                if showsMark { mark.leading }
                Text(name).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if showsMark { mark.trailingMark }
            }
                .font(.caption)
                .accessibilityHint(showsDetail ? detail : "")
            if showsDetail { CompactText(text: detail, title: "Status") }
        }
    }
}
struct ConnectionHeader: View {
    let name: String
    let state: SnapshotStore.Connection
    var capturedAt: Int64? = nil
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(name).font(.subheadline)
            Text(message).font(.caption).foregroundStyle(TreadleTheme.secondaryInk)
            if state != .connected, let capturedAt {
                Text("Cached \(Date(timeIntervalSince1970: Double(capturedAt) / 1000), style: .relative) ago")
                    .font(.caption).foregroundStyle(TreadleTheme.secondaryInk)
            }
        }.accessibilityElement(children: .combine)
    }
    private var message: String { Self.message(state) }
    static func message(_ state: SnapshotStore.Connection) -> String {
        switch state {
        case .stopped: "Connection paused"
        case .connecting: "Connecting to Mac…"
        case .connected: "Connected"
        case .offline(let message), .pairingRequired(let message): message
        }
    }
    /// One line for a navigation bar: the connection state, then the Mac's name.
    static func line(_ state: SnapshotStore.Connection, name: String) -> String { "\(message(state)) · \(name)" }
}
/// A Mac icon at navigation bar size.
struct BarIcon: View {
    let icon: MacIcon
    @ScaledMetric(relativeTo: .body) private var size: CGFloat = 22
    init(_ icon: MacIcon) { self.icon = icon }
    var body: some View {
        icon.image.resizable().scaledToFit().frame(width: size, height: size).accessibilityHidden(true)
    }
}
struct ActionButton: View {
    let title: String
    var pending = false
    var role: ButtonRole? = nil
    let action: () -> Void
    var body: some View {
        Button(role: role, action: action) {
            HStack(spacing: 8) {
                if pending { ProgressView().accessibilityHidden(true) }
                Text(pending ? "\(title)…" : title)
            }.font(.subheadline).frame(minWidth: 44, minHeight: 44)
        }.disabled(pending)
    }
}
struct LoadStateView: View {
    enum State { case loading(String), empty(String), error(String) }
    let state: State
    var retry: (() -> Void)? = nil
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch state {
            case .loading(let message): HStack { ProgressView(); Text(message) }
            case .empty(let message): Text(message)
            case .error(let message): MacLabel(message, .triangleAlert)
            }
            if let retry { ActionButton(title: "Retry", action: retry) }
        }.font(.subheadline).padding(.vertical, 4).accessibilityElement(children: .contain)
    }
}
struct SecondaryPicker<Choice: Hashable>: View {
    let title: String
    let choices: [(Choice, String)]
    @Binding var selection: Choice
    var body: some View {
        Picker(title, selection: $selection) {
            ForEach(choices, id: \.0) { choice in Text(choice.1).tag(choice.0) }
        }.pickerStyle(.segmented).frame(minHeight: 44)
    }
}
