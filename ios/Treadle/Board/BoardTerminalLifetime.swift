import Foundation

/// Keeps the same renderer and socket while the terminal moves between a column and a cover.
@MainActor final class BoardTerminalLifetime {
    struct Content: Sendable {
        let session: TerminalSession
        let input: TerminalInputModel
        let viewport: TerminalViewport
    }
    private var current: Content?

    deinit {
        if let current {
            Task { @MainActor in current.input.dictation.stop(); current.viewport.detach() }
        }
    }

    func content(client: RemoteClient, terminal: RemoteTerminal) -> Content {
        if let current, current.session.terminal.key == terminal.key,
           current.session.terminal.runId == terminal.runId,
           current.session.terminal.savedScreen == terminal.savedScreen { return current }
        stop()
        let session = TerminalSession(client: client, terminal: terminal)
        let content = Content(session: session, input: TerminalInputModel(session: session), viewport: TerminalViewport(session: session))
        current = content
        return content
    }

    func pause() {
        current?.input.dictation.stop()
        current?.session.stop()
    }

    func stop() {
        pause()
        current?.viewport.detach()
        current = nil
    }
}
