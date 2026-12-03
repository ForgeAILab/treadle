import SwiftUI

struct PlanDocumentSection: View {
    @Bindable var model: ApprovalDetailModel

    var body: some View {
        Section("Plan document") {
            if model.loading {
                LoadStateView(state: .loading("Loading plan documents…"))
            } else if let error = model.error {
                LoadStateView(state: .error(error)) { Task { await model.load() } }
            } else if let document = model.selectedDocument {
                if model.documents.count > 1 {
                    Picker("Document", selection: Binding(get: { model.selectedDocument?.path ?? "" },
                                                          set: { model.selectedDocumentPath = $0 })) {
                        ForEach(model.documents) { document in
                            Text(model.documentName(document)).tag(document.path)
                        }
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("plan-document-picker")
                } else {
                    Text(document.shortName).font(.subheadline)
                }
                if let error = document.errorMessage {
                    LoadStateView(state: .error(error)) { Task { await model.load() } }
                } else if document.body.isEmpty {
                    LoadStateView(state: .empty("This document is empty."))
                } else {
                    PlanDocumentPreview(markdown: document.body, title: document.shortName)
                        .id(document.path)
                }
                if model.documents.contains(where: { $0.error != nil }) {
                    Text("Read every document before deciding. A document is unavailable.")
                        .font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk)
                }
            } else if model.detail != nil {
                LoadStateView(state: .empty("No plan documents were submitted."))
            }
        }
    }
}

struct PlanDocumentPreview: View {
    let markdown: String
    let title: String
    var body: some View {
        NavigationLink {
            ScrollView { PlanMarkdownView(markdown: markdown).padding(16) }
                .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
        } label: {
            Text(preview).font(.subheadline).foregroundStyle(.primary).lineLimit(3).truncationMode(.tail)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        }
        .accessibilityHint("Read full document")
        .accessibilityIdentifier("plan-document-preview")
    }
    private var preview: AttributedString {
        PlanMarkdownBlock.parse(CompactText.preview(markdown)).reduce(into: AttributedString()) { result, block in
            if !result.characters.isEmpty { result.append(AttributedString("\n")) }
            result.append(block.text)
        }
    }
}

struct PlanMarkdownBlock: Identifiable {
    let id: Int
    var text: AttributedString
    let heading: Int?
    let marker: String?
    let depth: Int
    let code: Bool
    let quote: Bool

    static func parse(_ markdown: String) -> [Self] {
        guard let parsed = try? AttributedString(markdown: markdown, options: .init(
            interpretedSyntax: .full, failurePolicy: .returnPartiallyParsedIfPossible)) else {
            return [Self(id: 0, text: AttributedString(markdown), heading: nil, marker: nil, depth: 0, code: false, quote: false)]
        }
        var blocks: [Self] = []
        for run in parsed.runs {
            let components = run.presentationIntent?.components ?? []
            let id = components.first?.identity ?? 0
            let text = AttributedString(parsed[run.range])
            if blocks.last?.id == id {
                blocks[blocks.count - 1].text.append(text)
                continue
            }
            var heading: Int?
            var ordinal: Int?
            var ordered: Bool?
            var depth = 0
            var code = false
            var quote = false
            for component in components {
                switch component.kind {
                case .header(let level): heading = level
                case .orderedList: if ordered == nil { ordered = true }; depth += 1
                case .unorderedList: if ordered == nil { ordered = false }; depth += 1
                case .listItem(let number): if ordinal == nil { ordinal = number }
                case .codeBlock: code = true
                case .blockQuote: quote = true
                default: break
                }
            }
            let marker = ordinal.map { ordered == true ? "\($0)." : "•" }
            blocks.append(Self(id: id, text: text, heading: heading, marker: marker,
                               depth: depth, code: code, quote: quote))
        }
        return blocks
    }
}

struct PlanMarkdownView: View {
    private let blocks: [PlanMarkdownBlock]
    init(markdown: String) { blocks = PlanMarkdownBlock.parse(markdown) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(blocks) { block in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if let marker = block.marker { Text(marker) }
                    Text(block.text)
                        .font(block.code ? .subheadline.monospaced() : block.heading == nil ? .subheadline : .subheadline.weight(.semibold))
                        .foregroundStyle(block.quote ? TreadleTheme.secondaryInk : Color.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(block.heading == nil ? [] : .isHeader)
                }
                .padding(.leading, CGFloat(min(max(block.depth - 1, 0), 3)) * 16)
                .padding(block.code ? 8 : 0)
                .background(block.code ? Color(uiColor: .secondarySystemBackground) : .clear)
            }
        }
        .font(.subheadline)
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier("plan-document-body")
    }
}
