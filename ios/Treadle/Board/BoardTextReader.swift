import Foundation
import Observation
import SwiftUI

enum BoardTextSource: Equatable, Sendable {
    case text(String)
    case patch(String, path: String)
    case file(BoardFileSnapshot)

    func buffer() throws -> BoardTextBuffer {
        switch self {
        case .text(let text): return BoardTextBuffer(data: Data(text.utf8))
        case .patch(let patch, let path):
            guard let data = BoardPatch.file(path, in: patch) else { throw BoardTextError.noPatch }
            return BoardTextBuffer(data: data)
        case .file(let file):
            guard let text = file.text else { throw BoardTextError.nonText }
            return BoardTextBuffer(data: Data(text.utf8))
        }
    }
}

enum BoardTextError: LocalizedError {
    case noPatch, nonText
    var errorDescription: String? {
        switch self {
        case .noPatch: "No text diff is available for this file."
        case .nonText: "No text content is available for this file."
        }
    }
}

struct BoardTextLine: Identifiable, Sendable {
    let id: Int
    let number: Int
    let text: String
    let continued: Bool
}

struct BoardTextPage: Sendable {
    let lines: [BoardTextLine]
    let offset: Int
    let nextLine: Int
    let continued: Bool
    let preparedOffMain: Bool
}

struct BoardTextBuffer: Sendable {
    static let pageBytes = 200 * 1024
    static let pageLines = 2_000
    static let lineBytes = 1_024
    let data: Data

    func page(offset: Int = 0, nextLine: Int = 1, continued: Bool = false) -> BoardTextPage {
        data.withUnsafeBytes { raw in
            let bytes = raw.bindMemory(to: UInt8.self)
            var cursor = offset, number = nextLine, continuation = continued
            var lines: [BoardTextLine] = []
            while cursor < bytes.count && lines.count < Self.pageLines {
                let budget = Self.pageBytes - (cursor - offset)
                guard budget >= 4 else { break }
                let start = cursor, limit = min(bytes.count, cursor + min(Self.lineBytes, budget))
                var end = start
                while end < limit && bytes[end] != 10 { end += 1 }
                // A long source line is split at UTF-8 scalar boundaries before it reaches Text.
                if end == limit && end < bytes.count {
                    while end > start && bytes[end] & 0xC0 == 0x80 { end -= 1 }
                }
                let newline = end < bytes.count && bytes[end] == 10 && end - start < budget
                guard end > start || newline else { break }
                let textEnd = newline && end > start && bytes[end - 1] == 13 ? end - 1 : end
                lines.append(BoardTextLine(id: start, number: number,
                    text: String(decoding: bytes[start..<textEnd], as: UTF8.self), continued: continuation))
                cursor = end + (newline ? 1 : 0)
                if newline { number += 1 }
                continuation = !newline && cursor < bytes.count
            }
            return BoardTextPage(lines: lines, offset: cursor, nextLine: number, continued: continuation,
                                 preparedOffMain: !Thread.isMainThread)
        }
    }
}

@MainActor @Observable final class BoardTextPager {
    private(set) var source: BoardTextSource?
    private(set) var lines: [BoardTextLine] = []
    private(set) var loadedBytes = 0
    private(set) var totalBytes = 0
    private(set) var loading = false
    private(set) var error: String?
    private(set) var preparedOffMain = false
    private var buffer: BoardTextBuffer?
    private var nextLine = 1
    private var continued = false
    private var generation = UUID()
    var hasMore: Bool { loadedBytes < totalBytes }

    func open(_ source: BoardTextSource) async {
        guard self.source != source || buffer == nil else { return }
        let token = UUID(); generation = token
        self.source = source; lines = []; loadedBytes = 0; totalBytes = 0; nextLine = 1; continued = false
        loading = true; error = nil; buffer = nil
        do {
            let (buffer, page) = try await Task.detached(priority: .userInitiated) {
                let buffer = try source.buffer()
                return (buffer, buffer.page())
            }.value
            guard generation == token, !Task.isCancelled else { return }
            self.buffer = buffer; totalBytes = buffer.data.count; apply(page)
        } catch {
            guard generation == token else { return }
            self.error = error.localizedDescription
        }
        if generation == token { loading = false }
    }

    func showMore() async {
        guard !loading, hasMore, let buffer else { return }
        let token = generation, offset = loadedBytes, number = nextLine, continuation = continued
        loading = true
        let page = await Task.detached(priority: .userInitiated) {
            buffer.page(offset: offset, nextLine: number, continued: continuation)
        }.value
        guard generation == token, !Task.isCancelled else { return }
        apply(page); loading = false
    }

    private func apply(_ page: BoardTextPage) {
        lines.append(contentsOf: page.lines); loadedBytes = page.offset
        nextLine = page.nextLine; continued = page.continued; preparedOffMain = page.preparedOffMain
    }
}

struct BoardTextView: View {
    let source: BoardTextSource
    @State private var pager: BoardTextPager
    var onLineAppear: ((Int) -> Void)? = nil
    let monospaced: Bool

