import UIKit
import XCTest
@testable import Treadle

@MainActor final class IconAssetTests: XCTestCase {
    func testMacVectorsLoadAsTemplatesAndRetainNotices() throws {
        let catalog = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Treadle/Assets.xcassets")
        let assets = try FileManager.default.contentsOfDirectory(at: catalog, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "imageset" }
        XCTAssertGreaterThanOrEqual(assets.count, 39)
        let names = Set(assets.map { $0.deletingPathExtension().lastPathComponent })
        for icon in MacIcon.allCases { XCTAssertTrue(names.contains(icon.asset), icon.asset) }
        for icon in [MacIcon.keyboard, .mic, .clipboardPaste, .cornerDownLeft, .arrowUp, .chevronUp, .chevronDown, .move, .imagePlus, .x] {
            let svg = try String(contentsOf: catalog.appendingPathComponent("\(icon.asset).imageset/\(icon.rawValue).svg"), encoding: .utf8)
            XCTAssertTrue(svg.contains(#"stroke="currentColor""#), "\(icon.rawValue) is the unchanged Lucide vector")
        }
        for asset in assets {
            let image = try XCTUnwrap(UIImage(named: asset.deletingPathExtension().lastPathComponent))
            XCTAssertEqual(image.renderingMode, .alwaysTemplate, asset.lastPathComponent)
            XCTAssertGreaterThan(image.size.width, 0, asset.lastPathComponent)
            XCTAssertEqual(image.size.width, image.size.height, asset.lastPathComponent)
        }
        XCTAssertTrue(AcknowledgementsView.notice("Lucide").contains("ISC License"))
        XCTAssertTrue(AcknowledgementsView.notice("Lucide").contains("Cole Bemis"))
        XCTAssertTrue(AcknowledgementsView.notice("AgentLogos").contains("Copyright (c) 2025 opencode"))
        XCTAssertTrue(AcknowledgementsView.notice("AgentLogos").contains("Mario Zechner"))
    }

    func testSmallStatusInksHaveContrastInBothAppearances() {
        func luminance(_ color: UIColor, traits: UITraitCollection) -> Double {
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
            color.resolvedColor(with: traits).getRed(&r, green: &g, blue: &b, alpha: &a)
            let linear = [r, g, b].map { value in
                let v = Double(value)
                return v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
            }
            return zip(linear, [0.2126, 0.7152, 0.0722]).reduce(0) { $0 + $1.0 * $1.1 }
        }
        for style in [UIUserInterfaceStyle.light, .dark] {
            let traits = UITraitCollection(userInterfaceStyle: style)
            for background in [UIColor.systemBackground, .secondarySystemGroupedBackground] {
                let back = luminance(background, traits: traits)
                for color in [TreadleTheme.amber, TreadleTheme.green, TreadleTheme.claude] {
                    let ink = luminance(UIColor(color), traits: traits)
                    XCTAssertGreaterThanOrEqual((max(ink, back) + 0.05) / (min(ink, back) + 0.05), 4.5)
                }
            }
        }
    }
}
