import SwiftUI
import UIKit
import SwiftTerm

struct BoardTerminalContent: View {
    @State private var session: TerminalSession
    @State private var input: TerminalInputModel
    @State private var appeared = false
    let savedScreen: Bool
    let workspaceName: String
    private var retainedViewport: TerminalViewport? = nil
    @Environment(\.scenePhase) private var phase
    @Environment(\.dynamicTypeSize) private var typeSize

    init(client: RemoteClient, terminal: RemoteTerminal, workspaceName: String? = nil) {
        self.init(session: TerminalSession(client: client, terminal: terminal), savedScreen: terminal.savedScreen,
                  workspaceName: workspaceName)
    }
    init(session: TerminalSession, savedScreen: Bool, workspaceName: String? = nil) {
        _session = State(initialValue: session); _input = State(initialValue: TerminalInputModel(session: session))
        self.savedScreen = savedScreen; self.workspaceName = workspaceName ?? session.terminal.title
    }

    init(content: BoardTerminalLifetime.Content, savedScreen: Bool, workspaceName: String) {
        _session = State(initialValue: content.session); _input = State(initialValue: content.input)
        self.savedScreen = savedScreen; self.workspaceName = workspaceName
        retainedViewport = content.viewport
    }

    var body: some View {
        VStack(spacing: 0) {
            // A saved screen says why it has no keys or message box; live terminals show status in the header.
            if savedScreen {
                VStack(alignment: .leading, spacing: 4) {
                    MacLabel("Saved screen", .clock)
                    Text("Read-only").foregroundStyle(TreadleTheme.secondaryInk)
                }
                .font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.bottom, 8)
            }
            ZStack(alignment: .bottomTrailing) {
                BoardTerminalSurface(session: session, retainedViewport: retainedViewport)
                    .accessibilityIdentifier("terminal.surface")
                    .accessibilityValue(savedScreen ? "Read-only" : session.isTyping ? "You have control" : "Watching")
                if session.parserId == nil {
                    ContentUnavailableView {
                        MacLabel(savedScreen ? "Saved screen unavailable" : "Terminal unavailable", .terminal)
                    } description: {
                        Text(session.message ?? connectionText)
                    } actions: {
                        if session.connection == .reconnecting {
                            Button("Reconnect") { session.reconnect() }.frame(minHeight: 44)
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                if !savedScreen && input.hidden {
                    TerminalInputShowButton(model: input).padding(.trailing, 12).padding(.bottom, 8)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            // Under the home indicator when hidden, never under the navigation bar's title.
            .background(terminalBackground, ignoresSafeAreaEdges: .bottom)
            if !savedScreen && !input.hidden {
                TerminalInputArea(model: input, workspaceName: workspaceName)
            }
        }
        // One confirmation for a multi-line paste and for a shell's multi-line Send. Each button settles
        // the pending text itself, so the order of action and dismissal doesn't matter.
        .alert("Paste multiple lines?", isPresented: Binding(get: { session.pendingPaste != nil || input.pendingSend != nil },
                                                             set: { _ in })) {
            Button("Cancel", role: .cancel) { session.cancelPaste(); input.cancelSend() }
            if input.pendingSend != nil {
                Button("Send") { input.confirmSend() }
            } else {
                Button("Paste") { session.confirmPaste() }
            }
        } message: {
            Text("This can execute commands.\n\n" + String((input.pendingSend ?? session.pendingPaste ?? "").prefix(500)))
        }
        .onAppear {
            appeared = true; session.setTextSize(typeSize.boardContentSize)
            if !savedScreen { input.dictation.refresh() }
            if savedScreen { session.watch() }
            if phase == .active { session.start() }
        }
        .onDisappear {
            appeared = false; input.dictation.stop()
            if retainedViewport == nil { session.stop() }
        }
        .onChange(of: phase) { _, phase in
            if phase == .active && appeared { session.start(); input.dictation.refresh() }
            else { input.dictation.stop(); session.stop() }
        }
        .onChange(of: typeSize) { _, size in session.setTextSize(size.boardContentSize) }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in
            if appeared { session.renderer?.setNeedsDisplay() }
        }
    }

    private var connectionText: String {
        switch session.connection {
        case .stopped: "Terminal paused"
        case .connecting, .watching: "Connecting to Mac…"
        case .reconnecting: "Reconnecting to Mac…"
        case .revoked: "Access revoked"
        }
    }

    private var terminalBackground: SwiftUI.Color {
        guard let renderer = session.renderer else { return SwiftUI.Color(uiColor: .systemBackground) }
        return SwiftUI.Color(uiColor: renderer.layer.backgroundColor.map { UIColor(cgColor: $0) } ?? renderer.nativeBackgroundColor)
    }
}

/// The terminal viewport. Pan and pinch scroll and zoom it; taps never take control or raise the keyboard.
struct BoardTerminalSurface: UIViewRepresentable {
    let session: TerminalSession
    var retainedViewport: TerminalViewport? = nil
    func makeCoordinator() -> Bool { retainedViewport != nil }
    func makeUIView(context: Context) -> TerminalViewport { retainedViewport ?? TerminalViewport(session: session) }
    func updateUIView(_ view: TerminalViewport, context: Context) {
        _ = session.parserId; _ = session.isTyping
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("--fixtures"),
           ProcessInfo.processInfo.arguments.contains("--steady-terminal-cursor") {
            session.renderer?.getTerminal().setCursorStyle(.steadyBlock)
        }
        #endif
        view.installRenderer()
        session.renderer?.setNeedsDisplay()
    }
    static func dismantleUIView(_ view: TerminalViewport, coordinator: Bool) {
        if !coordinator { view.detach() }
    }
}

private extension DynamicTypeSize {
    var boardContentSize: UIContentSizeCategory {
        switch self {
        case .xSmall: .extraSmall
        case .small: .small
        case .medium: .medium
        case .large: .large
        case .xLarge: .extraLarge
        case .xxLarge: .extraExtraLarge
        case .xxxLarge: .extraExtraExtraLarge
        case .accessibility1: .accessibilityMedium
        case .accessibility2: .accessibilityLarge
        case .accessibility3: .accessibilityExtraLarge
        case .accessibility4: .accessibilityExtraExtraLarge
        case .accessibility5: .accessibilityExtraExtraExtraLarge
        @unknown default: .large
        }
    }
}
