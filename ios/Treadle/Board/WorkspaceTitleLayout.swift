import SwiftUI

/// Reserve the workspace's natural width, up to 62%, before truncating its conversation title.
struct WorkspaceTitleLayout: Layout {
    private let spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let naturalWidth = subviews.reduce(spacing) { $0 + $1.sizeThatFits(.unspecified).width }
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? naturalWidth
        let sizes = sizes(width: width, subviews: subviews)
        return CGSize(width: width, height: sizes.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let sizes = sizes(width: bounds.width, subviews: subviews)
        var x = bounds.minX
        for (index, subview) in subviews.enumerated() {
            subview.place(at: CGPoint(x: x, y: bounds.minY), proposal: ProposedViewSize(sizes[index]))
            x += sizes[index].width + spacing
        }
    }

    private func sizes(width: CGFloat, subviews: Subviews) -> [CGSize] {
        guard subviews.count == 2 else { return subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: nil)) } }
        let nameWidth = min(subviews[0].sizeThatFits(.unspecified).width, max(0, width * 0.62))
        let titleWidth = max(0, width - nameWidth - spacing)
        return [subviews[0].sizeThatFits(ProposedViewSize(width: nameWidth, height: nil)),
                subviews[1].sizeThatFits(ProposedViewSize(width: titleWidth, height: nil))]
    }
}
