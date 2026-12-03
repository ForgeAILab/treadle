import SwiftUI
import UIKit
import Observation
import PhotosUI

/// Message drafts per terminal, kept while the app runs. Forget Mac clears them.
@MainActor @Observable final class TerminalDrafts {
    static let shared = TerminalDrafts()
    private var texts: [EntityKey: String] = [:]
    private var attachments: [EntityKey: [TerminalAttachment]] = [:]
    private(set) var generation = UUID()
    subscript(key: EntityKey) -> String {
        get { texts[key] ?? "" }
        set { texts[key] = newValue.isEmpty ? nil : newValue }
    }
    func images(for key: EntityKey) -> [TerminalAttachment] { attachments[key] ?? [] }
    func setImages(_ images: [TerminalAttachment], for key: EntityKey) {
        attachments[key] = images.isEmpty ? nil : images
    }
    func clear() { texts.removeAll(); attachments.removeAll(); generation = UUID() }
}

/// The keys and message box under a live terminal: whether they show, the draft and Send.
@MainActor @Observable final class TerminalInputModel {
    static let hiddenKey = "terminal.inputHidden"
    let session: TerminalSession
    private(set) var hidden: Bool { didSet { defaults.set(hidden, forKey: Self.hiddenKey) } }
    var pendingSend: String?
    private(set) var sending = false
    private(set) var uploadProgress: String?
    private(set) var loadingImages = false
    /// A one-line message from the input area itself, such as why dictation is off.
    private(set) var notice: String?
    let dictation: TerminalDictation
    @ObservationIgnored private let defaults: UserDefaults

    init(session: TerminalSession, defaults: UserDefaults = .standard, dictation: TerminalDictation? = nil) {
        self.session = session; self.defaults = defaults
        self.dictation = dictation ?? TerminalDictation()
        hidden = defaults.bool(forKey: Self.hiddenKey)
    }

    var draft: String {
        get { TerminalDrafts.shared[session.terminal.key] }
        set { TerminalDrafts.shared[session.terminal.key] = newValue }
    }
    var images: [TerminalAttachment] { TerminalDrafts.shared.images(for: session.terminal.key) }
    var canAttach: Bool { session.terminal.kind == "agent" && images.count < TerminalAttachment.maxCount && !sending }

    @discardableResult func attach(_ data: Data) -> Bool {
        guard canAttach else { return false }
        do { return addImage(try TerminalAttachment(data: data)) }
        catch { notice = error.localizedDescription; return false }
    }
    @discardableResult func addImage(_ image: TerminalAttachment) -> Bool {
        guard canAttach else { return false }
        TerminalDrafts.shared.setImages(images + [image], for: session.terminal.key)
        return true
    }
    func removeImage(_ id: UUID) {
        guard !sending else { return }
        TerminalDrafts.shared.setImages(images.filter { $0.id != id }, for: session.terminal.key)
    }
    func imageError(_ error: any Error) { notice = error.localizedDescription }

    func importImages(_ loaders: [() async throws -> Data]) async {
        guard canAttach, !loadingImages else { return }
        loadingImages = true; notice = nil
        let generation = TerminalDrafts.shared.generation
        defer { loadingImages = false }
        for load in loaders {
            guard canAttach, generation == TerminalDrafts.shared.generation, !Task.isCancelled else { return }
            do {
                let data = try await load()
                let image = try await Task.detached(priority: .userInitiated) { try TerminalAttachment(data: data) }.value
                guard generation == TerminalDrafts.shared.generation, !Task.isCancelled else { return }
                addImage(image)
            } catch {
                guard generation == TerminalDrafts.shared.generation, !Task.isCancelled else { return }
                imageError(error)
            }
        }
    }

    /// Send is enabled for text or images while the terminal is live and no send is in flight.
    var canSend: Bool {
        !sending && !loadingImages && session.hasExport && (!draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !images.isEmpty)
    }

    /// Sends the draft and clears it once the Mac accepts it. Marks the send in flight at once,
    /// so a second tap can't send twice; a shell's multi-line message waits in `pendingSend`.
    @discardableResult func send() -> Task<Void, Never>? {
        dictation.stop()
        let text = draft
        guard canSend else { return nil }
        notice = nil; sending = true
        let images = images, generation = TerminalDrafts.shared.generation
        return Task { await deliver(text, images: images, generation: generation, confirmed: false) }
    }
    /// The confirmation's Send. Takes the pending text at once so the alert can close.
    @discardableResult func confirmSend() -> Task<Void, Never>? {
        guard let text = pendingSend else { return nil }
        pendingSend = nil; sending = true
        let generation = TerminalDrafts.shared.generation
        return Task { await deliver(text, images: [], generation: generation, confirmed: true) }
    }
    func cancelSend() { pendingSend = nil }

