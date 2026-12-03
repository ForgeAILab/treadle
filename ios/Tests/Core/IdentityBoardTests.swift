import XCTest
@testable import Treadle

@MainActor final class IdentityBoardTests: XCTestCase {
    func testIdentityChangeWithoutSnapshotExplainsPairingInsteadOfLoading() {
        XCTAssertEqual(BoardContentState(snapshot: nil, connection: .pairingRequired(CoreError.identityChanged.localizedDescription)),
                       .unavailable(CoreError.identityChanged.localizedDescription))
    }
    func testIdentityChangeKeepsTheCachedBoardReadOnly() throws {
        let snapshot = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        XCTAssertEqual(BoardContentState(snapshot: snapshot, connection: .pairingRequired(CoreError.identityChanged.localizedDescription)), .content(cached: true))
    }
}
