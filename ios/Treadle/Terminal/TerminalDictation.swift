import AVFoundation
import Observation
import Speech

/// Speech-to-text for the message box. The real engine recognizes on the phone only.
@MainActor protocol SpeechEngine: AnyObject {
    var permission: TerminalDictation.Permission { get }
    /// Whether the current language has an on-device recognizer.
    var supportsOnDevice: Bool { get }
    var languageName: String { get }
    func requestPermission() async
    /// Starts listening. `update` receives the whole transcript so far; `ended` reports that recognition stopped.
    func start(update: @escaping @MainActor (String) -> Void, ended: @escaping @MainActor () -> Void) throws
    func stop()
}

/// Dictation into the message box: a tap starts it, a second tap or a pause stops it. It never sends.
@MainActor @Observable final class TerminalDictation {
    enum Permission: Equatable { case undetermined, granted, denied }
    private(set) var recording = false
    /// Why the mic is disabled, or nil when it can be used (possibly after asking for permission).
    private(set) var unavailable: String?
    @ObservationIgnored private let engine: any SpeechEngine
    @ObservationIgnored private let pause: Duration
    @ObservationIgnored private let firstPause: Duration
    @ObservationIgnored private var silence: Task<Void, Never>?
    @ObservationIgnored private var write: ((String) -> Void)?
    @ObservationIgnored private var generation = 0

    init(engine: any SpeechEngine = OnDeviceSpeechEngine(), pause: Duration = .seconds(2), firstPause: Duration = .seconds(5)) {
        self.engine = engine; self.pause = pause; self.firstPause = firstPause
    }

    static func reason(permission: Permission, onDevice: Bool, language: String) -> String? {
        if permission == .denied { return "Allow Microphone and Speech Recognition in Settings to dictate." }
        if !onDevice { return "On-device dictation isn't available for \(language)." }
        return nil
    }

    /// Re-reads permission and recognizer support, for example after a visit to Settings.
    func refresh() {
        unavailable = Self.reason(permission: engine.permission, onDevice: engine.supportsOnDevice, language: engine.languageName)
    }

    /// Starts listening and writes `base` plus the transcript through `write`.
    /// The first use asks for permission. Returns a one-line message when dictation can't start.
    func start(base: String, write: @escaping (String) -> Void) async -> String? {
        guard !recording else { return nil }
        refresh()
        if let unavailable { return unavailable }
        if engine.permission == .undetermined {
            await engine.requestPermission()
            refresh()
            if let unavailable { return unavailable }
        }
        guard engine.permission == .granted, !recording else { return nil }
        generation += 1
        let token = generation
        do {
            try engine.start(update: { [weak self] text in self?.heard(text, base: base, token: token) },
                             ended: { [weak self] in if self?.generation == token { self?.stop() } })
        } catch {
            engine.stop()
            return "Dictation couldn't start."
        }
        self.write = write; recording = true
        waitForSilence(token, firstPause)
        return nil
    }

    func stop() {
        guard recording else { return }
        recording = false; generation += 1; write = nil
        silence?.cancel(); silence = nil
        engine.stop()
    }

    /// The draft at the start, then a space unless it already ends in one, then the transcript.
    static func joined(_ base: String, _ transcript: String) -> String {
        guard !transcript.isEmpty else { return base }
        guard let last = base.last, !last.isWhitespace else { return base + transcript }
        return base + " " + transcript
    }

    private func heard(_ transcript: String, base: String, token: Int) {
        guard recording, generation == token else { return }
        write?(Self.joined(base, transcript))
        waitForSilence(token, pause)
    }

    private func waitForSilence(_ token: Int, _ duration: Duration) {
        silence?.cancel()
        silence = Task { [weak self] in
            do { try await Task.sleep(for: duration) } catch { return }
            guard let self, self.generation == token else { return }
            self.stop()
        }
    }
}

/// `SFSpeechRecognizer` with `requiresOnDeviceRecognition`: audio never leaves the phone.
@MainActor final class OnDeviceSpeechEngine: SpeechEngine {
    private var cachedRecognizer: SFSpeechRecognizer??
    private var audio: AVAudioEngine?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?

    private var recognizer: SFSpeechRecognizer? {
        if let cachedRecognizer { return cachedRecognizer }
        let made = SFSpeechRecognizer()
        cachedRecognizer = .some(made)
        return made
    }

    var permission: TerminalDictation.Permission {
        let speech = SFSpeechRecognizer.authorizationStatus()
        let microphone = AVAudioApplication.shared.recordPermission
        if speech == .denied || speech == .restricted || microphone == .denied { return .denied }
        return speech == .authorized && microphone == .granted ? .granted : .undetermined
    }
    var supportsOnDevice: Bool { recognizer?.supportsOnDeviceRecognition == true }
    var languageName: String {
        let locale = recognizer?.locale ?? Locale.current
        return Locale.current.localizedString(forIdentifier: locale.identifier) ?? locale.identifier
    }

    func requestPermission() async {
        if SFSpeechRecognizer.authorizationStatus() == .notDetermined { _ = await Self.requestSpeech() }
        if AVAudioApplication.shared.recordPermission == .undetermined { _ = await AVAudioApplication.requestRecordPermission() }
    }

    static func makeRequest() -> SFSpeechAudioBufferRecognitionRequest {
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        request.addsPunctuation = true
        return request
    }

    func start(update: @escaping @MainActor (String) -> Void, ended: @escaping @MainActor () -> Void) throws {
        guard let recognizer, recognizer.supportsOnDeviceRecognition, recognizer.isAvailable else {
            throw CoreError.invalidResponse
        }
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .measurement, options: .duckOthers)
        try session.setActive(true, options: .notifyOthersOnDeactivation)
        let request = Self.makeRequest()
        let audio = AVAudioEngine()
        self.audio = audio; self.request = request
        try Self.tap(audio.inputNode, into: request)
        audio.prepare()
        try audio.start()
        task = Self.recognize(recognizer, request) { text, finished in
            Task { @MainActor in
                if let text { update(text) }
                if finished { ended() }
            }
        }
    }

    func stop() {
        audio?.stop(); audio?.inputNode.removeTap(onBus: 0)
        request?.endAudio(); task?.cancel()
        audio = nil; request = nil; task = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    // The tap and the recognition handler run off the main actor, so they are built outside it.
    nonisolated private static func tap(_ node: AVAudioInputNode, into request: SFSpeechAudioBufferRecognitionRequest) throws {
        let format = node.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { throw CoreError.invalidResponse }
        nonisolated(unsafe) let request = request
        node.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in request.append(buffer) }
    }

    nonisolated private static func recognize(_ recognizer: SFSpeechRecognizer, _ request: SFSpeechAudioBufferRecognitionRequest,
                                              handler: @escaping @Sendable (String?, Bool) -> Void) -> SFSpeechRecognitionTask {
        recognizer.recognitionTask(with: request) { result, error in
            handler(result?.bestTranscription.formattedString, error != nil || result?.isFinal == true)
        }
    }

    nonisolated private static func requestSpeech() async -> SFSpeechRecognizerAuthorizationStatus {
        await withCheckedContinuation { continuation in
            SFSpeechRecognizer.requestAuthorization { continuation.resume(returning: $0) }
        }
    }
}
