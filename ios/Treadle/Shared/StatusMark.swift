import SwiftUI

extension EnvironmentValues {
    @Entry var statusMarkSurface = Color(uiColor: .systemBackground)
}

struct StatusMark: View {
    enum Context: String, CaseIterable {
        case task = "Workspace / branch", defaultWorkspace = "Default workspace", agent = "Agent / Reviewer agent"
        case check = "Check", terminal = "Shell", run = "Run", project = "Project"
    }
    enum ColourRole: String { case accent, green, amber, red, muted, row, claude
        var ink: Color {
            switch self {
            case .accent: .accentColor
            case .green: TreadleTheme.green
            case .amber: TreadleTheme.amber
            case .red: .red
            case .muted: TreadleTheme.secondaryInk
            case .row: .primary
            case .claude: TreadleTheme.claude
            }
        }
    }
    let icon: MacIcon
    let colourRole: ColourRole
    let dot: ColourRole?
    let trailing: String?
    let mergedCheck: Bool

    init(task: RemoteTask) {
        let key = task.settled ? (task.workspaceStatus.merge.key == "merged" ? "settled_merged" : "settled_unmerged")
            : task.workspaceStatus.checkSlotWait == true && !["conflicts", "check_failed"].contains(task.workspaceStatus.key)
                ? "check_waiting" : task.workspaceStatus.key
        self.init(key: key, context: task.id == "root" ? .defaultWorkspace : .task)
    }
    init(status: WorkspaceStatus, context: Context = .task, cli: String? = nil) {
        let key = context == .task && status.checkSlotWait == true && !["conflicts", "check_failed"].contains(status.key)
            ? "check_waiting" : status.key
        self.init(key: key, context: context, cli: cli)
    }
    init(need: RemoteNeed, task: RemoteTask? = nil) {
        switch need.kind {
        case "reply", "permission", "selection", "unsupported", "approve_plan", "review",
             "no_plan", "stuck", "setup_failed", "blocked", "merge_held":
            if let task { self.init(task: task) }
            else { self.init(key: need.kind == "approve_plan" ? "plan_pending" : "waiting") }
        default: self.init(key: "unknown")
        }
    }
    init(check: RemoteTask.Check, workspaceStatus: WorkspaceStatus? = nil) {
        self.init(key: workspaceStatus?.checkSlotWait == true ? "waiting" : check.state, context: .check)
    }
    init(terminal: RemoteTerminal) {
        self.init(key: terminal.status, context: terminal.kind == "check" ? .check
                  : terminal.kind == "run" ? .run : terminal.kind == "agent" ? .agent : .terminal)
    }
    init(key: String, colour: String? = nil, context: Context = .task, cli: String? = nil) {
        var icon: MacIcon = switch context {
        case .task: .gitBranch
        case .defaultWorkspace: .house
        case .agent: .agent(cli)
        case .check, .terminal: .terminal
        case .run: .play
        case .project: .folder
        }
        var ink: ColourRole = [.check, .terminal, .run, .project, .agent].contains(context) ? .row : .muted
        if context == .agent {
            ink = icon == .claude ? .claude : icon == .hammer ? .green : icon == .terminal ? .muted : .row
        }
        var dot: ColourRole? = .muted
        var trailing: String?
        switch context {
        case .task, .defaultWorkspace:
            switch key {
            case "starting", "setting_up", "working", "reviewing", "fixing", "checking", "merging": dot = .green
            case "plan_pending": icon = .listChecks; ink = .amber; dot = .amber; trailing = "◐"
            case "waiting", "no_plan", "changes", "review_blocked", "awaiting_you", "held", "main_failing", "queue_stopped", "agent_error":
                ink = .amber; dot = .amber; trailing = "◐"
            case "retrying": trailing = "◐"
            case "stuck", "setup_failed", "blocked", "conflicts", "check_failed":
                ink = .amber; dot = .amber; trailing = "!"
            case "merged": icon = .gitMerge
            case "settled", "settled_unmerged": dot = nil
            case "settled_merged": icon = .gitMerge; dot = nil
            case "check_waiting": trailing = "clock"
            case "draft", "idle", "hibernated", "exited", "done", "workspace_wait", "review_queued", "ready", "merge_queued": break
            default: dot = nil
            }
        case .agent:
            switch key {
            case "starting", "setting_up", "working", "reviewing", "fixing", "checking", "running": dot = .green
            case "waiting", "no_plan", "plan_pending", "changes", "review_blocked", "awaiting_you", "retrying", "agent_error": dot = .amber; trailing = "◐"
            case "stuck", "setup_failed", "blocked": dot = .amber; trailing = "!"
            case "draft", "idle", "exited", "hibernated", "paused", "done": break
            default: dot = nil
            }
        case .terminal, .run:
            if ["working", "running", "starting"].contains(key) { dot = .green }
            else if !["idle", "exited"].contains(key) { dot = nil }
        case .check:
            switch key {
            case "working", "running": dot = .accent
            case "passed": dot = .green
            case "failed": dot = .red
            case "waiting", "queued", "idle": break
            default: dot = nil
            }
        case .project:
            switch key {
            case "working": dot = .green
            case "waiting": dot = .amber
            case "disconnected": dot = .red
            case "check_waiting": trailing = "clock"
            case "idle", "reconnecting": break
            default: dot = nil
            }
        }
        self.icon = icon; colourRole = ink; self.dot = dot; self.trailing = trailing
        mergedCheck = context == .task && key == "merged"
    }

