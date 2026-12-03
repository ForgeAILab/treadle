import XCTest
@testable import Treadle

final class FoundationTests: XCTestCase {
    func testApplicationIdentity() {
        XCTAssertEqual(FoundationInfo.title, "Treadle")
    }
}
