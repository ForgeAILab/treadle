import Foundation
import Observation
import SwiftTerm
import UIKit

struct TerminalControlEnvelope: Codable {
    let projectId: String
    let target: String
    let runId: String
    let control: TerminalControl
}

@MainActor enum TerminalResources {
    private(set) static var views = 0
    private(set) static var subscriptions = 0
    static weak var selected: TerminalSession?
    static func viewOpened() { views += 1 }
    static func viewClosed() { views -= 1 }
    static func socketOpened() { subscriptions += 1 }
    static func socketClosed() { subscriptions -= 1 }
}

@MainActor extension RemoteClient {
    func terminalRequest<T: Decodable>(_ type: T.Type, target: EntityKey, method: String,
                                      input: Data? = nil, control: Bool = true) async throws -> T {
        let path = control ? Self.base + ["terminals", target.id, "control"] : ["api", "terminals", target.id, "input"]
        let request = try origin.request(path, method: method, bearer: credential.token,
                                         project: target.projectId, body: input)
        return try Self.checked(type, reply: await transport.send(request, limit: 65536))
    }
}

@MainActor @Observable final class TerminalSession: NSObject, @preconcurrency TerminalViewDelegate {
    enum Connection: Equatable { case stopped, connecting, watching, reconnecting, revoked }
    enum MessageOutcome: Equatable { case sent, needsConfirmation, failed }
    private(set) var connection = Connection.stopped
    private(set) var isTyping = false
    private(set) var takingControl = false
    private(set) var hasExport = false
    private(set) var message: String?
    private(set) var parserId: UUID?
    private(set) var control: TerminalControl
    private(set) var runId: String
    private(set) var pendingPaste: String?
    var controlArmed = false { didSet { renderer?.controlArmed = controlArmed } }
    var optionArmed = false { didSet { renderer?.optionArmed = optionArmed } }
    let terminal: RemoteTerminal
    let client: RemoteClient
    @ObservationIgnored private(set) var renderer: RemoteTerminalView?
    @ObservationIgnored private var socket: (any RemoteSocket)?
    @ObservationIgnored private var loop: Task<Void, Never>?
    @ObservationIgnored private var drain: Task<Void, Never>?
    @ObservationIgnored private var idle: Task<Void, Never>?
    @ObservationIgnored private var resize: Task<Void, Never>?
    @ObservationIgnored private var release: Task<Void, Never>?
    @ObservationIgnored private var takeover: Task<Void, Never>?
    @ObservationIgnored private var accessoryPress: Task<Void, Never>?
    @ObservationIgnored private var releases = 0
    @ObservationIgnored private var inputQueue: [Command] = []
    @ObservationIgnored private var queuedBytes = 0
    @ObservationIgnored private var generation = UUID()
    @ObservationIgnored private var visible = false
    @ObservationIgnored private var lastHumanInput: Int64?
    @ObservationIgnored private var controlEvents = 0
    @ObservationIgnored private var textCategory: UIContentSizeCategory?
    @ObservationIgnored private let now: () -> Int64
    @ObservationIgnored private let retryDelay: (Int) -> Duration
    @ObservationIgnored var onLayout: (() -> Void)?
    private struct Empty: Decodable {}
    private struct Command {
        enum Payload { case keyboard(String), input(Data), arrows([String]) }
        let payload: Payload
        /// Called once with whether the Mac accepted the input; dropped or failed input reports false.
        var done: ((Bool) -> Void)?
        static func keyboard(_ text: String) -> Command { Command(payload: .keyboard(text)) }
        static func input(_ data: Data) -> Command { Command(payload: .input(data)) }
        var byteCount: Int {
            switch payload {
            case .keyboard(let value): value.utf8.count
            case .input(let value): value.count
            case .arrows(let keys): 10 + keys.reduce(0) { $0 + $1.utf8.count + 3 }
            }
        }
    }

