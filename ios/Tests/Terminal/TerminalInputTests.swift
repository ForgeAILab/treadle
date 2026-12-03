import UIKit
import XCTest
@testable import Treadle

@MainActor final class TerminalInputTests: XCTestCase {
    private var defaults: UserDefaults!

    override func setUp() async throws {
        defaults = UserDefaults(suiteName: "TerminalInputTests")
        defaults.removePersistentDomain(forName: "TerminalInputTests")
        TerminalDrafts.shared.clear()
    }
    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: "TerminalInputTests")
        TerminalDrafts.shared.clear()
    }

    private func start(_ fixture: TerminalFixture, kind: String? = nil) async throws -> TerminalSession {
        let original = fixture.terminal
        let terminal = RemoteTerminal(projectId: original.projectId, id: original.id, workspaceId: original.workspaceId,
                                      kind: kind ?? original.kind, title: original.title, status: original.status,
                                      runId: original.runId, savedScreen: false, control: original.control)
        let session = TerminalSession(client: try fixture.client(), terminal: terminal, retryDelay: { _ in .milliseconds(1) })
        session.start()
        await eventually { session.hasExport }
        return session
    }
    private func inputs(_ fixture: TerminalFixture) throws -> [[String: Any]] {
        try fixture.requests.filter { $0.url!.path.hasSuffix("/input") }.map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap($0.httpBody)) as? [String: Any])
        }
    }
    private func keys(_ fixture: TerminalFixture) throws -> [[String]] {
        try inputs(fixture).compactMap { $0["keys"] as? [String] }
    }
    private func typed(_ fixture: TerminalFixture) throws -> [String] {
        try fixture.sockets[0].sent.compactMap {
            (try JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any])?["data"] as? String
        }
    }
    private func takeovers(_ fixture: TerminalFixture) -> Int {
        fixture.requests.filter { $0.httpMethod == "POST" && $0.url!.path.hasSuffix("/control") }.count
    }
    private func releases(_ fixture: TerminalFixture) -> Int {
        fixture.requests.filter { $0.httpMethod == "DELETE" }.count
    }
    private let controlRequired = HTTPReply(status: 409, data: Data(#"{"error":{"code":"control_required","message":"Take control to type."}}"#.utf8))

    // MARK: Send

    func testAgentSendTakesControlPastesTheMessageWithReturnAndClearsTheBox() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        XCTAssertEqual(session.terminal.kind, "agent")
        let model = TerminalInputModel(session: session, defaults: defaults)
        model.draft = "Keychain.\nKeep the file store for tests only."
        XCTAssertTrue(model.canSend)
        XCTAssertFalse(session.isTyping)
        await model.send()?.value
        XCTAssertNil(model.pendingSend, "An agent gets a multi-line message at once")
        XCTAssertEqual(model.draft, "")
        XCTAssertTrue(session.isTyping, "Send takes control and counts as typing")
        XCTAssertEqual(takeovers(fixture), 1)
        let input = try XCTUnwrap(inputs(fixture).last)
        XCTAssertEqual(try inputs(fixture).count, 1)
        XCTAssertEqual(input["text"] as? String, "Keychain.\nKeep the file store for tests only.")
        XCTAssertEqual(input["paste"] as? Bool, true)
        XCTAssertEqual(input["enter"] as? Bool, true)
        XCTAssertNil(session.message, "A successful send leaves no line above the keys")
        XCTAssertNotEqual(session.renderer?.isFirstResponder, true, "Send doesn't raise the terminal keyboard")
    }

    func testShellAsksBeforeAMultiLineMessageAndSendsASingleLineAtOnce() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture, kind: "shell")
        defer { session.stop() }
        let model = TerminalInputModel(session: session, defaults: defaults)
        model.draft = "ls\npwd"
        await model.send()?.value
        XCTAssertEqual(model.pendingSend, "ls\npwd")
        XCTAssertFalse(session.isTyping, "Asking comes before taking control")
        XCTAssertTrue(try inputs(fixture).isEmpty)
        model.cancelSend()
        XCTAssertNil(model.pendingSend)
        XCTAssertEqual(model.draft, "ls\npwd", "Cancelling keeps the text")
        await model.send()?.value
        await model.confirmSend()?.value
        XCTAssertNil(model.pendingSend)
        XCTAssertEqual(model.draft, "")
        XCTAssertEqual(try inputs(fixture).last?["text"] as? String, "ls\npwd")
        XCTAssertEqual(try inputs(fixture).last?["enter"] as? Bool, true)
        model.draft = "whoami\n"
        await model.send()?.value
        XCTAssertNil(model.pendingSend, "A trailing newline is not a second line")
        XCTAssertEqual(model.draft, "")
        XCTAssertEqual(try inputs(fixture).last?["text"] as? String, "whoami")
        XCTAssertEqual(try inputs(fixture).count, 2)
        let asked = await session.sendMessage("a\nb"), confirmed = await session.sendMessage("a\nb", confirmed: true)
        XCTAssertEqual(asked, .needsConfirmation)
        XCTAssertEqual(confirmed, .sent)
    }

    func testFailedOrUnknownSendKeepsTheTextAndShowsTheError() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        let model = TerminalInputModel(session: session, defaults: defaults)
        fixture.inputFailure = controlRequired
        model.draft = "Keychain."
        await model.send()?.value
        XCTAssertEqual(model.draft, "Keychain.")
        XCTAssertNotNil(session.message)
        XCTAssertFalse(session.isTyping)
        fixture.inputFailure = nil; fixture.inputError = CoreError.disconnected
        await model.send()?.value
        XCTAssertEqual(model.draft, "Keychain.", "An unknown outcome keeps the text")
        fixture.inputError = nil
        fixture.takeoverFailure = HTTPReply(status: 409, data: Data(#"{"error":{"code":"control_busy","message":"Another phone has control."}}"#.utf8))
        await model.send()?.value
        XCTAssertEqual(model.draft, "Keychain.")
        XCTAssertEqual(try inputs(fixture).count, 2, "No input without control")
        XCTAssertNotNil(session.message)
        model.draft = "  \n "
        XCTAssertFalse(model.canSend, "Send needs non-whitespace text")
        let blank = await session.sendMessage("  \n ")
        XCTAssertEqual(blank, .failed)
    }

    // MARK: Keys

    func testKeysTakeControlFirstThenSend() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        await session.pressKey("esc")
        XCTAssertTrue(session.isTyping)
        await session.pressKey("enter")
        await eventually { (try? self.keys(fixture).count) == 2 }
        XCTAssertEqual(try keys(fixture), [["esc"], ["enter"]])
        XCTAssertEqual(takeovers(fixture), 1, "Only the first key takes control")
        let previous = UIPasteboard.general.items
        defer { UIPasteboard.general.items = previous }
        UIPasteboard.general.string = "pasted"
        session.watch()
        await session.pasteClipboard()
        await eventually { (try? self.inputs(fixture).count) == 3 }
        XCTAssertEqual(takeovers(fixture), 2)
        XCTAssertEqual(try inputs(fixture).last?["text"] as? String, "pasted")
        XCTAssertEqual(try inputs(fixture).last?["enter"] as? Bool, false)
        UIPasteboard.general.string = "first\nsecond"
        await session.pasteClipboard()
        XCTAssertEqual(session.pendingPaste, "first\nsecond", "Paste keeps the multi-line confirmation")
        session.cancelPaste()
        fixture.takeoverFailure = HTTPReply(status: 409, data: Data(#"{"error":{"code":"control_busy","message":"Another phone has control."}}"#.utf8))
        session.watch()
        await session.pressKey("tab")
        XCTAssertEqual(try inputs(fixture).count, 3, "A refused takeover sends nothing")
    }

    func testCtrlAndOptApplyToTheNextKeyOnlyAndOptSendsEscFirst() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        session.controlArmed = true
        await session.pressKey("up")
        XCTAssertFalse(session.controlArmed)
        await session.pressKey("up")
        session.optionArmed = true
        await session.pressKey("left")
        XCTAssertFalse(session.optionArmed)
        await session.pressKey("tab")
        session.controlArmed = true; session.optionArmed = true
        await session.pressKey("tab")
        session.controlArmed = true
        await session.pressKey("enter")
        XCTAssertFalse(session.controlArmed)
        let view = try XCTUnwrap(session.renderer)
        session.optionArmed = true; view.insertText("b")
        XCTAssertFalse(session.optionArmed)
        view.insertText("c")
        session.controlArmed = true; session.optionArmed = true; view.insertText("C")
        session.optionArmed = true; view.deleteBackward()
        await eventually { (try? self.keys(fixture).count) == 8 && fixture.sockets[0].sent.count == 2 }
        XCTAssertEqual(try keys(fixture), [["ctrl-up"], ["up"], ["esc", "left"], ["tab"], ["esc", "ctrl-tab"], ["enter"],
                                           ["esc", "ctrl-c"], ["esc", "backspace"]])
        XCTAssertEqual(try typed(fixture), ["\u{1b}b", "c"])
        XCTAssertFalse(session.controlArmed); XCTAssertFalse(session.optionArmed)
    }

    // MARK: Hide and show

    func testShiftTabAndInterruptTakeControlAndRespectModifiers() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        session.controlArmed = true; session.optionArmed = true
        await session.pressKey("shift-tab")
        XCTAssertTrue(session.isTyping)
        XCTAssertTrue(session.controlArmed, "Shift Tab leaves Ctrl armed")
        XCTAssertFalse(session.optionArmed)
        await session.pressKey("tab")
        await eventually { (try? self.keys(fixture).count) == 2 }
        session.watch()
        session.controlArmed = true; session.optionArmed = true
        await session.pressKey("ctrl-c")
        XCTAssertFalse(session.optionArmed)
        await eventually { (try? self.keys(fixture).count) == 3 }
        XCTAssertEqual(try keys(fixture), [["esc", "shift-tab"], ["ctrl-tab"], ["esc", "ctrl-c"]])
        XCTAssertEqual(takeovers(fixture), 2)
    }

    func testNewKeysCannotSendWhenTakeoverIsRefused() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        fixture.takeoverFailure = HTTPReply(status: 409, data: Data(#"{"error":{"code":"control_busy","message":"Busy"}}"#.utf8))
        await session.pressKey("shift-tab")
        await session.pressKey("ctrl-c")
        XCTAssertFalse(session.isTyping)
        XCTAssertTrue(try inputs(fixture).isEmpty)
    }

    func testArrowsBatchBehindInflightInputWithoutCrossingOtherCommands() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        var pending: CheckedContinuation<Void, Never>?
        fixture.inputHook = { await withCheckedContinuation { pending = $0 } }
        await session.pressKey("esc")
        await eventually { pending != nil }
        session.controlArmed = true; session.optionArmed = true
        for key in ["right", "right", "up"] { await session.pressKey(key) }
        session.sendKeyboard(Data("x".utf8))
        await session.pressKey("left")
        await session.pressKey("enter")
        await session.pressKey("down")
        XCTAssertEqual(try keys(fixture), [["esc"]], "Only one request is in flight")
        fixture.inputHook = nil
        pending?.resume(); pending = nil
        await eventually { (try? self.keys(fixture).count) == 5 }
        XCTAssertEqual(try keys(fixture), [["esc"], ["esc", "ctrl-right", "right", "up"], ["left"], ["enter"], ["down"]])
        XCTAssertEqual(try typed(fixture), ["x"])
        XCTAssertFalse(session.controlArmed); XCTAssertFalse(session.optionArmed)
    }

    func testEveryNewKeyAndArrowUsesControlFirst() async throws {
        for key in ["shift-tab", "ctrl-c", "up", "down", "left", "right"] {
            let fixture = try TerminalFixture(), session = try await start(fixture)
            await session.pressKey(key)
            await eventually { (try? self.keys(fixture).count) == 1 }
            XCTAssertEqual(try keys(fixture), [[key]])
            let controlIndex = try XCTUnwrap(fixture.requests.firstIndex { $0.httpMethod == "POST" && $0.url!.path.hasSuffix("/control") })
            let inputIndex = try XCTUnwrap(fixture.requests.firstIndex { $0.url!.path.hasSuffix("/input") })
            XCTAssertLessThan(controlIndex, inputIndex)
            session.stop()
        }
    }

    func testPadStepsReserveTheirOrderDuringControlTakeover() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        session.controlArmed = true; session.optionArmed = true
        let first = session.pressAccessoryKeys(["right", "right", "right"])
        let turn = session.pressAccessoryKeys(["up", "left"])
        let tab = session.pressAccessoryKeys(["tab"])
        await first.value; await turn.value; await tab.value
        await eventually { (try? self.keys(fixture).flatMap { $0 }.count) == 7 }
        XCTAssertEqual(try keys(fixture).flatMap { $0 }, ["esc", "ctrl-right", "right", "right", "up", "left", "tab"])
        XCTAssertEqual(takeovers(fixture), 1)
    }

    func testHideReleasesControlAtOnceKeepsTheDraftAndShowDoesNotTakeControl() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        let model = TerminalInputModel(session: session, defaults: defaults)
        XCTAssertFalse(model.hidden, "The input starts shown")
        model.draft = "half a thought"
        model.hide()
        XCTAssertTrue(model.hidden)
        XCTAssertEqual(releases(fixture), 0, "Hiding without control releases nothing")
        model.show()
        await session.pressKey("esc")
        XCTAssertTrue(session.isTyping)
        model.hide()
        XCTAssertFalse(session.isTyping, "Hiding gives control back at once")
        await eventually { self.releases(fixture) == 1 }
        XCTAssertEqual(model.draft, "half a thought")
        let takeoversBeforeShow = takeovers(fixture)
        model.show()
        XCTAssertFalse(model.hidden)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(session.isTyping, "Showing doesn't take control")
        XCTAssertEqual(takeovers(fixture), takeoversBeforeShow)
    }

    func testHiddenChoiceIsRememberedAcrossTerminalsAndDraftsArePerTerminal() async throws {
        let fixture = try TerminalFixture(), session = try await start(fixture)
        defer { session.stop() }
        let other = TerminalSession(client: try fixture.client(), terminal: RemoteTerminal(
            projectId: session.terminal.projectId, id: "t42", workspaceId: session.terminal.workspaceId, kind: "agent",
            title: "Other", status: "working", runId: "run", savedScreen: false, control: session.terminal.control))
        let model = TerminalInputModel(session: session, defaults: defaults)
        model.draft = "for t43"
        model.hide()
        let otherModel = TerminalInputModel(session: other, defaults: defaults)
        XCTAssertTrue(otherModel.hidden, "The choice is shared by every terminal")
        XCTAssertEqual(otherModel.draft, "")
        otherModel.draft = "for t42"
        otherModel.show()
        let reopened = TerminalInputModel(session: session, defaults: defaults)
        XCTAssertFalse(reopened.hidden)
        XCTAssertEqual(reopened.draft, "for t43", "Each terminal keeps its own draft")
        XCTAssertEqual(defaults.object(forKey: TerminalInputModel.hiddenKey) as? Bool, false)
    }

    func testForgetMacClearsTerminalDrafts() throws {
        let fixtures = try MobileFixtures()
        let session = try fixtures.decode(RemoteSession.self, "session.json")
        let qr = try fixtures.decode(PairingQR.self, "pairing/qr.json")
        let vault = FixtureVault()
        vault.macs = [PairedMac(machineId: session.machineId, deviceId: session.device.deviceId, name: session.machineName,
                                origin: session.origin, token: "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM",
                                tlsSpkiSha256: qr.tlsSpkiSha256)]
        let model = ConnectionModel(vault: vault, transport: FixtureTransport(fixtures: fixtures), fixtureMode: true)
        model.setForeground(false)
        model.restore()
        XCTAssertNotNil(model.selected)
        TerminalDrafts.shared[EntityKey(projectId: "p", id: "t1")] = "draft"
        let image = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { _ in UIColor.red.setFill(); UIRectFill(CGRect(x: 0, y: 0, width: 2, height: 2)) }
        TerminalDrafts.shared.setImages([try TerminalAttachment(data: XCTUnwrap(image.pngData()))], for: EntityKey(projectId: "p", id: "t1"))
        model.forgetSelected()
        XCTAssertEqual(TerminalDrafts.shared[EntityKey(projectId: "p", id: "t1")], "")
        XCTAssertTrue(TerminalDrafts.shared.images(for: EntityKey(projectId: "p", id: "t1")).isEmpty)
    }
}
