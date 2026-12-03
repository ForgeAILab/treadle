import UIKit
import UniformTypeIdentifiers
import XCTest
@testable import Treadle

@MainActor final class MessagePasteTests: XCTestCase {
    func testMessagePastePrefersTheCopiedPNGOverTextAndRespectsTheLimit() throws {
        let old = UIPasteboard.general.items
        defer { UIPasteboard.general.items = old }
        let image = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 3)).image { context in
            UIColor.blue.setFill(); context.fill(CGRect(x: 0, y: 0, width: 2, height: 3))
        }
        let png = try XCTUnwrap(image.pngData())
        UIPasteboard.general.items = [[UTType.png.identifier: png, UTType.utf8PlainText.identifier: "clipboard text"]]
        let field = MessageTextView()
        field.acceptsImages = true; field.canAttach = true; field.text = "Draft"
        var attached: [Data] = []
        field.attach = { attached.append($0) }
        field.paste(nil)
        XCTAssertEqual(attached, [png]); XCTAssertEqual(field.text, "Draft")
        field.canAttach = false
        XCTAssertFalse(field.canPerformAction(#selector(field.paste(_:)), withSender: nil))
        field.paste(nil)
        XCTAssertEqual(attached.count, 1); XCTAssertEqual(field.text, "Draft")
        field.acceptsImages = false
        XCTAssertEqual(field.pasteConfiguration?.acceptableTypeIdentifiers, [UTType.text.identifier])
    }

    func testImportPreservesSelectionOrderAndCannotRestoreForgottenImages() async throws {
        TerminalDrafts.shared.clear()
        defer { TerminalDrafts.shared.clear() }
        let fixture = try TerminalFixture()
        let model = TerminalInputModel(session: TerminalSession(client: try fixture.client(), terminal: fixture.terminal))
        func png(_ color: UIColor) throws -> Data {
            try XCTUnwrap(UIGraphicsImageRenderer(size: CGSize(width: 2, height: 3)).image { context in
                color.setFill(); context.fill(CGRect(x: 0, y: 0, width: 2, height: 3))
            }.pngData())
        }
        let first = try png(.red), second = try png(.blue)
        await model.importImages([{ first }, { second }])
        XCTAssertEqual(model.images.map(\.data), [first, second])
        await model.importImages([{ TerminalDrafts.shared.clear(); return first }])
        XCTAssertTrue(model.images.isEmpty)
        XCTAssertFalse(model.loadingImages)
    }
}
