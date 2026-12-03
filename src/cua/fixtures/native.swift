import AppKit

final class RenameButton: NSButton {
    @objc func renameControl(_ sender: Any?) { title = "Renamed control" }
}

final class FixtureWindow: NSWindow {
    override func sendEvent(_ event: NSEvent) {
        if event.type == .leftMouseDown || event.type == .leftMouseUp {
            let line = "CUA fixture event \(event.type.rawValue) at \(event.locationInWindow), active=\(NSApp.isActive)\n"
            FileHandle.standardError.write(Data(line.utf8))
        }
        super.sendEvent(event)
    }
}

final class Canvas: NSView {
    let status: NSTextField
    var clicks = 0
    var scrolls = 0
    init(frame: NSRect, status: NSTextField) {
        self.status = status
        super.init(frame: frame)
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityLabel("Event canvas")
    }
    required init?(coder: NSCoder) { fatalError("No archived fixture views") }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.controlBackgroundColor.setFill()
        bounds.fill()
        ("Coordinate events" as NSString).draw(at: NSPoint(x: 12, y: 20), withAttributes: [.font: NSFont.systemFont(ofSize: 15), .foregroundColor: NSColor.labelColor])
    }
    override func mouseDown(with event: NSEvent) {
        clicks += 1
        status.stringValue = "Clicks \(clicks), scrolls \(scrolls)"
    }
    override func scrollWheel(with event: NSEvent) {
        scrolls += 1
        status.stringValue = "Clicks \(clicks), scrolls \(scrolls)"
    }
}

let app = NSApplication.shared
let cover = CommandLine.arguments.contains("--cover")
app.setActivationPolicy(cover ? .regular : .accessory)
let window = FixtureWindow(contentRect: NSRect(x: cover ? 300 : 200, y: cover ? 310 : 300, width: cover ? 280 : 520, height: cover ? 280 : 300),
                      styleMask: [.titled, .closable], backing: .buffered, defer: false)
window.title = cover ? "CUA Cover Fixture" : "CUA Background Fixture"
window.isReleasedWhenClosed = false
let content = window.contentView!
if cover {
    let label = NSTextField(labelWithString: "The target app stays behind this window.")
    label.frame = NSRect(x: 16, y: 70, width: 250, height: 70)
    content.addSubview(label)
    window.makeKeyAndOrderFront(nil)
    app.activate(ignoringOtherApps: true)
} else {
    let checkbox = NSButton(checkboxWithTitle: "Background toggle", target: nil, action: nil)
    checkbox.frame = NSRect(x: 20, y: 245, width: 230, height: 28)
    content.addSubview(checkbox)
    let rename = RenameButton(frame: NSRect(x: 280, y: 245, width: 220, height: 28))
    rename.title = "Rename control"
    rename.bezelStyle = .rounded
    rename.target = rename
    rename.action = #selector(RenameButton.renameControl(_:))
    content.addSubview(rename)
    let text = NSTextField(string: "initial")
    text.frame = NSRect(x: 20, y: 195, width: 450, height: 28)
    text.setAccessibilityLabel("Background text")
    content.addSubview(text)
    let status = NSTextField(labelWithString: "Clicks 0, scrolls 0")
    status.frame = NSRect(x: 20, y: 145, width: 450, height: 28)
    content.addSubview(status)
    let canvas = Canvas(frame: NSRect(x: 20, y: 40, width: 450, height: 80), status: status)
    content.addSubview(canvas)
    window.orderFrontRegardless()
}
app.run()
