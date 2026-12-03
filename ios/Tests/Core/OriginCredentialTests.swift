import XCTest
import Security
@testable import Treadle

@MainActor final class OriginCredentialTests: XCTestCase {
    private let origin = "https://100.101.102.103:57420"
    private let pin = String(repeating: "A", count: 43)
    private func mac(origin: String? = nil, pin: String? = nil, token: String? = nil) -> PairedMac {
        PairedMac(machineId: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee", deviceId: "11111111-2222-4333-8444-555555555555",
                  name: "Test Mac", origin: origin ?? self.origin, token: token ?? String(repeating: "B", count: 43),
                  tlsSpkiSha256: pin ?? self.pin)
    }
    func testOnlyCanonicalTailscaleIPv4OriginsWithExplicitPorts() throws {
        for host in ["100.64.0.0", "100.101.102.103", "100.127.255.255"] {
            for port in [1, 57420, 65535] {
                let value = "https://\(host):\(port)"
                XCTAssertEqual(try RemoteOrigin(value).value, value)
            }
        }
        for value in ["http://100.101.102.103:57420", "ws://100.101.102.103:57420", "wss://100.101.102.103:57420",
                      "https://mac.tailnet.ts.net:57420", "https://127.0.0.1:57420", "https://192.168.1.1:57420",
                      "https://100.63.255.255:57420", "https://100.128.0.0:57420", "https://[fd7a:115c:a1e0::1]:57420",
                      "https://100.100.0.1:57420", "https://100.100.100.100:57420", "https://100.115.92.1:57420",
                      "https://100.115.93.255:57420", "https://100.101.102.103", "https://100.101.102.103:0",
                      "https://100.101.102.103:65536", "https://100.101.102.103:057420", "https://100.101.102.103:57420/",
                      "https://user@100.101.102.103:57420", "https://100.101.102.103:57420?q=x",
                      "https://100.101.102.103:57420#x", "https://100.101.102.010:57420", "https://100.101.102.256:57420",
                      "https://100%2e101.102.103:57420", "https://1684366951:57420"] {
            XCTAssertThrowsError(try RemoteOrigin(value), value)
        }
    }
    func testQRRequiresPinAndRejectsMalformedPins() throws {
        var json: [String: Any] = ["version": 1, "origin": origin, "machine_id": mac().machineId,
                                   "secret": String(repeating: "B", count: 43), "expires_at": 2000]
        XCTAssertThrowsError(try Wire.decode(PairingQR.self, from: JSONSerialization.data(withJSONObject: json)))
        for invalid in ["", String(repeating: "A", count: 42), pin + "=", String(repeating: "+", count: 43)] {
            json["tls_spki_sha256"] = invalid
            let qr = try Wire.decode(PairingQR.self, from: JSONSerialization.data(withJSONObject: json))
            XCTAssertThrowsError(try qr.validate(now: 1000))
        }
        json["tls_spki_sha256"] = pin
        let qr = try Wire.decode(PairingQR.self, from: JSONSerialization.data(withJSONObject: json))
        try qr.validate(now: 1000)
        XCTAssertEqual(try qr.identity(), try mac().identity())
    }
    func testKeychainPersistsPinAndRefusesOldTokenForChangedIdentity() throws {
        let vault = KeychainVault(service: "dev.treadle.tests.pin.\(UUID().uuidString)")
        let original = mac()
        defer { try? vault.forget(machineId: original.machineId) }
        try vault.save(original)
        let saved = try XCTUnwrap(vault.load().first)
        XCTAssertEqual(saved.tlsSpkiSha256, pin)
        XCTAssertEqual(saved.origin, origin)
        try saved.requireIdentity(original.identity())
        for changed in [mac(origin: "https://100.101.102.103:57421"), mac(origin: "https://100.101.102.104:57420"),
                        mac(pin: String(repeating: "C", count: 43))] {
            XCTAssertThrowsError(try saved.requireIdentity(changed.identity())) { XCTAssertEqual($0 as? CoreError, .identityChanged) }
            XCTAssertThrowsError(try vault.save(changed)) { XCTAssertEqual($0 as? CoreError, .identityChanged) }
            XCTAssertEqual(try vault.load().first?.tlsSpkiSha256, pin)
        }
        let pairedAgain = mac(pin: String(repeating: "C", count: 43), token: String(repeating: "D", count: 43))
        try vault.save(pairedAgain)
        XCTAssertEqual(try vault.load().first?.tlsSpkiSha256, pairedAgain.tlsSpkiSha256)
    }
    func testPairingAgainReplacesOldDeviceRatherThanRestoringItsRevokedKey() throws {
        let vault = KeychainVault(service: "dev.treadle.tests.repair.\(UUID().uuidString)")
        let original = mac()
        defer { try? vault.forget(machineId: original.machineId) }
        try vault.save(original)
        let paired = PairedMac(machineId: original.machineId, deviceId: UUID().uuidString, name: original.name,
                               origin: "https://100.101.102.104:57420", token: String(repeating: "D", count: 43),
                               tlsSpkiSha256: String(repeating: "C", count: 43))
        try vault.save(paired)
        let restored = try vault.load()
        XCTAssertEqual(restored.count, 1)
        XCTAssertEqual(restored.first?.deviceId, paired.deviceId)
        XCTAssertEqual(restored.first?.token, paired.token)
        XCTAssertEqual(restored.first?.tlsSpkiSha256, paired.tlsSpkiSha256)
    }
}
