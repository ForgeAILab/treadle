import SwiftUI
import UIKit

struct TerminalScreen: View {
    @State private var session: TerminalSession
    @State private var appeared = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.dismiss) private var dismiss

    init(client: RemoteClient, terminal: RemoteTerminal) {
        _session = State(initialValue: TerminalSession(client: client, terminal: terminal))
    }
    init(session: TerminalSession) { _session = State(initialValue: session) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 4) {
                TerminalStatusLabel(terminal: session.terminal, client: session.client)
                Text(connectionText).font(.subheadline)
                if session.terminal.savedScreen {
                    Text("Saved terminal. Typing may wake this agent.")
                        .font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk)
                }
                if let message = session.message {
                    Text(message).font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk)
                }
            }
            .padding(.horizontal, 16)

            Picker("Terminal mode", selection: Binding(get: { session.isTyping }, set: { type in
                if type { Task { await session.showKeyboard() } } else { session.watch() }
            })) {
                Text("Watch").tag(false)
                Text(session.takingControl ? "Taking control…" : "Type").tag(true)
            }
            .pickerStyle(.segmented)
            .disabled(!session.hasExport || session.takingControl)
            .padding(.horizontal, 16)
            .accessibilityHint("Type takes control from the Mac. Mac typing takes it back.")

            ZStack {
                TerminalSurface(session: session)
                    .accessibilityIdentifier("terminal.surface")
                if session.parserId == nil {
                    ContentUnavailableView {
                        MacLabel(session.connection == .revoked ? "Pair this Mac again" : "Terminal unavailable", .terminal)
                    } description: {
                        Text(session.connection == .connecting ? "Loading the terminal…" : connectionText)
                    } actions: {
                        if session.connection == .reconnecting {
                            Button("Reconnect") { session.reconnect() }.frame(minHeight: 44)
                        }
                    }
                }
            }
        }
        .navigationTitle(session.terminal.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { session.stop(); dismiss() } } }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if session.isTyping { accessory }
        }
        .alert("Paste multiple lines?", isPresented: Binding(get: { session.pendingPaste != nil }, set: { if !$0 { session.cancelPaste() } })) {
            Button("Cancel", role: .cancel) { session.cancelPaste() }
            Button("Paste") { session.confirmPaste() }
        } message: {
            Text("This can execute commands.\n\n" + String((session.pendingPaste ?? "").prefix(500)))
        }
        .onAppear {
            appeared = true; session.setTextSize(dynamicTypeSize.uiCategory)
            if scenePhase == .active { session.start() }
        }
        .onDisappear { appeared = false; session.stop() }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active && appeared { session.start() } else { session.stop() }
        }
        .onChange(of: dynamicTypeSize) { _, _ in
            session.setTextSize(dynamicTypeSize.uiCategory)
        }
    }

    private var connectionText: String {
        switch session.connection {
        case .stopped: "Terminal paused"
        case .connecting: "Connecting to Mac…"
        case .reconnecting: "Reconnecting to Mac…"
        case .revoked: "Access revoked"
        case .watching:
            session.isTyping ? "You have control" : "Watch · \(session.control.size.cols) × \(session.control.size.rows) · Pan or pinch to zoom"
        }
    }

    private var accessory: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 4) {
                key("Esc", name: "esc")
                Button { session.controlArmed.toggle() } label: {
                    Text(session.controlArmed ? "Ctrl ✓" : "Ctrl").padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
                }
                .accessibilityLabel("Control for next key")
                .accessibilityValue(session.controlArmed ? "On" : "Off")
                key("Tab", name: "tab")
                arrow(.arrowUp, name: "up", label: "Up arrow")
                arrow(.arrowDown, name: "down", label: "Down arrow")
                arrow(.arrowLeft, name: "left", label: "Left arrow")
                arrow(.arrowRight, name: "right", label: "Right arrow")
                Button("Paste") { session.renderer?.paste(nil) }.padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
            }
            .padding(.horizontal, 16)
        }
        .background(Color(uiColor: .secondarySystemBackground))
    }

    private func key(_ title: String, name: String) -> some View {
        Button(title) { session.accessoryKey(name) }.padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
    }
    private func arrow(_ icon: MacIcon, name: String, label: String) -> some View {
        Button { session.accessoryKey(name) } label: {
            MacIconView(icon).frame(minWidth: 44, minHeight: 44)
        }.accessibilityLabel(label)
    }
}

