import Foundation
import XCTest
@testable import Treadle

final class WorkspaceStatusDecodingTests: XCTestCase {
    private struct StatusCases: Decodable {
        let cases: [Case]
        struct Case: Decodable {
            let name: String
            let workspaceStatus: WorkspaceStatus
        }
    }

    func testT267AgentStatusesDecodeIndependentlyOfWorkspaceMerge() throws {
        let fixtures = try MobileFixtures()
        let cases = try fixtures.decode(StatusCases.self, "status/merge-attention.json").cases
        XCTAssertEqual(cases.count, 8)
        for entry in cases {
            let agent = try XCTUnwrap(entry.workspaceStatus.agents.first { $0.task == "t42" }, entry.name)
            let own = try XCTUnwrap(agent.status, entry.name)
            XCTAssertTrue(["working", "checking", "idle"].contains(own.key), entry.name)
            XCTAssertEqual(own.name, agent.now, entry.name)
            XCTAssertEqual(own.colour, agent.colour, entry.name)
            XCTAssertEqual(own.merge.key, "none", entry.name)
            XCTAssertEqual(own.sourceTask, "t42", entry.name)
        }
        let conflicts = try XCTUnwrap(cases.first { $0.name == "conflicts" })
        XCTAssertEqual(conflicts.workspaceStatus.key, "conflicts")
        XCTAssertEqual(conflicts.workspaceStatus.agents.first?.status?.key, "idle")
    }

    func testCheckSlotWaitDecodesOnWorkspaceAndAgent() throws {
        let cases = try MobileFixtures().decode(StatusCases.self, "status/merge-attention.json").cases
        let waiting = try XCTUnwrap(cases.first { $0.name == "check_slot_wait" })
        XCTAssertEqual(waiting.workspaceStatus.checkSlotWait, true)
        XCTAssertEqual(waiting.workspaceStatus.agents.first?.status?.checkSlotWait, true)
        XCTAssertEqual(waiting.workspaceStatus.key, "checking")
        XCTAssertEqual(waiting.workspaceStatus.name, "Waiting for a check slot")
        let working = try XCTUnwrap(cases.first { $0.name == "working" })
        XCTAssertNil(working.workspaceStatus.checkSlotWait)
    }

    func testOlderPayloadsWithoutTheOptionalFieldsStillDecode() throws {
        let fixtures = try MobileFixtures()
        let data = try fixtures.data("status/merge-attention.json")
        let document = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let cases = try XCTUnwrap(document["cases"] as? [[String: Any]])
        var status = try XCTUnwrap(cases.first?["workspace_status"] as? [String: Any])
        var agents = try XCTUnwrap(status["agents"] as? [[String: Any]])
        for index in agents.indices { agents[index].removeValue(forKey: "status") }
        status["agents"] = agents
        status.removeValue(forKey: "check_slot_wait")
        let decoded = try Wire.decode(WorkspaceStatus.self, from: JSONSerialization.data(withJSONObject: status))
        XCTAssertEqual(decoded.key, "working")
        XCTAssertNil(decoded.checkSlotWait)
        XCTAssertEqual(decoded.agents.first?.now, "Working")
        XCTAssertNil(decoded.agents.first?.status)

        status["check_slot_wait"] = false
        let available = try Wire.decode(WorkspaceStatus.self, from: JSONSerialization.data(withJSONObject: status))
        XCTAssertEqual(available.checkSlotWait, false)
    }
}
