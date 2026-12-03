import SwiftTerm
import UIKit
import XCTest
@testable import Treadle

@MainActor final class TerminalSpikeTests: XCTestCase {
    private func line(_ terminal: Terminal, _ row: Int) -> String? {
        terminal.getLine(row: row)?.translateToString(trimRight: true, skipNullCellsFollowingWide: true,
                                                     characterProvider: { terminal.getCharacter(for: $0) })
    }
    private func contents(_ terminal: Terminal) -> String {
        var lines: [String] = []
        var index = 0
        while let row = terminal.getScrollInvariantLine(row: index) {
            lines.append(row.translateToString(trimRight: true, skipNullCellsFollowingWide: true,
                                               characterProvider: { terminal.getCharacter(for: $0) }))
            index += 1
        }
        return lines.joined(separator: "\n")
    }
    struct Capture: Decodable {
        let initial: Screen
        let final: Screen
        let framesBase64: [String]
        struct Screen: Decodable {
            let lines: [String]
            let size: TerminalControl.Size
            let cursor: Cursor
            struct Cursor: Decodable { let row: Int; let col: Int }
        }
    }

    func testRealDaemonExportAndLiveFrames() async throws {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "daemon-capture", withExtension: "json"))
        let capture = try Wire.decode(Capture.self, from: Data(contentsOf: url))
        let view = RemoteTerminalView(frame: CGRect(x: 0, y: 0, width: 390, height: 640))
        let terminal = view.getTerminal()
        terminal.resize(cols: capture.initial.size.cols, rows: capture.initial.size.rows)
        for (index, encoded) in capture.framesBase64.enumerated() {
            view.feed(byteArray: Array(try XCTUnwrap(Data(base64Encoded: encoded)))[...])
            if index == 0 {
                XCTAssertEqual(terminal.getCursorLocation().x, capture.initial.cursor.col)
                XCTAssertEqual(terminal.getCursorLocation().y, capture.initial.cursor.row)
                let text = contents(terminal)
                for line in capture.initial.lines { XCTAssertTrue(text.contains(line), line) }
            }
        }
        XCTAssertFalse(terminal.isCurrentBufferAlternate)
        XCTAssertEqual(terminal.getCursorLocation().x, capture.final.cursor.col)
        XCTAssertEqual(terminal.getCursorLocation().y, capture.final.cursor.row)
        XCTAssertTrue(contents(terminal).contains("LIVE café 界"))
        view.updateUiClosed()
    }

    func testFixtureScreenCapture() async throws {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "daemon-capture", withExtension: "json"))
        let capture = try Wire.decode(Capture.self, from: Data(contentsOf: url))
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.backgroundColor = .systemBackground
        let title = UILabel(frame: CGRect(x: 16, y: 64, width: 350, height: 44))
        title.text = "Terminal fixture"
        title.font = .preferredFont(forTextStyle: .largeTitle)
        controller.view.addSubview(title)
        let subtitle = UILabel(frame: CGRect(x: 16, y: 112, width: 350, height: 44))
        subtitle.text = "Watch · Disposable daemon · 120 × 36"
        subtitle.font = .preferredFont(forTextStyle: .subheadline)
        controller.view.addSubview(subtitle)
        let view = RemoteTerminalView(frame: CGRect(x: 16, y: 164, width: window.bounds.width - 32, height: window.bounds.height - 200))
        controller.view.addSubview(view)
        controller.view.layoutIfNeeded()
        view.layoutIfNeeded()
        view.getTerminal().resize(cols: 120, rows: 36)
        for encoded in capture.framesBase64 {
            view.feed(byteArray: Array(try XCTUnwrap(Data(base64Encoded: encoded)))[...])
        }
        try await Task.sleep(for: .seconds(1))
        let marker = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("terminal-capture-ready")
        try Data().write(to: marker)
        try await Task.sleep(for: .seconds(10))
        XCTAssertTrue(contents(view.getTerminal()).contains("LIVE café 界"))
        view.updateUiClosed()
        window.isHidden = true
    }

    func testC0ExportAndSplitUnicode() throws {
        let view = RemoteTerminalView(frame: CGRect(x: 0, y: 0, width: 320, height: 240))
        view.getTerminal().resize(cols: 20, rows: 6)
        let fixtures = try MobileFixtures()
        view.feed(byteArray: Array(try fixtures.data("terminal/export.vt"))[...])
        let terminal = view.getTerminal()
        XCTAssertEqual(line(terminal, 0), "Treadle")
        XCTAssertEqual(line(terminal, 1), "café 界")
        XCTAssertEqual(terminal.getCursorLocation().x, 2)
        XCTAssertEqual(terminal.getCursorLocation().y, 2)
        view.feed(byteArray: [0xe7][...])
        view.feed(byteArray: [0x95, 0x8c][...])
        XCTAssertEqual(line(terminal, 2), "$ 界")
        XCTAssertEqual(terminal.getCursorLocation().x, 4)
        view.feed(byteArray: Array(try fixtures.data("terminal/queries.vt"))[...])
        XCTAssertGreaterThan(view.suppressedReplyBytes, 0)
        view.updateUiClosed()
    }

    func testAlternateScreenAndScrollback() {
        let view = RemoteTerminalView(frame: CGRect(x: 0, y: 0, width: 320, height: 240))
        let terminal = view.getTerminal()
        terminal.resize(cols: 40, rows: 6)
        view.feed(text: "normal\u{1b}[?1049h\u{1b}[2J\u{1b}[HALT café 界\u{1b}[?1049l")
        XCTAssertFalse(terminal.isCurrentBufferAlternate)
        XCTAssertEqual(terminal.getLine(row: 0)?.translateToString(trimRight: true), "normal")
        for index in 0..<30 { view.feed(text: "\r\nline \(index)") }
        XCTAssertGreaterThan(terminal.getTopVisibleRow(), 0)
        XCTAssertTrue(String(decoding: terminal.getBufferAsData(), as: UTF8.self).contains("line 0"))
        view.updateUiClosed()
    }
}