private struct TerminalSurface: UIViewRepresentable {
    let session: TerminalSession
    func makeUIView(context: Context) -> TerminalViewport { TerminalViewport(session: session) }
    func updateUIView(_ uiView: TerminalViewport, context: Context) {
        _ = session.parserId; _ = session.isTyping
        uiView.installRenderer()
    }
    static func dismantleUIView(_ uiView: TerminalViewport, coordinator: ()) { uiView.detach() }
}

final class TerminalViewport: UIScrollView, UIScrollViewDelegate {
    private weak var session: TerminalSession?
    private weak var terminalView: RemoteTerminalView?
    private var wasTyping = false

    init(session: TerminalSession) {
        self.session = session
        super.init(frame: .zero)
        delegate = self; minimumZoomScale = 0.5; maximumZoomScale = 3
        contentInsetAdjustmentBehavior = .never
        session.onLayout = { [weak self] in self?.installRenderer() }
        installRenderer()
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func installRenderer() {
        guard let session else { return }
        if terminalView !== session.renderer {
            terminalView?.removeFromSuperview()
            zoomScale = 1
            terminalView = session.renderer
            if let terminalView { addSubview(terminalView) }
        }
        guard let terminalView else { return }
        pinchGestureRecognizer?.isEnabled = !session.isTyping
        if session.isTyping && !wasTyping {
            setZoomScale(1, animated: false)
            setContentOffset(.zero, animated: false)
        }
        let size = terminalView.getOptimalFrameSize().size
        terminalView.bounds.size = size
        terminalView.center = CGPoint(x: size.width / 2, y: size.height / 2)
        contentSize = CGSize(width: size.width * zoomScale, height: size.height * zoomScale)
        // Only the Keyboard key raises the keyboard; losing control dismisses it.
        if !session.isTyping { _ = terminalView.resignFirstResponder() }
        wasTyping = session.isTyping
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let session, let terminalView else { return }
        let grid = terminalView.getTerminal().getDims()
        let size = terminalView.getOptimalFrameSize().size
        guard size.width > 0, size.height > 0, bounds.width > 0, bounds.height > 0 else { return }
        if session.isTyping {
            session.fit(cols: Int(bounds.width / (size.width / CGFloat(grid.cols))),
                        rows: Int(bounds.height / (size.height / CGFloat(grid.rows))))
        }
    }
    func viewForZooming(in scrollView: UIScrollView) -> UIView? { terminalView }
    override func scrollRectToVisible(_ rect: CGRect, animated: Bool) {
        guard session?.isTyping == true, let terminalView else {
            super.scrollRectToVisible(rect, animated: animated); return
        }
        let terminal = terminalView.getTerminal(), grid = terminal.getDims()
        let size = terminalView.getOptimalFrameSize().size, cursor = terminal.getCursorLocation()
        let cell = CGSize(width: size.width / CGFloat(grid.cols), height: size.height / CGFloat(grid.rows))
        super.scrollRectToVisible(CGRect(x: CGFloat(cursor.x) * cell.width, y: CGFloat(cursor.y) * cell.height,
                                         width: cell.width, height: cell.height), animated: animated)
    }
    func detach() {
        session?.onLayout = nil
        session?.stop()
        terminalView?.removeFromSuperview(); terminalView = nil
    }
}

private extension DynamicTypeSize {
    var uiCategory: UIContentSizeCategory {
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
