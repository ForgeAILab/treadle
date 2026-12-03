import XCTest
import Security
@testable import Treadle

final class ServerTrustTests: XCTestCase, @unchecked Sendable {
    private let origin = "https://100.101.102.103:57420"
    // OpenSSL SHA-256 of the DER SubjectPublicKeyInfo, independently of the Swift parser.
    private let pin = "y8JlOtm2nawwCCOZAoGfd1rY58Ywq367ilbNNc0iSCA"
    private let secret = String(repeating: "B", count: 43)
    private func identity(pin: String? = nil) throws -> RemoteIdentity {
        try RemoteIdentity(origin: origin, tlsSpkiSha256: pin ?? self.pin)
    }
    private func certificate(_ base64: String) throws -> SecCertificate {
        try XCTUnwrap(SecCertificateCreateWithData(nil, XCTUnwrap(Data(base64Encoded: base64, options: .ignoreUnknownCharacters)) as CFData))
    }
    private func trust(_ base64: String) throws -> SecTrust {
        var value: SecTrust?
        let policy = SecPolicyCreateSSL(true, "100.101.102.103" as CFString)
        XCTAssertEqual(SecTrustCreateWithCertificates(try certificate(base64), policy, &value), errSecSuccess)
        let trust = try XCTUnwrap(value)
        SecTrustSetNetworkFetchAllowed(trust, false)
        return trust
    }
    private func challenge(_ trust: SecTrust?) -> URLAuthenticationChallenge {
        URLAuthenticationChallenge(protectionSpace: TestProtectionSpace(trust: trust), proposedCredential: nil,
                                   previousFailureCount: 0, failureResponse: nil, error: nil, sender: ChallengeSender())
    }
    private func task(_ session: URLSession, websocket: Bool, credential: String) throws -> URLSessionTask {
        let request = try RemoteOrigin(origin).request(["api", "remote", "v1", websocket ? "events" : "pair"],
                                                       method: websocket ? "GET" : "POST", bearer: credential,
                                                       body: websocket ? nil : Data("{\"secret\":\"\(secret)\"}".utf8), websocket: websocket)
        return websocket ? session.webSocketTask(with: request) : session.dataTask(with: request)
    }
    private func authorize(_ delegate: PinnedSessionDelegate, session: URLSession, task: URLSessionTask,
                           trust: SecTrust?) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
        let challenge = challenge(trust)
        return await withCheckedContinuation { continuation in
            delegate.urlSession(session, task: task, didReceive: challenge) { disposition, credential in
                continuation.resume(returning: (disposition, credential))
            }
        }
    }
    func testHashesSPKIAndKeepsPinWhenCertificateIsReissued() throws {
        XCTAssertEqual(SPKIPin.sha256(certificate: try certificate(Self.leaf)), pin)
        XCTAssertEqual(SPKIPin.sha256(certificate: try certificate(Self.reissued)), pin)
        XCTAssertNotEqual(SPKIPin.sha256(certificate: try certificate(Self.other)), pin)
        for malformed in [Data(), Data([0x30, 0x80]), Data([0x30, 0x84, 0xff, 0xff, 0xff, 0xff]), Data([0x30, 1, 0])] {
            XCTAssertNil(SPKIPin.sha256(der: malformed))
        }
    }
    func testHTTPAndWebSocketAcceptPinWithoutSystemTrustOrHostnameCheck() async throws {
        for websocket in [false, true] {
            let delegate = PinnedSessionDelegate(identity: try identity())
            let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
            defer { session.invalidateAndCancel() }
            let task = try task(session, websocket: websocket, credential: secret)
            let trust = try trust(Self.leaf)
            SecTrustSetVerifyDate(trust, Date(timeIntervalSince1970: 2_524_608_000) as CFDate)
            XCTAssertFalse(SecTrustEvaluateWithError(trust, nil), "self-signed and wrong hostname")
            let result = await authorize(delegate, session: session, task: task, trust: trust)
            XCTAssertEqual(result.0, .useCredential)
            XCTAssertNotNil(result.1)
            XCTAssertNil(delegate.failure)
        }
    }
    func testHTTPAndWebSocketCancelHandshakeBeforeReleasingAnyCredentialOnMismatch() async throws {
        for websocket in [false, true] {
            for bearer in [secret, String(repeating: "C", count: 43)] {
                for offered in [try trust(Self.other), nil] {
                    let delegate = PinnedSessionDelegate(identity: try identity())
                    let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
                    defer { session.invalidateAndCancel() }
                    let task = try task(session, websocket: websocket, credential: bearer)
                    XCTAssertNotNil(task.originalRequest?.value(forHTTPHeaderField: "Authorization"))
                    if !websocket { XCTAssertTrue(String(decoding: task.originalRequest!.httpBody!, as: UTF8.self).contains(secret)) }
                    let result = await authorize(delegate, session: session, task: task, trust: offered)
                    // This is the TLS challenge seam: cancelling here prevents the HTTP body and upgrade headers being written.
                    XCTAssertEqual(result.0, .cancelAuthenticationChallenge)
                    XCTAssertNil(result.1)
                    XCTAssertEqual(delegate.failure, .identityChanged)
                    XCTAssertEqual(task.state, .suspended)
                }
            }
        }
    }
    func testSessionLevelChallengeUsesTheSamePinCheckAndCannotFallBackAfterMismatch() async throws {
        let delegate = PinnedSessionDelegate(identity: try identity())
        let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        for offered in [Self.other, Self.leaf] {
            let challenge = challenge(try trust(offered))
            let disposition = await withCheckedContinuation { continuation in
                delegate.urlSession(session, didReceive: challenge) { disposition, _ in continuation.resume(returning: disposition) }
            }
            XCTAssertEqual(disposition, .cancelAuthenticationChallenge)
        }
    }
    func testSystemTrustedDifferentKeyStillFailsThePin() async throws {
        let delegate = PinnedSessionDelegate(identity: try identity())
        let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let trust = try trust(Self.other)
        SecTrustSetPolicies(trust, SecPolicyCreateBasicX509())
        SecTrustSetAnchorCertificates(trust, [try certificate(Self.other)] as CFArray)
        SecTrustSetAnchorCertificatesOnly(trust, true)
        SecTrustSetVerifyDate(trust, Date(timeIntervalSince1970: 1_793_556_000) as CFDate)
        XCTAssertTrue(SecTrustEvaluateWithError(trust, nil))
        let task = try task(session, websocket: false, credential: secret)
        let result = await authorize(delegate, session: session, task: task, trust: trust)
        XCTAssertEqual(result.0, .cancelAuthenticationChallenge)
        XCTAssertEqual(delegate.failure, .identityChanged)
    }
    @MainActor func testMismatchBecomesIdentityChangedInHTTPAndAllSocketOperations() async throws {
        let transport = HTTPSTransport(identity: try identity())
        let delegate = try XCTUnwrap(transport.trust)
        let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let task = try task(session, websocket: true, credential: secret) as! URLSessionWebSocketTask
        _ = await authorize(delegate, session: session, task: task, trust: try trust(Self.other))
        let request = try RemoteOrigin(origin).request(["pair"], bearer: secret, body: Data(secret.utf8))
        do { _ = try await transport.send(request, limit: 100); XCTFail("must reject before a task is created") }
        catch { XCTAssertEqual(error as? CoreError, .identityChanged) }
        XCTAssertThrowsError(try transport.open(RemoteOrigin(origin).request(["events"], bearer: secret, websocket: true))) {
            XCTAssertEqual($0 as? CoreError, .identityChanged)
        }
        task.cancel()
        let socket = WebSocket(task: task, trust: delegate)
        do { _ = try await socket.receive(); XCTFail("must report identity") } catch { XCTAssertEqual(error as? CoreError, .identityChanged) }
        do { try await socket.send(Data([1])); XCTFail("must report identity") } catch { XCTAssertEqual(error as? CoreError, .identityChanged) }
        do { try await socket.sendText("x"); XCTFail("must report identity") } catch { XCTAssertEqual(error as? CoreError, .identityChanged) }
        socket.close()
    }
    func testRedirectsNeverForwardQRSecretOrDeviceBearerForHTTPOrWS() async throws {
        for websocket in [false, true] {
            for status in [301, 302, 303, 307, 308] {
                let delegate = PinnedSessionDelegate(identity: try identity())
                let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
                defer { session.invalidateAndCancel() }
                let task = try task(session, websocket: websocket, credential: secret)
                let response = try XCTUnwrap(HTTPURLResponse(url: task.originalRequest!.url!, statusCode: status,
                                                           httpVersion: "HTTP/1.1", headerFields: ["Location": "https://100.101.102.104:57420/stolen"]))
                var next = task.originalRequest!
                next.url = URL(string: "https://100.101.102.104:57420/stolen")!
                let forwarded: URLRequest? = await withCheckedContinuation { continuation in
                    delegate.urlSession(session, task: task, willPerformHTTPRedirection: response, newRequest: next) {
                        continuation.resume(returning: $0)
                    }
                }
                XCTAssertNil(forwarded)
                XCTAssertEqual(delegate.failure, .invalidResponse)
            }
        }
    }
    @MainActor func testUnboundOrChangedTransportRejectsBeforeStartingHTTPOrWS() async throws {
        let saved = PairedMac(machineId: UUID().uuidString, deviceId: UUID().uuidString, name: "Mac", origin: origin,
                              token: secret, tlsSpkiSha256: pin)
        for changed in [try RemoteIdentity(origin: "https://100.101.102.104:57420", tlsSpkiSha256: pin),
                        try identity(pin: String(repeating: "A", count: 43))] {
            XCTAssertThrowsError(try RemoteClient(credential: saved, transport: HTTPSTransport(identity: changed))) {
                XCTAssertEqual($0 as? CoreError, .identityChanged)
            }
        }
        let unbound = HTTPSTransport()
        let bound = try unbound.bound(to: saved.identity())
        for transport in [unbound, bound] {
            let wrong = try RemoteOrigin("https://100.101.102.104:57420")
            do { _ = try await transport.send(wrong.request(["pair"], bearer: secret), limit: 100); XCTFail("must reject") }
            catch { XCTAssertTrue(error as? CoreError == .invalidIdentity || error as? CoreError == .identityChanged) }
            XCTAssertThrowsError(try transport.open(wrong.request(["events"], bearer: secret, websocket: true)))
        }
    }
    func testAppTransportSecurityAllowsPinOnlyTrust() throws {
        let settings = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "NSAppTransportSecurity") as? [String: Any])
        XCTAssertEqual(settings["NSAllowsArbitraryLoads"] as? Bool, true)
        XCTAssertNil(settings["NSAllowsLocalNetworking"])
    }
    private static let leaf = """
    MIIBXDCCAQGgAwIBAgIBATAKBggqhkjOPQQDAjAdMRswGQYDVQQDDBJ3cm9uZy1o
    b3N0LmludmFsaWQwHhcNMjYxMTAxMTczMTMzWhcNMjYxMTAyMTczMTMzWjAdMRsw
    GQYDVQQDDBJ3cm9uZy1ob3N0LmludmFsaWQwWTATBgcqhkjOPQIBBggqhkjOPQMB
    BwNCAAQONPvnzkev5n0CFpPGykDI5AxhKL6s9lijj5UrKv586bKYZkjJ+CQd20e8
    pgrg0GRrMJQamuhDodBa1rgG7IL8ozIwMDAdBgNVHQ4EFgQUaRJzF/L6kmgoApxt
    KndfOcgvp4AwDwYDVR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNJADBGAiEAiNIp
    7Z5bk5tbL47j1+dZwEQv/C+b6H0iT3rjCxO0b0kCIQCtpH7tMVTL6+GCLJ3S2vyR
    dZVEJ+qIO8UrXBdqtvigrg==
    """
    private static let reissued = """
    MIIBVjCB/aADAgECAgECMAoGCCqGSM49BAMCMBsxGTAXBgNVBAMMEHJlaXNzdWVk
    LmludmFsaWQwHhcNMjYxMTAxMTczMTMzWhcNMjYxMTAzMTczMTMzWjAbMRkwFwYD
    VQQDDBByZWlzc3VlZC5pbnZhbGlkMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
    DjT7585Hr+Z9AhaTxspAyOQMYSi+rPZYo4+VKyr+fOmymGZIyfgkHdtHvKYK4NBk
    azCUGproQ6HQWta4BuyC/KMyMDAwHQYDVR0OBBYEFGkScxfy+pJoKAKcbSp3XznI
    L6eAMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAwRQIgBZxzU8mmxnyJ
    uveCFZl+rjd11BDXjmJSTlrahTa1yosCIQCs9rkiIXLRHP/6stSpJfQPKOI8d4nv
    3j8nJbrJMI52Mg==
    """
    private static let other = """
    MIIBUTCB96ADAgECAgEDMAoGCCqGSM49BAMCMBgxFjAUBgNVBAMMDW90aGVyLmlu
    dmFsaWQwHhcNMjYxMTAxMTczMTMzWhcNMjYxMTAyMTczMTMzWjAYMRYwFAYDVQQD
    DA1vdGhlci5pbnZhbGlkMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE8kdttjFl
    M0qtgbeUgy/4MYsacY3HdA+onE6rpQbBnqHXS//I708iFqwvvvG5+ri81lHjgxXY
    HSbVznefUoN2f6MyMDAwHQYDVR0OBBYEFKo/WjWxTgiZn8F+yvD7bgFV6VsdMA8G
    A1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSQAwRgIhANGoKuBdprPQTjWCXQ1r
    9ROfg7FxYjO5ptH5lOi/bIP0AiEAr6pLjvZg1tOXX7CHi67UH12oqudhh6fhSN0H
    edxBJRY=
    """
}

private final class TestProtectionSpace: URLProtectionSpace, @unchecked Sendable {
    private let testTrust: SecTrust?
    init(trust: SecTrust?) {
        testTrust = trust
        super.init(host: "100.101.102.103", port: 57420, protocol: "https", realm: nil, authenticationMethod: NSURLAuthenticationMethodServerTrust)
    }
    override var serverTrust: SecTrust? { testTrust }
    required init?(coder: NSCoder) { fatalError("test-only protection space") }
}
private final class ChallengeSender: NSObject, URLAuthenticationChallengeSender {
    func use(_ credential: URLCredential, for challenge: URLAuthenticationChallenge) {}
    func continueWithoutCredential(for challenge: URLAuthenticationChallenge) {}
    func cancel(_ challenge: URLAuthenticationChallenge) {}
    func performDefaultHandling(for challenge: URLAuthenticationChallenge) {}
    func rejectProtectionSpaceAndContinue(with challenge: URLAuthenticationChallenge) {}
}
