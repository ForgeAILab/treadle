import Foundation
import Observation
import Security

struct PairedMac: Codable, Sendable {
    let machineId: String; let deviceId: String; let name: String; let origin: String; let token: String
    let tlsSpkiSha256: String
    func identity() throws -> RemoteIdentity {
        try RemoteIdentity(origin: origin, tlsSpkiSha256: tlsSpkiSha256)
    }
    func requireIdentity(_ identity: RemoteIdentity) throws {
        guard try self.identity() == identity else { throw CoreError.identityChanged }
    }
}
@MainActor protocol CredentialVault {
    func load() throws -> [PairedMac]
    func save(_ mac: PairedMac) throws
    func forget(machineId: String) throws
}
struct KeychainFailure: Error, LocalizedError {
    let status: OSStatus
    var errorDescription: String? { "Keychain error \(status). Unlock your iPhone and retry." }
}
@MainActor final class KeychainVault: CredentialVault {
    let service: String
    init(service: String = "dev.treadle.iphone.pairing.v1") { self.service = service }
    private var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
         kSecAttrSynchronizable as String: false]
    }
    func load() throws -> [PairedMac] {
        var q = query; q[kSecMatchLimit as String] = kSecMatchLimitAll; q[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &result)
        if status == errSecItemNotFound { return [] }
        guard status == errSecSuccess else { throw KeychainFailure(status: status) }
        guard let records = result as? [Data] else { throw CoreError.invalidResponse }
        return try records.map {
            let mac = try Wire.decode(PairedMac.self, from: $0)
            _ = try mac.identity()
            return mac
        }
    }
    func save(_ mac: PairedMac) throws {
        let identity = try mac.identity()
        guard UUID(uuidString: mac.machineId) != nil, UUID(uuidString: mac.deviceId) != nil,
              Wire.secretIsValid(mac.token) else { throw CoreError.invalidIdentity }
        let savedMacs = try load()
        for saved in savedMacs where saved.token == mac.token {
            guard saved.machineId == mac.machineId else { throw CoreError.identityChanged }
            try saved.requireIdentity(identity)
        }
        var q = query; q[kSecAttrAccount as String] = "\(mac.machineId)/\(mac.deviceId)"
        let attributes: [String: Any] = [kSecValueData as String: try Wire.encode(mac),
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly]
        let update = SecItemUpdate(q as CFDictionary, attributes as CFDictionary)
        if update == errSecItemNotFound {
            q.merge(attributes) { _, new in new }
            let added = SecItemAdd(q as CFDictionary, nil)
            guard added == errSecSuccess else { throw KeychainFailure(status: added) }
        } else if update != errSecSuccess { throw KeychainFailure(status: update) }
        for saved in savedMacs where saved.machineId == mac.machineId && saved.deviceId != mac.deviceId {
            try delete(saved)
        }
    }
    func forget(machineId: String) throws {
        for mac in try load() where mac.machineId == machineId {
            try delete(mac)
        }
    }
    private func delete(_ mac: PairedMac) throws {
        var q = query; q[kSecAttrAccount as String] = "\(mac.machineId)/\(mac.deviceId)"
        let status = SecItemDelete(q as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw KeychainFailure(status: status) }
    }
}

struct PairingQR: Decodable, Versioned, Sendable {
    let version: Int; let origin: String; let machineId: String; let secret: String; let expiresAt: Int64
    let tlsSpkiSha256: String
    func identity() throws -> RemoteIdentity {
        try RemoteIdentity(origin: origin, tlsSpkiSha256: tlsSpkiSha256)
    }
    func validate(now: Int64) throws {
        guard version == 1 else { throw CoreError.unsupportedVersion }
        _ = try identity()
        guard UUID(uuidString: machineId) != nil, Wire.secretIsValid(secret) else { throw CoreError.invalidPairing }
        guard expiresAt > now else { throw CoreError.expiredPairing }
    }
}
@MainActor @Observable final class PairingCoordinator {
    enum State { case idle, submitting, paired(PairedMac), failed(String) }
    private(set) var state: State = .idle
    private var generation = UUID()
    private let transport: any RemoteTransport
    private let vault: any CredentialVault
    private let now: () -> Int64
    init(transport: any RemoteTransport, vault: any CredentialVault,
         now: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }) {
        self.transport = transport; self.vault = vault; self.now = now
    }
    struct Credential: Decodable, Versioned {
        let version: Int; let machineId: String; let machineName: String
        let deviceId: String; let token: String; let createdAt: Int64; let scope: RemoteScope
    }
    @discardableResult func submit(_ qr: PairingQR, deviceName: String) async -> PairedMac? {
        reset(); state = .submitting
        let generation = self.generation
        do {
            try qr.validate(now: now())
            let transport = try transport.bound(to: qr.identity())
            let name = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
            guard (1...80).contains(name.count), !name.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) else { throw CoreError.invalidPairing }
            let body: [String: JSONValue] = ["version": .number(1), "machine_id": .string(qr.machineId), "secret": .string(qr.secret), "device_name": .string(name)]
            let request = try RemoteOrigin(qr.origin).request(RemoteClient.base + ["pair"], method: "POST", bearer: nil, body: Wire.encode(body))
            let reply = try await transport.send(request, limit: 65536)
            guard generation == self.generation else { return nil }
            try Task.checkCancellation()
            if reply.status == 401 { throw CoreError.invalidPairing }
            if reply.status == 410 {
                let failure = try Wire.decode(RemoteFailure.self, from: reply.data)
                if failure.error.code == "pairing_expired" { throw CoreError.expiredPairing }
                throw failure
            }
            let value = try RemoteClient.checked(Credential.self, reply: reply)
            guard reply.status == 200, value.machineId == qr.machineId, value.scope.isV1,
                  Wire.secretIsValid(value.token), UUID(uuidString: value.deviceId) != nil,
                  !value.machineName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw CoreError.invalidIdentity }
            let mac = PairedMac(machineId: value.machineId, deviceId: value.deviceId, name: value.machineName,
                                origin: qr.origin, token: value.token, tlsSpkiSha256: qr.tlsSpkiSha256)
            try vault.save(mac)
            state = .paired(mac)
            return mac
        } catch { if generation == self.generation { state = .failed(error.localizedDescription) }; return nil }
    }
    func reset() { generation = UUID(); state = .idle }
}
