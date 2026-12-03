import XCTest
@testable import Treadle

@MainActor final class IdentityConnectionTests: XCTestCase {
    private let identityChanged = SnapshotStore.Connection.pairingRequired(CoreError.identityChanged.localizedDescription)
    private func mac(_ fixtures: MobileFixtures) throws -> PairedMac {
        let session = try fixtures.decode(RemoteSession.self, "session.json")
        return PairedMac(machineId: session.machineId, deviceId: session.device.deviceId, name: session.machineName,
                         origin: session.origin, token: String(repeating: "B", count: 43),
                         tlsSpkiSha256: try fixtures.decode(PairingQR.self, "pairing/qr.json").tlsSpkiSha256)
    }
    private func eventually(_ predicate: () -> Bool) async {
        for _ in 0..<200 {
            if predicate() { return }
            try? await Task.sleep(for: .milliseconds(1))
        }
        XCTAssertTrue(predicate())
    }
    func testHTTPIdentityChangeStopsReconnectAndRetainsSavedCredentialAndCache() async throws {
        let fixtures = try MobileFixtures(), credential = try mac(fixtures)
        let vault = KeychainVault(service: "dev.treadle.tests.identity.\(UUID().uuidString)")
        defer { try? vault.forget(machineId: credential.machineId) }
        try vault.save(credential)
        let transport = FixtureTransport(fixtures: fixtures)
        transport.failWith = CoreError.identityChanged
        let store = SnapshotStore(client: try RemoteClient(credential: XCTUnwrap(vault.load().first), transport: transport))
        try store.restoreCached(fixtures.decode(RemoteSnapshot.self, "snapshots/all-open.json"))
        store.start()
        await eventually { store.connection == identityChanged }
        let count = transport.requests.count
        store.stop(); store.start()
        try await Task.sleep(for: .milliseconds(20))
        XCTAssertEqual(store.connection, identityChanged)
        XCTAssertEqual(transport.requests.count, count)
        XCTAssertNotNil(store.snapshot)
        XCTAssertEqual(try vault.load().first?.token, credential.token)
        XCTAssertEqual(try vault.load().first?.tlsSpkiSha256, credential.tlsSpkiSha256)
    }
    func testEventUpgradeIdentityChangeStopsReconnect() async throws {
        let fixtures = try MobileFixtures()
        let transport = IdentityEventTransport(base: FixtureTransport(fixtures: fixtures))
        let store = SnapshotStore(client: try RemoteClient(credential: mac(fixtures), transport: transport))
        store.start()
        await eventually { store.connection == identityChanged }
        let count = transport.opens
        store.stop(); store.start()
        try await Task.sleep(for: .milliseconds(20))
        XCTAssertEqual(transport.opens, count)
        XCTAssertTrue(transport.socket.closed)
        XCTAssertEqual(store.connection, identityChanged)
    }
}

@MainActor private final class IdentityEventTransport: RemoteTransport {
    let base: FixtureTransport
    let socket = IdentityEventSocket()
    var opens = 0
    init(base: FixtureTransport) { self.base = base }
    func send(_ request: URLRequest, limit: Int) async throws -> HTTPReply { try await base.send(request, limit: limit) }
    func open(_ request: URLRequest) throws -> any RemoteSocket { opens += 1; return socket }
}
@MainActor private final class IdentityEventSocket: RemoteSocket {
    var closed = false
    func receive() async throws -> SocketMessage { throw CoreError.identityChanged }
    func send(_ bytes: Data) async throws { throw CoreError.identityChanged }
    func sendText(_ text: String) async throws { throw CoreError.identityChanged }
    func close() { closed = true }
}
