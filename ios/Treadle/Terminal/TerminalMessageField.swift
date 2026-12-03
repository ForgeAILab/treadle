import SwiftUI
import UIKit
import UniformTypeIdentifiers

struct TerminalMessageField: UIViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    let placeholder: String
    let fontSize: CGFloat
    let maxLines: Int
    let acceptsImages: Bool
    let canAttach: Bool
    let attach: (Data) -> Void

    func makeUIView(context: Context) -> MessageTextView {
        let view = MessageTextView()
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.delegate = context.coordinator
        view.accessibilityIdentifier = "terminal-message"
        return view
    }

    func updateUIView(_ view: MessageTextView, context: Context) {
        context.coordinator.parent = self
        if view.text != text { view.text = text }
        view.font = .systemFont(ofSize: fontSize)
        view.textColor = .label
        view.placeholder = placeholder
        view.accessibilityLabel = placeholder.replacingOccurrences(of: "Message ", with: "Message to ")
        view.acceptsImages = acceptsImages
        view.canAttach = canAttach
        view.attach = attach
        if focused, !view.isFirstResponder { view.becomeFirstResponder() }
        if !focused, view.isFirstResponder { view.resignFirstResponder() }
        view.updatePlaceholder()
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: MessageTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width > 0 else { return nil }
        let line = uiView.font?.lineHeight ?? fontSize
        let height = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return CGSize(width: width, height: min(max(height, line), line * CGFloat(maxLines)))
    }
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: TerminalMessageField
        init(_ parent: TerminalMessageField) { self.parent = parent }
        func textViewDidChange(_ textView: UITextView) {
            parent.text = textView.text
            (textView as? MessageTextView)?.updatePlaceholder()
        }
        func textViewDidBeginEditing(_ textView: UITextView) { parent.focused = true }
        func textViewDidEndEditing(_ textView: UITextView) { parent.focused = false }
    }
}

final class MessageTextView: UITextView {
    var acceptsImages = false {
        didSet {
            pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: acceptsImages
                ? [UTType.text.identifier, UTType.image.identifier] : [UTType.text.identifier])
        }
    }
    var canAttach = false
    var attach: ((Data) -> Void)?
    var placeholder = ""
    private let placeholderLabel = UILabel()

    @objc var accessibilityPlaceholderValue: String? { placeholder }

    override init(frame: CGRect, textContainer: NSTextContainer?) {
        super.init(frame: frame, textContainer: textContainer)
        placeholderLabel.textColor = UIColor(TreadleTheme.secondaryInk)
        placeholderLabel.isAccessibilityElement = false
        addSubview(placeholderLabel)
        pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.text.identifier])
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func updatePlaceholder() {
        placeholderLabel.text = placeholder
        placeholderLabel.font = font
        placeholderLabel.isHidden = !text.isEmpty
        setNeedsLayout()
    }
    override func layoutSubviews() {
        super.layoutSubviews()
        placeholderLabel.frame = CGRect(x: 0, y: 0, width: bounds.width, height: font?.lineHeight ?? 0)
    }
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if acceptsImages, action == #selector(paste(_:)), UIPasteboard.general.hasImages { return canAttach }
        return super.canPerformAction(action, withSender: sender)
    }
    override func paste(_ sender: Any?) {
        let clipboard = UIPasteboard.general
        if acceptsImages, clipboard.hasImages {
            guard canAttach else { return }
            let types = [UTType.png.identifier] + clipboard.types.filter { $0 != UTType.png.identifier }
            for type in types where UTType(type)?.conforms(to: .image) == true {
                if let data = clipboard.data(forPasteboardType: type) { attach?(data); return }
            }
            if let data = clipboard.image?.jpegData(compressionQuality: 0.9) { attach?(data) }
            return
        }
        super.paste(sender)
    }
}