    private func deliver(_ text: String, images: [TerminalAttachment], generation: UUID, confirmed: Bool) async {
        defer { sending = false; uploadProgress = nil }
        switch await session.sendMessage(text, images: images, confirmed: confirmed,
                                        stillCurrent: { TerminalDrafts.shared.generation == generation },
                                        progress: { self.uploadProgress = "Uploading image \($0) of \($1)" }) {
        case .sent:
            guard TerminalDrafts.shared.generation == generation else { return }
            if draft == text { draft = "" }
            let sent = Set(images.map(\.id))
            TerminalDrafts.shared.setImages(self.images.filter { !sent.contains($0.id) }, for: session.terminal.key)
        case .needsConfirmation: pendingSend = text
        case .failed: break
        }
    }

    /// Hides the keys and message box, keeps the draft and gives control back at once.
    func hide() {
        hidden = true; notice = nil
        dictation.stop()
        session.releaseForHide()
    }

    /// The mic: a tap starts dictation into the draft, a second tap stops it. Nothing is sent.
    func dictate() async {
        notice = nil
        if dictation.recording { dictation.stop(); return }
        notice = await dictation.start(base: draft) { [weak self] text in self?.draft = text }
    }
    /// Shows them again without taking control.
    func show() { hidden = false }
}

/// The key row and message box under the terminal (Terminal.png).
struct TerminalInputArea: View {
    @Bindable var model: TerminalInputModel
    let workspaceName: String
    @State private var messageFocused = false
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var sendCircle: CGFloat = 36
    @ScaledMetric(relativeTo: .subheadline) private var keyIcon: CGFloat = 18
    @ScaledMetric(relativeTo: .subheadline) private var largeIcon: CGFloat = 20
    @ScaledMetric(relativeTo: .subheadline) private var chevron: CGFloat = 22
    @ScaledMetric(relativeTo: .body) private var messageFont: CGFloat = 17
    @State private var pickingImages = false
    @State private var selectedImages: [PhotosPickerItem] = []

