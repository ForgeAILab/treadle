import SwiftTerm
import UIKit

/// SwiftTerm's parser uses this callback; UIKit human input uses send(data:).
final class RemoteTerminalView: TerminalView {
    private(set) var suppressedReplyBytes = 0
    var acceptsHumanInput = false {
        didSet { if !acceptsHumanInput { _ = resignFirstResponder() } }
    }
    var controlArmed = false
    var optionArmed = false
    /// System keyboard input while the key row's Ctrl or Opt is armed; the session applies them once.
    var onModifiedText: ((String) -> Void)?
    var onModifiedKey: ((String) -> Void)?
    var onPaste: ((String) -> Void)?
    var remoteSize: TerminalControl.Size?
    private var raisingKeyboard = false

    override var canBecomeFirstResponder: Bool { acceptsHumanInput && super.canBecomeFirstResponder }

    /// Only the Keyboard key raises the keyboard; SwiftTerm's own tap and long-press can't.
    override func becomeFirstResponder() -> Bool {
        guard raisingKeyboard || isFirstResponder else { return false }
        return super.becomeFirstResponder()
    }

    func raiseKeyboard() -> Bool {
        raisingKeyboard = true
        defer { raisingKeyboard = false }
        return becomeFirstResponder()
    }

    override func insertText(_ text: String) {
        guard acceptsHumanInput else { return }
        if controlArmed || optionArmed {
            onModifiedText?(text)
            return
        }
        if text.count > 1 && (text.contains("\n") || text.contains("\r")) {
            onPaste?(text)
            return
        }
        super.insertText(text)
    }

    override func deleteBackward() {
        guard acceptsHumanInput else { return }
        if controlArmed || optionArmed {
            onModifiedKey?("backspace")
            return
        }
        super.deleteBackward()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        guard acceptsHumanInput else { return }
        super.pressesBegan(presses, with: event)
    }

    override func paste(_ sender: Any?) {
        guard acceptsHumanInput, let text = UIPasteboard.general.string else { return }
        onPaste?(text)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        // Viewport layout must never replace the daemon's grid or reset its modes.
        if let remoteSize {
            let terminal = getTerminal()
            let dims = terminal.getDims()
            if dims.cols != remoteSize.cols || dims.rows != remoteSize.rows {
                terminal.resize(cols: remoteSize.cols, rows: remoteSize.rows)
            }
        }
    }

    override func send(source: Terminal, data: ArraySlice<UInt8>) {
        suppressedReplyBytes += data.count
    }
}
