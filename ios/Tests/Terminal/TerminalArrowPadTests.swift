import UIKit
import XCTest
@testable import Treadle

final class TerminalArrowPadTests: XCTestCase {
    @MainActor func testVoiceOverActionsSendEachArrowAndDisabledPadDoesNothing() throws {
        let view = TerminalArrowPadView()
        var keys: [String] = []
        view.onKeys = { keys += $0 }
        XCTAssertEqual(view.accessibilityLabel, "Arrow keys")
        XCTAssertEqual(view.accessibilityHint, "Drag in a direction")
        let actions = try XCTUnwrap(view.accessibilityCustomActions)
        XCTAssertEqual(actions.map(\.name), ["Up", "Down", "Left", "Right"])
        for action in actions { XCTAssertTrue(try XCTUnwrap(action.actionHandler)(action)) }
        XCTAssertEqual(keys, ["up", "down", "left", "right"])
        view.enabled = false
        XCTAssertFalse(try XCTUnwrap(actions[0].actionHandler)(actions[0]))
        XCTAssertEqual(keys.count, 4)
    }

    func testFiftyPointsSendsThreeStepsAndTurningChangesDirection() {
        var motion = TerminalArrowMotion()
        XCTAssertEqual(motion.move(to: CGSize(width: 50, height: 0), at: 0), ["right", "right", "right"])
        XCTAssertEqual(motion.move(to: CGSize(width: 50, height: -34), at: 0.1), ["up", "up"])
        XCTAssertEqual(motion.move(to: CGSize(width: 50, height: -48), at: 0.2), ["up"])
        XCTAssertEqual(motion.move(to: CGSize(width: 18, height: -48), at: 0.3), ["left", "left"])
    }

    func testStrongerAxisWinsAndPartialStepsAccumulate() {
        var motion = TerminalArrowMotion()
        XCTAssertEqual(motion.move(to: CGSize(width: 15, height: 12), at: 0), [])
        XCTAssertEqual(motion.move(to: CGSize(width: 16, height: 14), at: 0.1), ["right"])
        XCTAssertEqual(motion.move(to: CGSize(width: 18, height: 31), at: 0.2), ["down"])
    }

    func testHoldWaitsFourTenthsThenRepeatsEveryTenth() {
        var motion = TerminalArrowMotion()
        XCTAssertEqual(motion.move(to: CGSize(width: 17, height: 0), at: 1), ["right"])
        XCTAssertNil(motion.repeatKey(at: 1.399))
        XCTAssertEqual(motion.repeatKey(at: 1.4), "right")
        XCTAssertNil(motion.repeatKey(at: 1.499))
        XCTAssertEqual(motion.repeatKey(at: 1.5), "right")
        XCTAssertEqual(motion.move(to: CGSize(width: 17, height: -17), at: 1.55), ["up"])
        XCTAssertNil(motion.repeatKey(at: 1.949))
        XCTAssertEqual(motion.repeatKey(at: 1.95), "up")
    }

    func testReturningInsideTheStartRadiusAndEndingStopRepeat() {
        var motion = TerminalArrowMotion()
        _ = motion.move(to: CGSize(width: -32, height: 0), at: 0)
        _ = motion.move(to: CGSize(width: -8, height: 0), at: 0.1)
        XCTAssertNil(motion.repeatKey(at: 2))
        _ = motion.move(to: CGSize(width: -32, height: 0), at: 3)
        motion.end()
        XCTAssertNil(motion.repeatKey(at: 4))
        XCTAssertEqual(motion.move(to: CGSize(width: 0, height: 16), at: 5), ["down"], "A new drag starts at zero")
    }

    func testTapAndSubthresholdMovementSendNothing() {
        var motion = TerminalArrowMotion()
        XCTAssertEqual(motion.move(to: .zero, at: 0), [])
        XCTAssertEqual(motion.move(to: CGSize(width: 4, height: -8), at: 0.1), [])
        XCTAssertNil(motion.repeatKey(at: 1))
        motion.end()
        XCTAssertNil(motion.repeatKey(at: 2))
    }
}
