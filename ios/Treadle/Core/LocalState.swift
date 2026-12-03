import Foundation

@MainActor final class LocalStateVault {
    private let root: URL
    init(root: URL = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("Treadle", isDirectory: true)) {
        self.root = root
    }
    private func url(machineId: String, kind: String) throws -> URL {
        guard UUID(uuidString: machineId) != nil else { throw CoreError.invalidIdentity }
        return root.appendingPathComponent("\(machineId).\(kind).json")
    }
    private func read<T: Decodable>(_ type: T.Type, machineId: String, kind: String) throws -> T? {
        let path = try url(machineId: machineId, kind: kind)
        guard FileManager.default.fileExists(atPath: path.path) else { return nil }
        return try Wire.decode(type, from: Data(contentsOf: path))
    }
    private func write<T: Encodable>(_ value: T, machineId: String, kind: String) throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true,
                                               attributes: [.protectionKey: FileProtectionType.complete])
        try Wire.encode(value).write(to: url(machineId: machineId, kind: kind), options: [.atomic, .completeFileProtection])
        var directory = root
        var values = URLResourceValues(); values.isExcludedFromBackup = true
        try directory.setResourceValues(values)
    }
    func snapshot(machineId: String) throws -> RemoteSnapshot? { try read(RemoteSnapshot.self, machineId: machineId, kind: "snapshot") }
    func save(_ snapshot: RemoteSnapshot) throws { try write(snapshot, machineId: snapshot.machineId, kind: "snapshot") }
    func drafts(machineId: String) throws -> [EntityKey: String] { try read([EntityKey: String].self, machineId: machineId, kind: "drafts") ?? [:] }
    func saveDrafts(_ drafts: [EntityKey: String], machineId: String) throws { try write(drafts, machineId: machineId, kind: "drafts") }
    func forget(machineId: String) throws {
        for kind in ["snapshot", "drafts"] {
            let path = try url(machineId: machineId, kind: kind)
            if FileManager.default.fileExists(atPath: path.path) { try FileManager.default.removeItem(at: path) }
        }
    }
}