    init(client: RemoteClient, terminal: RemoteTerminal,
         now: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) },
         retryDelay: @escaping (Int) -> Duration = { .milliseconds(Int64(Double(min(30_000, 500 * (1 << min($0, 6)))) * Double.random(in: 0.8...1))) }) {
        self.client = client; self.terminal = terminal; control = terminal.control; runId = terminal.runId
        self.now = now; self.retryDelay = retryDelay
        super.init()
    }

    func start() {
        guard !visible, connection != .revoked else { return }
        TerminalResources.selected?.stop()
        TerminalResources.selected = self
        visible = true
        let token = UUID(); generation = token
        connection = .connecting; message = nil
        loop = Task { [weak self] in
            guard let self else { return }
            await self.release?.value
            var attempt = 0
            while self.isCurrent(token) {
                do {
                    let state = try await self.client.terminalRequest(TerminalControlEnvelope.self, target: self.terminal.key, method: "GET")
                    guard self.isCurrent(token) else { return }
                    try self.validate(state)
                    self.runId = state.runId; self.control = state.control
                    let socket = try self.client.terminal(path: ["api", self.terminal.kind == "shell" ? "shells" : "tasks", self.terminal.id, "term"], project: self.terminal.projectId)
                    self.socket = socket; TerminalResources.socketOpened()
                    self.makeRenderer()
                    while self.isCurrent(token) {
                        let message = try await socket.receive()
                        guard self.isCurrent(token) else { return }
                        try self.receive(message)
                        if self.hasExport { attempt = 0 }
                    }
                } catch {
                    guard self.isCurrent(token) else { return }
                    self.teardown()
                    if let error = error as? CoreError, error == .revoked {
                        self.connection = .revoked; self.message = "Pair this Mac again."; self.visible = false
                        return
                    }
                    self.message = error.localizedDescription
                    self.connection = .reconnecting
                }
                do { try await Task.sleep(for: self.retryDelay(attempt)) } catch { return }
                attempt += 1
            }
        }
    }

    func stop() {
        let wasVisible = visible || socket != nil
        visible = false; generation = UUID()
        loop?.cancel(); loop = nil
        if wasVisible { beginRelease() }
        teardown()
        if connection != .revoked { connection = .stopped }
        if TerminalResources.selected === self { TerminalResources.selected = nil }
    }

    func revoke() {
        stop(); connection = .revoked; message = "Pair this Mac again."
    }

    func reconnect() {
        guard visible, connection != .revoked else { return }
        stop(); start()
    }

    func setTextSize(_ category: UIContentSizeCategory) {
        guard textCategory != category else { return }
        textCategory = category
        if visible { reconnect() }
    }

    private func isCurrent(_ token: UUID) -> Bool { visible && generation == token && !Task.isCancelled }

    private func validate(_ state: TerminalControlEnvelope) throws {
        guard state.projectId == terminal.projectId, state.target == terminal.id,
              state.control.size.cols > 0, state.control.size.rows > 0 else {
            throw CoreError.invalidIdentity
        }
    }

    private func makeRenderer() {
        let view = RemoteTerminalView(frame: CGRect(x: 0, y: 0, width: 320, height: 480))
        let traits = textCategory.map { UITraitCollection(preferredContentSizeCategory: $0) }
        view.font = .monospacedSystemFont(ofSize: UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits).pointSize, weight: .regular)
        view.autocorrectionType = .no; view.smartQuotesType = .no; view.smartDashesType = .no
        view.autocapitalizationType = .none; view.spellCheckingType = .no
        view.inputAccessoryView = nil; view.allowMouseReporting = false; view.linkReporting = .none
        view.terminalDelegate = self
        view.changeScrollback(10_000)
        view.remoteSize = control.size
        view.getTerminal().resize(cols: control.size.cols, rows: control.size.rows)
        view.onModifiedText = { [weak self] text in self?.modifiedText(text) }
        view.onModifiedKey = { [weak self] key in self?.modifiedKey(key) }
        view.onPaste = { [weak self] text in self?.requestPaste(text) }
        renderer = view; TerminalResources.viewOpened(); parserId = UUID()
        onLayout?()
    }

    private func teardown() {
        becomeWatcher()
        if let socket { socket.close(); self.socket = nil; TerminalResources.socketClosed() }
        if let renderer {
            renderer.terminalDelegate = nil
            renderer.onPaste = nil; renderer.onModifiedText = nil; renderer.onModifiedKey = nil
            renderer.updateUiClosed(); renderer.removeFromSuperview()
            self.renderer = nil; TerminalResources.viewClosed()
        }
        parserId = nil; hasExport = false; onLayout?()
    }

    private func becomeWatcher() {
        isTyping = false; takingControl = false; controlArmed = false; optionArmed = false; pendingPaste = nil
        renderer?.acceptsHumanInput = false
        idle?.cancel(); idle = nil; resize?.cancel(); resize = nil
        drain?.cancel(); drain = nil
        let dropped = inputQueue; inputQueue.removeAll(); queuedBytes = 0
        for command in dropped { command.done?(false) }
        lastHumanInput = nil; onLayout?()
    }

    private func beginRelease() {
        releases += 1
        let client = client, target = terminal.key, previous = release
        release = Task {
            await previous?.value
            _ = try? await client.terminalRequest(Empty.self, target: target, method: "DELETE")
        }
    }

    func watch() {
        becomeWatcher(); beginRelease()
    }

    /// Takes control for typing. A call while a takeover is in flight waits for that one.
    func takeControl() async {
        if let takeover { await takeover.value; return }
        guard visible, hasExport, socket != nil, !isTyping else { return }
        let task = Task { await self.acquire() }
        takeover = task
        await task.value
        takeover = nil
    }

    private func acquire() async {
        takingControl = true
        let token = generation
        let parser = parserId
        let released = releases
        await release?.value
        guard isCurrent(token), parserId == parser, hasExport, releases == released else { takingControl = false; return }
        let observedControlEvents = controlEvents
        do {
            let state = try await client.terminalRequest(TerminalControlEnvelope.self, target: terminal.key,
                                                        method: "POST", input: Data(#"{"mode":"type"}"#.utf8))
            guard isCurrent(token), parserId == parser else { return }
            // Control was given back (hide, watch) while the request was in flight.
            guard releases == released else { takingControl = false; beginRelease(); return }
            try validate(state)
            guard state.runId == runId else { reconnect(); return }
            if controlEvents == observedControlEvents { control = state.control }
            guard ownsControl else { throw CoreError.invalidResponse }
            isTyping = true; message = nil; takingControl = false
            renderer?.remoteSize = control.size
            renderer?.getTerminal().resize(cols: control.size.cols, rows: control.size.rows)
            renderer?.acceptsHumanInput = true
            humanInputAccepted(); onLayout?()
        } catch {
            guard isCurrent(token), parserId == parser else { return }
            takingControl = false; handleInputError(error)
        }
    }

    /// The Keyboard key: takes control when needed, then raises the system keyboard.
    func showKeyboard() async {
        if !isTyping { await takeControl() }
        guard isTyping else { return }
        _ = renderer?.raiseKeyboard()
    }

    /// Hiding the input area gives control back at once; without control there is nothing to release.
    func releaseForHide() {
        if isTyping || takingControl { watch() }
    }

    private var ownsControl: Bool {
        control.controller?.kind == "device" && control.controller?.deviceId == client.credential.deviceId
    }

    func applyControl(_ state: TerminalControlEnvelope) throws {
        try validate(state)
        guard state.runId == runId else { reconnect(); return }
        controlEvents += 1
        control = state.control
        if !ownsControl { becomeWatcher() }
        renderer?.remoteSize = state.control.size
        renderer?.getTerminal().resize(cols: state.control.size.cols, rows: state.control.size.rows)
        onLayout?()
    }

    private func receive(_ frame: SocketMessage) throws {
        switch frame {
        case .binary(let bytes):
            if !hasExport && bytes.count > 4 * 1024 * 1024 { throw CoreError.oversizedResponse }
            renderer?.feed(byteArray: Array(bytes)[...])
            hasExport = true; connection = .watching
        case .text(let text):
            struct Event: Decodable { let type: String }
            let data = Data(text.utf8)
            switch try Wire.decode(Event.self, from: data).type {
            case "control": try applyControl(Wire.decode(TerminalControlEnvelope.self, from: data))
            case "error":
                let error = try Wire.decode(RemoteFailure.self, from: data)
                handleInputError(error)
            default: throw CoreError.invalidResponse
            }
        }
    }

    private func handleInputError(_ error: any Error) {
        if let core = error as? CoreError, core == .revoked { revoke(); return }
        if let failure = error as? RemoteFailure, failure.error.code == "control_required" { becomeWatcher() }
        message = error.localizedDescription
    }

    func sendKeyboard(_ bytes: Data) {
        guard let text = String(data: bytes, encoding: .utf8) else { return }
        enqueue(.keyboard(text))
    }

    func sendKey(_ name: String) { sendKeys([name]) }

    private func sendKeys(_ names: [String], arrows: Bool = false) {
        if arrows { enqueue(Command(payload: .arrows(names))); return }
        struct Input: Encodable { let keys: [String] }
        guard let bytes = try? Wire.encode(Input(keys: names)) else { return }
        enqueue(.input(bytes))
    }

    /// Ctrl applies to Tab and arrows. Shift Tab preserves Ctrl; Opt sends Esc once before any key.
    func accessoryKey(_ name: String) {
        let ctrl = controlArmed && ["tab", "up", "down", "left", "right"].contains(name)
        let escape = optionArmed ? ["esc"] : []
        if name != "shift-tab" { controlArmed = false }
        optionArmed = false
        sendKeys(escape + [ctrl ? "ctrl-\(name)" : name], arrows: ["up", "down", "left", "right"].contains(name))
    }

    /// A key-row key: takes control first when the phone doesn't have it, then sends.
    func pressKey(_ name: String) async {
        await pressAccessoryKeys([name]).value
    }

    /// Reserves key order before a control takeover can suspend delivery.
    @discardableResult func pressAccessoryKeys(_ names: [String]) -> Task<Void, Never> {
        let previous = accessoryPress, token = generation, released = releases
        let task = Task { [weak self] in
            await previous?.value
            guard let self, self.isCurrent(token), self.releases == released else { return }
            if !self.isTyping { await self.takeControl() }
            guard self.isTyping, self.isCurrent(token), self.releases == released else { return }
            for name in names { self.accessoryKey(name) }
        }
        accessoryPress = task
        return task
    }

    /// The Paste key: takes control when needed, then pastes with the multi-line confirmation.
    func pasteClipboard() async {
        guard let text = UIPasteboard.general.string, !text.isEmpty else { return }
        if !isTyping { await takeControl() }
        guard isTyping else { return }
        requestPaste(text)
    }

    /// System keyboard text while Ctrl or Opt is armed. Ctrl makes a letter a control key; Opt sends Esc first.
    private func modifiedText(_ text: String) {
        let ctrl = controlArmed, escape = optionArmed
        controlArmed = false; optionArmed = false
        if ctrl {
            guard text.count == 1, let scalar = text.lowercased().unicodeScalars.first, (97...122).contains(scalar.value) else { return }
            sendKeys((escape ? ["esc"] : []) + ["ctrl-\(text.lowercased())"])
        } else if escape {
            enqueue(.keyboard("\u{1b}" + (text == "\n" ? "\r" : text)))
        }
    }

    /// A system keyboard key such as backspace while Ctrl or Opt is armed.
    private func modifiedKey(_ name: String) {
        let escape = optionArmed
        controlArmed = false; optionArmed = false
        sendKeys((escape ? ["esc"] : []) + [name])
    }

    /// Send: pastes the message and presses Return, taking control first; it counts as typing.
    /// A non-agent terminal needs `confirmed` for more than one line. Only a Mac-accepted send reports `.sent`.
    func sendMessage(_ text: String, images: [TerminalAttachment] = [], confirmed: Bool = false,
                     stillCurrent: () -> Bool = { true }, progress: (Int, Int) -> Void = { _, _ in }) async -> MessageOutcome {
        var text = text.trimmingCharacters(in: .newlines)
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { text = "" }
        guard !text.isEmpty || !images.isEmpty else { return .failed }
        guard images.count <= TerminalAttachment.maxCount, images.isEmpty || terminal.kind == "agent" else { return .failed }
        guard text.utf8.count <= 65536 else { message = "Message is larger than 64 KiB."; return .failed }
        if terminal.kind != "agent", !confirmed, text.contains(where: \.isNewline) { return .needsConfirmation }
        let token = generation, released = releases
        if !isTyping { await takeControl() }
        guard isTyping, isCurrent(token), releases == released, stillCurrent() else { return .failed }
        var paths: [String] = []
        for (index, image) in images.enumerated() {
            guard isTyping, isCurrent(token), releases == released, stillCurrent() else { return .failed }
            progress(index + 1, images.count)
            do {
                let path = try await client.uploadAttachment(image.data, contentType: image.contentType, target: terminal.key)
                guard isTyping, isCurrent(token), releases == released, stillCurrent() else { return .failed }
                paths.append(path); humanInputAccepted()
            } catch {
                handleInputError(error)
                return .failed
            }
        }
        if !paths.isEmpty { text = (text.isEmpty ? "" : text + "\n\n") + paths.joined(separator: "\n") }
        struct Input: Encodable { let text: String; let paste = true; let enter = true }
        guard let bytes = try? Wire.encode(Input(text: text)) else { return .failed }
        return await withCheckedContinuation { continuation in
            enqueue(Command(payload: .input(bytes)) { continuation.resume(returning: $0 ? .sent : .failed) })
        }
    }

    func requestPaste(_ text: String) {
        guard isTyping else { return }
        guard text.utf8.count <= 65536 else { message = "Paste is larger than 64 KiB."; return }
        if text.contains("\n") || text.contains("\r") { pendingPaste = text }
        else { sendPaste(text) }
    }

    func cancelPaste() { pendingPaste = nil }
    func confirmPaste() {
        guard let text = pendingPaste else { return }
        pendingPaste = nil; sendPaste(text)
    }
    private func sendPaste(_ text: String) {
        struct Input: Encodable { let text: String; let paste = true; let enter = false }
        guard let bytes = try? Wire.encode(Input(text: text)) else { return }
        enqueue(.input(bytes))
    }

    private func enqueue(_ command: Command) {
        expireIdle()
        guard visible, hasExport, isTyping, ownsControl, socket != nil else { command.done?(false); return }
        guard command.byteCount <= 65536, queuedBytes + command.byteCount <= 65536 else {
            message = "Input is larger than 64 KiB."; command.done?(false); return
        }
        if case .arrows(let keys) = command.payload,
           let last = inputQueue.last, case .arrows(let previous) = last.payload {
            inputQueue[inputQueue.count - 1] = Command(payload: .arrows(previous + keys))
            queuedBytes += command.byteCount - 10
        } else {
            inputQueue.append(command); queuedBytes += command.byteCount
        }
        guard drain == nil else { return }
        let token = generation
        let parser = parserId
        drain = Task { [weak self] in
            guard let self else { return }
            while self.isCurrent(token), self.parserId == parser, self.isTyping, !self.inputQueue.isEmpty {
                let command = self.inputQueue.removeFirst(); self.queuedBytes -= command.byteCount
                do {
                    switch command.payload {
                    case .keyboard(let text):
                        struct Input: Encodable { let type = "input"; let data: String }
                        let encoded = try Wire.encode(Input(data: text))
                        guard encoded.count <= 65536 else { throw CoreError.oversizedResponse }
                        try await self.socket?.sendText(String(decoding: encoded, as: UTF8.self))
                    case .input(let data):
                        _ = try await self.client.terminalRequest(Empty.self, target: self.terminal.key, method: "POST", input: data, control: false)
                    case .arrows(let keys):
                        struct Input: Encodable { let keys: [String] }
                        let data = try Wire.encode(Input(keys: keys))
                        _ = try await self.client.terminalRequest(Empty.self, target: self.terminal.key, method: "POST", input: data, control: false)
                    }
                    command.done?(true)
                    guard self.isCurrent(token), self.parserId == parser, self.isTyping else { return }
                    self.message = nil; self.humanInputAccepted()
                } catch {
                    command.done?(false)
                    guard self.isCurrent(token), self.parserId == parser else { return }
                    self.becomeWatcher(); self.beginRelease(); self.handleInputError(error)
                    return
                }
            }
            if self.generation == token && self.parserId == parser { self.drain = nil }
        }
    }

    private func humanInputAccepted() {
        lastHumanInput = now(); idle?.cancel()
        idle = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(60)) } catch { return }
            self?.expireIdle()
        }
    }

    func expireIdle() {
        if isTyping, let lastHumanInput, now() - lastHumanInput >= 60_000 {
            watch(); message = "Control released after 60 seconds without input."
        }
    }

    func fit(cols: Int, rows: Int) {
        resize?.cancel()
        guard isTyping, hasExport, cols > 0, rows > 0 else { return }
        let cols = min(300, max(20, cols)), rows = min(200, max(6, rows))
        guard cols != control.size.cols || rows != control.size.rows else { return }
        let token = generation
        let parser = parserId
        resize = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            guard let self, self.isCurrent(token), self.parserId == parser, self.isTyping else { return }
            struct Resize: Encodable { let type = "resize"; let cols: Int; let rows: Int }
            do {
                let data = try Wire.encode(Resize(cols: cols, rows: rows))
                try await self.socket?.sendText(String(decoding: data, as: UTF8.self))
            } catch { self.handleInputError(error) }
        }
    }

    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {}
    func setTerminalTitle(source: TerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    func send(source: TerminalView, data: ArraySlice<UInt8>) { sendKeyboard(Data(data)) }
    func scrolled(source: TerminalView, position: Double) {}
    func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
    func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {}
    func bell(source: TerminalView) {}
    func clipboardCopy(source: TerminalView, content: Data) {}
    func clipboardRead(source: TerminalView) -> Data? { nil }
}
