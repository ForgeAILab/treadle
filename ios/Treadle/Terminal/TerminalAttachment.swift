import ImageIO
import UIKit
import UniformTypeIdentifiers

struct TerminalAttachment: Identifiable, Sendable {
    static let maxBytes = 10 * 1024 * 1024
    static let maxCount = 4
    let id = UUID()
    let data: Data
    let contentType: String

    enum Failure: LocalizedError {
        case tooLarge, unreadable
        var errorDescription: String? {
            switch self {
            case .tooLarge: "Images must be 10 MB or smaller"
            case .unreadable: "This image couldn't be opened."
            }
        }
    }

    init(data: Data) throws {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let type = CGImageSourceGetType(source) else { throw Failure.unreadable }
        if type as String == UTType.png.identifier {
            guard data.count <= Self.maxBytes else { throw Failure.tooLarge }
            guard UIImage(data: data) != nil else { throw Failure.unreadable }
            self.data = data; contentType = "image/png"
        } else {
            guard let image = UIImage(data: data), let jpeg = image.jpegData(compressionQuality: 0.9) else {
                throw Failure.unreadable
            }
            guard jpeg.count <= Self.maxBytes else { throw Failure.tooLarge }
            self.data = jpeg; contentType = "image/jpeg"
        }
    }

    var sizeLabel: String {
        ByteCountFormatter.string(fromByteCount: Int64(data.count), countStyle: .file)
    }
}