    init(source: BoardTextSource, pager: BoardTextPager? = nil, monospaced: Bool = true, onLineAppear: ((Int) -> Void)? = nil) {
        self.source = source; self.onLineAppear = onLineAppear
        self.monospaced = monospaced
        _pager = State(initialValue: pager ?? BoardTextPager())
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 4) {
                ForEach(pager.lines) { line in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        if monospaced { Text(line.continued ? "·" : "\(line.number)")
                            .font(.caption.monospacedDigit()).foregroundStyle(TreadleTheme.secondaryInk)
                            .frame(minWidth: 44, alignment: .trailing).accessibilityHidden(true) }
                        Text(verbatim: line.text.isEmpty ? " " : line.text)
                            .font(monospaced ? .subheadline.monospaced() : .subheadline).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .onAppear { onLineAppear?(line.id) }
                }
                if let error = pager.error { Text(error).foregroundStyle(TreadleTheme.secondaryInk) }
                if pager.loading { ProgressView("Loading text…") }
                if !pager.loading && pager.error == nil && pager.totalBytes == 0 { Text("No text content") }
            }.padding(16)
        }
        .accessibilityIdentifier("board-text-reader")
        .safeAreaInset(edge: .bottom, spacing: 0) {
            HStack(spacing: 12) {
                Text("\(pager.loadedBytes.formatted()) of \(pager.totalBytes.formatted()) bytes")
                    .font(.caption).foregroundStyle(TreadleTheme.secondaryInk)
                    .accessibilityIdentifier("board-text-count")
                Spacer(minLength: 0)
                if pager.hasMore {
                    Button("Show more") { Task { await pager.showMore() } }
                        .disabled(pager.loading).frame(minHeight: 44).accessibilityIdentifier("board-text-more")
                }
            }.padding(.horizontal, 16).background(Color(uiColor: .systemBackground))
        }
        .task(id: source) { await pager.open(source) }
    }
}

enum BoardPatch {
    static func file(_ path: String, in patch: String) -> Data? {
        let data = Data(patch.utf8)
        return data.withUnsafeBytes { raw in
            let bytes = raw.bindMemory(to: UInt8.self)
            var cursor = 0, start = 0, matched = false, headers = true
            let quotedSuffix = " " + quote("b/" + path)
            while cursor < bytes.count {
                let lineStart = cursor
                while cursor < bytes.count && bytes[cursor] != 10 { cursor += 1 }
                let line = String(decoding: bytes[lineStart..<min(cursor, lineStart + 16_384)], as: UTF8.self)
                if line.hasPrefix("diff --git ") {
                    if matched { return Data(data[start..<lineStart]) }
                    start = lineStart; headers = true
                    matched = line.hasSuffix(" b/" + path) || line.hasSuffix(quotedSuffix)
                } else if headers {
                    if line.hasPrefix("@@") || line == "GIT binary patch" { headers = false }
                    for prefix in ["+++ ", "--- ", "rename to ", "rename from "] where line.hasPrefix(prefix) {
                        let value = unquote(String(line.dropFirst(prefix.count)))
                        if value == "/dev/null" { continue }
                        let candidate = prefix == "+++ " || prefix == "--- " ? String(value.dropFirst(2)) : value
                        if prefix == "+++ " || prefix == "rename to " { matched = candidate == path }
                        else if candidate == path { matched = true }
                    }
                }
                if cursor < bytes.count { cursor += 1 }
            }
            return matched ? Data(data[start..<data.count]) : nil
        }
    }

    private static func quote(_ path: String) -> String {
        var result = "\""
        for byte in path.utf8 {
            switch byte {
            case 34: result += "\\\""
            case 92: result += "\\\\"
            case 32...126: result.append(Character(UnicodeScalar(byte)))
            default: result += String(format: "\\%03o", byte)
            }
        }
        return result + "\""
    }

    private static func unquote(_ value: String) -> String {
        guard value.first == "\"" else { return String(value.prefix { $0 != "\t" }) }
        let bytes = Array(value.utf8)
        var output: [UInt8] = [], index = 1
        let escaped: [UInt8: UInt8] = [110: 10, 116: 9, 114: 13, 98: 8, 102: 12, 118: 11, 97: 7]
        while index < bytes.count && bytes[index] != 34 {
            if bytes[index] == 92 && index + 1 < bytes.count {
                index += 1
                if (48...55).contains(bytes[index]) {
                    var number = 0, count = 0
                    while index < bytes.count && count < 3 && (48...55).contains(bytes[index]) {
                        number = number * 8 + Int(bytes[index] - 48); index += 1; count += 1
                    }
                    output.append(UInt8(truncatingIfNeeded: number)); continue
                }
                output.append(escaped[bytes[index]] ?? bytes[index])
            } else { output.append(bytes[index]) }
            index += 1
        }
        return String(decoding: output, as: UTF8.self)
    }
}
