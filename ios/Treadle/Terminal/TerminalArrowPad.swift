import SwiftUI
import UIKit

struct TerminalArrowMotion {
    private var anchor = CGSize.zero
    private var position = CGSize.zero
    private var direction: String?
    private(set) var repeatAt: TimeInterval?

    mutating func move(to point: CGSize, at time: TimeInterval) -> [String] {
        guard point != position else { return [] }
        position = point
        var keys: [String] = []
        while true {
            let x = point.width - anchor.width, y = point.height - anchor.height
            guard max(abs(x), abs(y)) >= 16 else { break }
            if abs(x) >= abs(y) {
                keys.append(x > 0 ? "right" : "left")
                anchor.width += x > 0 ? 16 : -16
                anchor.height = point.height
            } else {
                keys.append(y > 0 ? "down" : "up")
                anchor.height += y > 0 ? 16 : -16
                anchor.width = point.width
            }
        }
        if let last = keys.last { direction = last }
        repeatAt = hypot(point.width, point.height) > 16 && direction != nil ? time + 0.4 : nil
        return keys
    }

    mutating func repeatKey(at time: TimeInterval) -> String? {
        guard let deadline = repeatAt, time + 0.000_001 >= deadline else { return nil }
        repeatAt = time + 0.1
        return direction
    }

    mutating func end() { self = Self() }
}

struct TerminalArrowPad: UIViewRepresentable {
    let session: TerminalSession
    let image: UIImage?
    let iconSize: CGFloat
    @Environment(\.isEnabled) private var enabled
    @Environment(\.scenePhase) private var scenePhase

    func makeUIView(context: Context) -> TerminalArrowPadView { TerminalArrowPadView() }
    func updateUIView(_ view: TerminalArrowPadView, context: Context) {
        view.icon.image = image?.withRenderingMode(.alwaysTemplate)
        view.iconSize = min(iconSize, 28)
        view.onKeys = { session.pressAccessoryKeys($0) }
        view.enabled = enabled && scenePhase == .active
    }
    static func dismantleUIView(_ view: TerminalArrowPadView, coordinator: ()) { view.end() }
}

@MainActor final class TerminalArrowPadView: UIView {
    let icon = UIImageView()
    var iconSize: CGFloat = 18 { didSet { setNeedsLayout() } }
    var onKeys: (([String]) -> Void)?
    var enabled = true {
        didSet {
            guard enabled != oldValue else { return }
            pan.isEnabled = enabled
            alpha = enabled ? 1 : 0.4
            accessibilityTraits = enabled ? .button : [.button, .notEnabled]
            if !enabled { end() }
        }
    }
    private var motion = TerminalArrowMotion()
    private var repeating: Task<Void, Never>?
    private lazy var pan = UIPanGestureRecognizer(target: self, action: #selector(drag))

    init() {
        super.init(frame: .zero)
        layer.cornerRadius = 12; layer.cornerCurve = .continuous; layer.borderWidth = 0.5
        backgroundColor = .secondarySystemBackground
        tintColor = .label
        icon.contentMode = .scaleAspectFit
        icon.isAccessibilityElement = false
        addSubview(icon)
        addGestureRecognizer(pan)
        isAccessibilityElement = true
        accessibilityIdentifier = "terminal-key-arrows"
        accessibilityLabel = "Arrow keys"
        accessibilityHint = "Drag in a direction"
        accessibilityTraits = .button
        accessibilityCustomActions = ["Up", "Down", "Left", "Right"].map { name in
            UIAccessibilityCustomAction(name: name) { [weak self] _ in
                guard let self, self.enabled else { return false }
                self.onKeys?([name.lowercased()])
                return true
            }
        }
        registerForTraitChanges([UITraitUserInterfaceStyle.self, UITraitAccessibilityContrast.self]) {
            (view: TerminalArrowPadView, _: UITraitCollection) in view.updateBorder()
        }
        updateBorder()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func layoutSubviews() {
        super.layoutSubviews()
        icon.frame = CGRect(x: (bounds.width - iconSize) / 2, y: (bounds.height - iconSize) / 2,
                            width: iconSize, height: iconSize)
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else { end(); return }
        var ancestor = superview
        while let view = ancestor {
            // The row can scroll from any other key; a drag starting here belongs to the pad.
            if let scroll = view as? UIScrollView { scroll.panGestureRecognizer.require(toFail: pan) }
            ancestor = view.superview
        }
        updateBorder()
    }

    private func updateBorder() { layer.borderColor = UIColor.separator.resolvedColor(with: traitCollection).cgColor }

    @objc private func drag(_ recognizer: UIPanGestureRecognizer) {
        switch recognizer.state {
        case .began, .changed:
            let point = recognizer.translation(in: self)
            let keys = motion.move(to: CGSize(width: point.x, height: point.y), at: CACurrentMediaTime())
            if !keys.isEmpty { onKeys?(keys) }
            backgroundColor = .systemGray4
            repeating?.cancel()
            repeating = Task { [weak self] in
                while let deadline = self?.motion.repeatAt {
                    do { try await Task.sleep(for: .seconds(max(0, deadline - CACurrentMediaTime()))) }
                    catch { return }
                    guard let self, !Task.isCancelled, self.window != nil, self.enabled else { return }
                    if let key = self.motion.repeatKey(at: CACurrentMediaTime()) { self.onKeys?([key]) }
                }
            }
        case .ended:
            let point = recognizer.translation(in: self)
            let keys = motion.move(to: CGSize(width: point.x, height: point.y), at: CACurrentMediaTime())
            if !keys.isEmpty { onKeys?(keys) }
            end()
        case .cancelled, .failed: end()
        default: break
        }
    }

    func end() {
        repeating?.cancel(); repeating = nil
        motion.end()
        backgroundColor = .secondarySystemBackground
    }
}