    private var session: TerminalSession { model.session }
    private var live: Bool { session.hasExport && session.parserId != nil }
    private var messageIcon: CGFloat { min(largeIcon, 24) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let line = model.notice ?? (live ? session.message : nil) {
                Text(line)
                    .font(.caption).foregroundStyle(TreadleTheme.secondaryInk).lineLimit(1)
                    .padding(.horizontal, 16).padding(.top, 4)
                    .accessibilityIdentifier("terminal-input-message")
            }
            keyRow
            messageRow
        }
        .background(SwiftUI.Color(uiColor: .systemBackground))
        .photosPicker(isPresented: $pickingImages, selection: $selectedImages,
                      maxSelectionCount: max(1, TerminalAttachment.maxCount - model.images.count),
                      selectionBehavior: .ordered, matching: .images, preferredItemEncoding: .current)
        .task(id: selectedImages) {
            guard !selectedImages.isEmpty else { return }
            let items = selectedImages
            await model.importImages(items.map { item in
                {
                    guard let data = try await item.loadTransferable(type: Data.self) else {
                        throw TerminalAttachment.Failure.unreadable
                    }
                    return data
                }
            })
            selectedImages = []
        }
    }

    private var keyRow: some View {
        HStack(spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    key(.keyboard, size: largeIcon, label: "Type in the terminal", id: "keyboard") {
                        messageFocused = false
                        Task { await session.showKeyboard() }
                    }
                    key("Esc", label: "Escape", name: "esc")
                    key("⇧Tab", label: "Shift Tab", name: "shift-tab")
                    key("Tab", label: "Tab", name: "tab")
                    TerminalArrowPad(session: session, image: UIImage(named: MacIcon.move.asset), iconSize: largeIcon)
                        .frame(width: 44, height: 44)
                    key("^C", label: "Control C", name: "ctrl-c")
                    modifier("Ctrl", label: "Control for next key", id: "ctrl",
                             armed: Binding(get: { session.controlArmed }, set: { session.controlArmed = $0 }))
                    modifier("Opt", label: "Option for next key", id: "opt",
                             armed: Binding(get: { session.optionArmed }, set: { session.optionArmed = $0 }))
                    key(.cornerDownLeft, label: "Return", name: "enter")
                    key(.clipboardPaste, size: keyIcon, label: "Paste", id: "paste") {
                        Task { await session.pasteClipboard() }
                    }
                }
            }
            .accessibilityIdentifier("terminal-key-row")
            .disabled(!live)
            Button {
                messageFocused = false
                model.hide()
            } label: {
                icon(.chevronDown, size: chevron).foregroundStyle(TreadleTheme.secondaryInk)
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityLabel("Hide keys and message box")
            .accessibilityIdentifier("terminal-input-hide")
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
    }

    private var messageRow: some View {
        HStack(alignment: .bottom, spacing: 8) {
            if session.terminal.kind == "agent" {
                Button { pickingImages = true } label: {
                    icon(.imagePlus, size: messageIcon)
                }
                .buttonStyle(TerminalKeyStyle(round: true))
                .disabled(!model.canAttach || model.loadingImages)
                .accessibilityLabel("Add a photo")
                .accessibilityHint(model.images.count == TerminalAttachment.maxCount ? "Up to 4 images" : "Choose photos or screenshots")
                .accessibilityIdentifier("terminal-photo")
            }
            mic
            messageBox
        }
        .padding(.horizontal, 12).padding(.top, 4).padding(.bottom, 4)
    }

    private var messageBox: some View {
        let box = RoundedRectangle(cornerRadius: 22, style: .continuous)
        // Scales with Dynamic Type but stops growing so the largest sizes keep room for words.
        let circle = min(sendCircle, 52)
        return VStack(alignment: .leading, spacing: 0) {
            if !model.images.isEmpty { thumbnails }
            HStack(alignment: .bottom, spacing: 2) {
                TerminalMessageField(text: $model.draft,
                                     focused: Binding(get: { messageFocused }, set: { messageFocused = $0 }),
                                     placeholder: "Message \(workspaceName)", fontSize: messageFont,
                                     maxLines: typeSize.isAccessibilitySize ? 3 : 5,
                                     acceptsImages: session.terminal.kind == "agent", canAttach: model.canAttach && !model.loadingImages) { data in
                    Task { await model.importImages([{ data }]) }
                }
                .padding(.leading, 14).padding(.vertical, 10)
                .layoutPriority(1)
            Button { model.send() } label: {
                Group {
                    if model.sending || model.loadingImages { ProgressView().tint(.primary) }
                    else { icon(.arrowUp, size: circle * 5 / 9) }
                }
                    .foregroundStyle(model.canSend ? SwiftUI.Color.white : TreadleTheme.secondaryInk)
                    .frame(width: circle, height: circle)
                    .background(Circle().fill(model.canSend ? SwiftUI.Color.accentColor : SwiftUI.Color(uiColor: .tertiarySystemFill)))
                    .frame(width: circle + 8, height: circle + 8)
                    .contentShape(Rectangle())
            }
            .disabled(!model.canSend)
            .accessibilityLabel("Send")
            .accessibilityValue(model.uploadProgress ?? (model.sending ? "Sending" : (model.loadingImages ? "Loading images" : "")))
            .accessibilityIdentifier("terminal-send")
            }
        }
        .frame(minHeight: 44)
        .background(box.fill(SwiftUI.Color(uiColor: .secondarySystemBackground)))
        .overlay(box.strokeBorder(SwiftUI.Color(uiColor: .separator), lineWidth: 0.5))
    }

    private var thumbnails: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(model.images.enumerated()), id: \.element.id) { index, image in
                    ZStack(alignment: .topTrailing) {
                        if let preview = UIImage(data: image.data) {
                            Image(uiImage: preview).resizable().scaledToFill().frame(width: 52, height: 76)
                                .clipped().clipShape(RoundedRectangle(cornerRadius: 8))
                                .accessibilityLabel("Image \(index + 1) of \(model.images.count), \(image.sizeLabel)")
                                .accessibilityIdentifier("terminal-image-\(index + 1)")
                        }
                        Button { model.removeImage(image.id) } label: {
                            icon(.x, size: 14).foregroundStyle(SwiftUI.Color.primary)
                                .frame(width: 22, height: 22)
                                .background(Circle().fill(SwiftUI.Color(uiColor: .systemGray3)))
                                .frame(width: 44, height: 44).contentShape(Rectangle())
                        }
                        .offset(x: 19, y: -15)
                        .disabled(model.sending)
                        .accessibilityLabel("Remove image \(index + 1)")
                        .accessibilityIdentifier("terminal-remove-image-\(index + 1)")
                    }
                    .frame(width: 52, height: 76)
                    .padding(.trailing, 8)
                }
            }
            .padding(.leading, 14).padding(.trailing, 20).padding(.top, 16).padding(.bottom, 4)
        }
        .accessibilityIdentifier("terminal-images")
    }

    /// Disabled with its reason when permission is denied or there is no on-device recognizer;
    /// a tap on the dimmed button still shows that reason on the line above the keys.
    private var mic: some View {
        let dictation = model.dictation
        let reason = dictation.unavailable
        return ZStack {
            Button { Task { await model.dictate() } } label: { icon(.mic, size: messageIcon) }
                .buttonStyle(TerminalKeyStyle(selected: dictation.recording, round: true))
                .disabled(reason != nil)
                .accessibilityLabel(dictation.recording ? "Stop dictation" : "Dictate")
                .accessibilityValue(dictation.recording ? "Recording" : "")
                .accessibilityHint(reason ?? (dictation.recording ? "Stops listening."
                                              : "Adds what you say to the message on this device. It isn't sent."))
                .accessibilityIdentifier("terminal-dictate")
            if reason != nil {
                SwiftUI.Color.clear.contentShape(Circle())
                    .onTapGesture { Task { await model.dictate() } }
                    .accessibilityHidden(true)
            }
        }
        .fixedSize()
    }

    private func key(_ title: String, label: String, name: String) -> some View {
        Button { Task { await session.pressKey(name) } } label: {
            Text(title).font(.subheadline.weight(.medium)).fixedSize().padding(.horizontal, 11)
        }
        .buttonStyle(TerminalKeyStyle())
        .accessibilityLabel(label).accessibilityIdentifier("terminal-key-\(name)")
    }
    private func key(_ glyph: MacIcon, label: String, name: String) -> some View {
        key(glyph, size: keyIcon, label: label, id: name) { Task { await session.pressKey(name) } }
    }
    private func key(_ glyph: MacIcon, size: CGFloat, label: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { icon(glyph, size: size) }
            .buttonStyle(TerminalKeyStyle())
            .accessibilityLabel(label).accessibilityIdentifier("terminal-key-\(id)")
    }
    private func modifier(_ title: String, label: String, id: String, armed: Binding<Bool>) -> some View {
        Button { armed.wrappedValue.toggle() } label: {
            Text(title).font(.subheadline.weight(.medium)).fixedSize().padding(.horizontal, 11)
        }
        .buttonStyle(TerminalKeyStyle(selected: armed.wrappedValue))
        .accessibilityLabel(label)
        .accessibilityValue(armed.wrappedValue ? "On" : "Off")
        .accessibilityAddTraits(armed.wrappedValue ? .isSelected : [])
        .accessibilityIdentifier("terminal-key-\(id)")
    }
    private func icon(_ glyph: MacIcon, size: CGFloat) -> some View {
        glyph.image.resizable().scaledToFit().frame(width: size, height: size).accessibilityHidden(true)
    }
}

