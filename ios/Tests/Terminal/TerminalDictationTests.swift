import XCTest
@testable import Treadle

@MainActor final class FakeSpeechEngine: SpeechEngine {
    var permission = TerminalDictation.Permission.undetermined
    var supportsOnDevice = true
    var languageName = "English (United States)"
    var grant = TerminalDictation.Permission.granted
    private(set) var requests = 0
    private(set) var starts = 0
    private(set) var stops = 0
    private var update: (@MainActor (String) -> Void)?
    private var ended: (@MainActor () -> Void)?
    func requestPermission() async { requests += 1; permission = grant }
    func start(update: @escaping @MainActor (String) -> Void, ended: @escaping @MainActor () -> Void) throws {
        starts += 1; self.update = update; self.ended = ended
    }
    func stop() { stops += 1 }
    func hear(_ text: String) { update?(text) }
    func end() { ended?() }
}

@MainActor final class TerminalDictationTests: XCTestCase {
    override func setUp() async throws { TerminalDrafts.shared.clear() }
    override func tearDown() async throws { TerminalDrafts.shared.clear() }

    func testRecognitionIsOnDeviceOnly() {
        let request = OnDeviceSpeechEngine.makeRequest()
        XCTAssertTrue(request.requiresOnDeviceRecognition, "Audio never leaves the phone")
        XCTAssertTrue(request.shouldReportPartialResults)
    }

    func testPrivacyStringsExplainOnDeviceUse() throws {
        let info = try XCTUnwrap(Bundle.main.infoDictionary)
        XCTAssertNotNil(info["NSMicrophoneUsageDescription"] as? String)
        XCTAssertTrue((info["NSSpeechRecognitionUsageDescription"] as? String ?? "").contains("on the device"))
    }

    func testDeniedPermissionOrNoOnDeviceRecognizerDisablesTheMicWithAReason() async {
        let engine = FakeSpeechEngine()
        engine.permission = .denied
        let dictation = TerminalDictation(engine: engine)
        dictation.refresh()
        XCTAssertEqual(dictation.unavailable, "Allow Microphone and Speech Recognition in Settings to dictate.")
        var written: [String] = []
        let notice = await dictation.start(base: "") { written.append($0) }
        XCTAssertEqual(notice, dictation.unavailable, "A tap shows the reason on one line")
        XCTAssertEqual(engine.starts, 0); XCTAssertEqual(engine.requests, 0)
        engine.permission = .granted; engine.supportsOnDevice = false
        dictation.refresh()
        XCTAssertEqual(dictation.unavailable, "On-device dictation isn't available for English (United States).")
        let unsupported = await dictation.start(base: "") { written.append($0) }
        XCTAssertNotNil(unsupported)
        XCTAssertEqual(engine.starts, 0)
        XCTAssertFalse(dictation.recording)
        engine.supportsOnDevice = true
        dictation.refresh()
        XCTAssertNil(dictation.unavailable)
    }

    func testFirstTapAsksForPermissionAndADenialDisablesTheMic() async {
        let engine = FakeSpeechEngine()
        engine.grant = .denied
        let dictation = TerminalDictation(engine: engine)
        let notice = await dictation.start(base: "") { _ in }
        XCTAssertEqual(engine.requests, 1)
        XCTAssertNotNil(notice)
        XCTAssertNotNil(dictation.unavailable)
        XCTAssertEqual(engine.starts, 0)
        engine.permission = .undetermined; engine.grant = .granted
        let started = await dictation.start(base: "") { _ in }
        XCTAssertNil(started)
        XCTAssertEqual(engine.requests, 2)
        XCTAssertTrue(dictation.recording)
        dictation.stop()
    }

    func testTranscriptAppendsToTheDraftAndNeverSends() async throws {
        let fixture = try TerminalFixture()
        let session = TerminalSession(client: try fixture.client(), terminal: fixture.terminal)
        session.start(); await eventually { session.hasExport }
        defer { session.stop() }
        let engine = FakeSpeechEngine()
        engine.permission = .granted
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "TerminalDictationTests"))
        defer { defaults.removePersistentDomain(forName: "TerminalDictationTests") }
        let model = TerminalInputModel(session: session, defaults: defaults, dictation: TerminalDictation(engine: engine))
        model.draft = "Keychain."
        await model.dictate()
        XCTAssertTrue(model.dictation.recording)
        engine.hear("Keep the")
        engine.hear("Keep the file store for tests only.")
        XCTAssertEqual(model.draft, "Keychain. Keep the file store for tests only.")
        await model.dictate()
        XCTAssertFalse(model.dictation.recording, "A second tap stops it")
        XCTAssertEqual(engine.stops, 1)
        engine.hear("late words")
        XCTAssertEqual(model.draft, "Keychain. Keep the file store for tests only.", "Nothing is written after it stops")
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(fixture.requests.contains { $0.httpMethod == "POST" }, "Dictation never sends or takes control")
        XCTAssertTrue(fixture.sockets[0].sent.isEmpty)
        await model.dictate()
        model.hide()
        XCTAssertFalse(model.dictation.recording, "Hiding stops dictation")
    }

    func testSilenceOrTheRecognizerEndingStopsRecording() async {
        let engine = FakeSpeechEngine()
        engine.permission = .granted
        let dictation = TerminalDictation(engine: engine, pause: .milliseconds(60), firstPause: .milliseconds(200))
        var draft = ""
        _ = await dictation.start(base: draft) { draft = $0 }
        engine.hear("hello")
        try? await Task.sleep(for: .milliseconds(30))
        engine.hear("hello there")
        XCTAssertTrue(dictation.recording, "Speech keeps it listening")
        await eventually { !dictation.recording }
        XCTAssertEqual(draft, "hello there")
        _ = await dictation.start(base: draft) { draft = $0 }
        XCTAssertTrue(dictation.recording)
        engine.end()
        await eventually { !dictation.recording }
        XCTAssertEqual(engine.stops, 2)
    }

    func testJoinsTheTranscriptAfterTheDraft() {
        XCTAssertEqual(TerminalDictation.joined("", "Hello"), "Hello")
        XCTAssertEqual(TerminalDictation.joined("Keychain.", "Hello"), "Keychain. Hello")
        XCTAssertEqual(TerminalDictation.joined("Keychain.\n", "Hello"), "Keychain.\nHello")
        XCTAssertEqual(TerminalDictation.joined("Keychain. ", "Hello"), "Keychain. Hello")
        XCTAssertEqual(TerminalDictation.joined("Keychain.", ""), "Keychain.")
    }
}
