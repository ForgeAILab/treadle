import XCTest
@testable import Treadle

final class ChatTitleDecodingTests: XCTestCase {
    func testSnapshotDecodesChatTitleAndMissingTitle() throws {
        let snapshot = try MobileFixtures().decode(RemoteSnapshot.self, "snapshots/all-open.json")
        XCTAssertEqual(snapshot.tasks.first { $0.projectId == "1111222233334444" && $0.id == "t42" }?.chatTitle,
                       "Fix lease expiry")
        XCTAssertNil(snapshot.tasks.first { $0.id == "t43" }?.chatTitle)
    }

    func testOlderSnapshotWithoutChatTitlesAndExplicitNullDecode() throws {
        let fixtures = try MobileFixtures()
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: fixtures.data("snapshots/all-open.json")) as? [String: Any])
        json["tasks"] = (json["tasks"] as! [[String: Any]]).enumerated().map { index, original in
            var task = original
            task.removeValue(forKey: "chat_title")
            if index == 0 { task["chat_title"] = NSNull() }
            return task
        }
        let snapshot = try Wire.decode(RemoteSnapshot.self, from: JSONSerialization.data(withJSONObject: json))
        XCTAssertTrue(snapshot.tasks.allSatisfy { $0.chatTitle == nil })
    }
}