    var body: some View {
        HStack(spacing: 4) { leading; trailingMark }.accessibilityHidden(true)
    }
    var leading: some View { StatusMarkIcon(mark: self) }
    /// The 24 pt row mark with an 8 pt badge dot; both scale with Dynamic Type.
    var large: some View { LargeStatusMarkIcon(mark: self) }
    var trailingMark: some View { attentionMark(font: .caption) }
    @ViewBuilder func attentionMark(font: Font) -> some View {
        if trailing == "clock" { MacIconView(.clock).foregroundStyle(TreadleTheme.secondaryInk) }
        else if let trailing { Text(trailing).font(font).foregroundStyle((dot ?? .amber).ink) }
    }
}

private struct StatusMarkIcon: View {
    let mark: StatusMark
    @Environment(\.statusMarkSurface) private var surface
    var body: some View {
        MacIconView(mark.icon).foregroundStyle(mark.colourRole.ink)
            .overlay(alignment: .bottomTrailing) {
                if let dot = mark.dot {
                    Circle().fill(dot.ink).frame(width: 6, height: 6)
                        .background(Circle().fill(surface).padding(-1.5))
                        .offset(x: 2, y: 2)
                }
            }
            .overlay(alignment: .topTrailing) {
                if mark.mergedCheck { MacIconView(.check).scaleEffect(0.55).offset(x: 6, y: -5) }
            }
            .accessibilityHidden(true)
    }
}

private struct LargeStatusMarkIcon: View {
    let mark: StatusMark
    @Environment(\.statusMarkSurface) private var surface
    @ScaledMetric(relativeTo: .body) private var size: CGFloat = 24
    @ScaledMetric(relativeTo: .body) private var dotSize: CGFloat = 8
    @ScaledMetric(relativeTo: .body) private var ring: CGFloat = 2
    var body: some View {
        mark.icon.image.resizable().scaledToFit().frame(width: size, height: size)
            .foregroundStyle(mark.colourRole.ink)
            .overlay(alignment: .bottomTrailing) {
                if let dot = mark.dot {
                    Circle().fill(dot.ink).frame(width: dotSize, height: dotSize)
                        .background(Circle().fill(surface).padding(-ring))
                        .offset(x: size / 6, y: size / 8)
                }
            }
            .overlay(alignment: .topTrailing) {
                if mark.mergedCheck {
                    MacIcon.check.image.resizable().scaledToFit().frame(width: size * 0.55, height: size * 0.55)
                        .offset(x: size * 0.4, y: -size * 0.35)
                }
            }
            .frame(width: size + 8, height: size + 8)
            .accessibilityHidden(true)
    }
}