/// The round chevron-up button that brings the input area back (TerminalHidden.png).
struct TerminalInputShowButton: View {
    let model: TerminalInputModel
    @ScaledMetric(relativeTo: .subheadline) private var chevron: CGFloat = 22
    var body: some View {
        Button { model.show() } label: {
            MacIcon.chevronUp.image.resizable().scaledToFit().frame(width: chevron, height: chevron)
                .accessibilityHidden(true)
        }
        .buttonStyle(TerminalKeyStyle(round: true))
        .accessibilityLabel("Show keys and message box")
        .accessibilityIdentifier("terminal-input-show")
    }
}

/// A flat key: secondary surface with a hairline border, inverted while a modifier is armed.
struct TerminalKeyStyle: ButtonStyle {
    var selected = false
    var round = false
    func makeBody(configuration: Configuration) -> some View {
        KeyFace(configuration: configuration, selected: selected, round: round)
    }
    private struct KeyFace: View {
        let configuration: ButtonStyleConfiguration
        let selected: Bool
        let round: Bool
        @Environment(\.isEnabled) private var enabled
        var body: some View {
            // A large radius clamps to a circle for the round show button.
            let shape = RoundedRectangle(cornerRadius: round ? 1000 : 12, style: round ? .circular : .continuous)
            configuration.label
                .foregroundStyle(selected ? SwiftUI.Color(uiColor: .systemBackground) : SwiftUI.Color.primary)
                .frame(minWidth: 44, minHeight: 44)
                .background(shape.fill(fill))
                .overlay(shape.strokeBorder(SwiftUI.Color(uiColor: .separator), lineWidth: 0.5))
                .contentShape(shape)
                .opacity(enabled ? 1 : 0.4)
        }
        private var fill: SwiftUI.Color {
            if selected { return configuration.isPressed ? SwiftUI.Color.primary.opacity(0.72) : .primary }
            return SwiftUI.Color(uiColor: configuration.isPressed ? .systemGray4 : .secondarySystemBackground)
        }
    }
}
