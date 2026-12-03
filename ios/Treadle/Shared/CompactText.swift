import SwiftUI

struct CompactText: View {
    let text: String
    var title = "Text"
    var monospaced = false
    var source: BoardTextSource { .text(text) }

    var body: some View {
        NavigationLink {
            BoardTextView(source: source, monospaced: monospaced)
                .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
        } label: {
            Text(verbatim: Self.preview(text))
                .font(monospaced ? .subheadline.monospaced() : .subheadline)
                .foregroundStyle(.primary).lineLimit(3).truncationMode(.tail)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        }
        .accessibilityHint("Read full text")
    }

    static func preview(_ text: String) -> String {
        let end = text.index(text.startIndex, offsetBy: 512, limitedBy: text.endIndex) ?? text.endIndex
        return String(text[..<end]) + (end == text.endIndex ? "" : "…")
    }
}

extension View {
    func compactDetails() -> some View {
        font(.subheadline).environment(\.defaultMinListRowHeight, 44).listSectionSpacing(12)
            .environment(\.statusMarkSurface, Color(uiColor: .secondarySystemGroupedBackground))
    }
}
