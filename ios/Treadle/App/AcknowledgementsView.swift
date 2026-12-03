import SwiftUI

struct AcknowledgementsView: View {
    var body: some View {
        List {
            notice("SwiftTerm", resource: "SwiftTerm")
            notice("Lucide icons", resource: "Lucide")
            notice("Agent logos", resource: "AgentLogos")
        }
        .font(.subheadline)
        .navigationTitle("Acknowledgements")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func notice(_ title: String, resource: String) -> some View {
        NavigationLink(title) {
            ScrollView {
                Text(Self.notice(resource)).font(.subheadline).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(16)
            }
            .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
        }.frame(minHeight: 44)
    }

    static func notice(_ resource: String) -> String {
        guard let url = Bundle.main.url(forResource: resource, withExtension: "txt"),
              let text = try? String(contentsOf: url, encoding: .utf8) else { return "Notice unavailable" }
        return text
    }
}
