import Foundation
import Network
import Observation

struct SnapshotReducer {
    private(set) var snapshot: RemoteSnapshot?
    var tasks: [EntityKey: RemoteTask] { Dictionary(snapshot?.tasks.map { ($0.key, $0) } ?? [], uniquingKeysWith: { _, new in new }) }
    mutating func replace(_ snapshot: RemoteSnapshot) throws {
        guard snapshot.version == 1 else { throw CoreError.unsupportedVersion }
        guard snapshot.cursor.seq <= 9_007_199_254_740_991,
              UUID(uuidString: snapshot.cursor.epoch) != nil,
              UUID(uuidString: snapshot.machineId) != nil else { throw CoreError.invalidIdentity }
        let projects = Set(snapshot.projects.map(\.projectId))
        guard projects.allSatisfy({ Wire.projectIdIsValid($0) && snapshot.scope.includes($0) }),
              snapshot.tasks.allSatisfy({ projects.contains($0.projectId) }),
              snapshot.needs.allSatisfy({ projects.contains($0.projectId) }),
              snapshot.terminals.allSatisfy({ projects.contains($0.projectId) }) else { throw CoreError.invalidIdentity }
        self.snapshot = snapshot
    }
    mutating func apply(_ event: RemoteEvent) throws -> [AttentionEvent] {
        if case .unknown = event { return [] }
        if case .snapshot(let replacement) = event {
            if let current = snapshot, (current.machineId != replacement.machineId || current.scope != replacement.scope) {
                throw CoreError.snapshotRequired
            }
            try replace(replacement); return []
        }
        guard var s = snapshot else { throw CoreError.snapshotRequired }
        switch event {
        case .snapshot, .unknown: return []
        case .snapshotRequired: throw CoreError.snapshotRequired
        case .ready(let ready):
            guard ready.machineId == s.machineId, ready.scope == s.scope,
                  ready.from == s.cursor, ready.head.epoch == s.cursor.epoch,
                  ready.head.seq >= s.cursor.seq else { throw CoreError.snapshotRequired }
            return []
        case .heartbeat(let heartbeat):
            guard heartbeat.cursor == s.cursor else { throw CoreError.snapshotRequired }; return []
        case .changes(let change):
            guard change.cursor.epoch == s.cursor.epoch else { throw CoreError.snapshotRequired }
            if change.cursor.seq <= s.cursor.seq { return [] }
            guard change.cursor.seq == s.cursor.seq + 1 else { throw CoreError.snapshotRequired }
            let incomingProjects = change.projects.map(\.projectId) + change.tasks.map(\.projectId) + change.needs.map(\.projectId) + change.terminals.map(\.projectId) + change.removed.map(\.projectId)
            guard incomingProjects.allSatisfy(s.scope.includes),
                  change.attention.allSatisfy({ $0.version == 1 && $0.machineId == s.machineId && s.scope.includes($0.projectId) }) else { throw CoreError.snapshotRequired }
            var projects = Dictionary(s.projects.map { ($0.projectId, $0) }, uniquingKeysWith: { _, new in new })
            var tasks = self.tasks
            var needs = Dictionary(s.needs.map { ($0.key, $0) }, uniquingKeysWith: { _, new in new })
            var terminals = Dictionary(s.terminals.map { ($0.key, $0) }, uniquingKeysWith: { _, new in new })
            for p in change.projects { projects[p.projectId] = p }
            for t in change.tasks { tasks[t.key] = t }
            for n in change.needs { needs[n.key] = n }
            for t in change.terminals { terminals[t.key] = t }
            for removed in change.removed {
                let key = EntityKey(projectId: removed.projectId, id: removed.id)
                switch removed.entity {
                case "project":
                    projects.removeValue(forKey: removed.projectId)
                    tasks = tasks.filter { $0.key.projectId != removed.projectId }
                    needs = needs.filter { $0.key.projectId != removed.projectId }
                    terminals = terminals.filter { $0.key.projectId != removed.projectId }
                case "task":
                    tasks.removeValue(forKey: key)
                    needs = needs.filter { $0.value.source != key }
                    terminals = terminals.filter { !($0.key == key && $0.value.kind == "agent") }
                case "need": needs.removeValue(forKey: key)
                case "terminal": terminals.removeValue(forKey: key)
                default: throw CoreError.invalidResponse
                }
            }
            s.projects = (s.projects + change.projects).compactMap { projects.removeValue(forKey: $0.projectId) }
            s.tasks = (s.tasks + change.tasks).compactMap { tasks.removeValue(forKey: $0.key) }
            s.needs = (s.needs + change.needs).compactMap { needs.removeValue(forKey: $0.key) }
            s.terminals = (s.terminals + change.terminals).compactMap { terminals.removeValue(forKey: $0.key) }
            s.cursor = change.cursor; s.capturedAt = change.at
            try replace(s)
            return change.attention
        }
    }
    mutating func clear() { snapshot = nil }
}

struct ReconnectPolicy {
    private(set) var attempt = 0
    mutating func delay(unitRandom: Double = Double.random(in: 0...1)) -> Double {
        let base = min(30.0, 0.5 * pow(2, Double(min(attempt, 8))))
        attempt += 1
        return min(30, base * (0.75 + min(1, max(0, unitRandom)) * 0.5))
    }
    mutating func reset() { attempt = 0 }
}

@MainActor @Observable final class SnapshotStore {
    enum Connection: Equatable { case stopped, connecting, connected, offline(String), pairingRequired(String) }
    private(set) var reducer = SnapshotReducer()
    private(set) var connection: Connection = .stopped
    private(set) var session: RemoteSession?
    private(set) var scope: ReadScope = .all
    var snapshot: RemoteSnapshot? { reducer.snapshot }
    var onAttention: ([AttentionEvent]) async -> Void = { _ in }
    var onBaseline: (RemoteSnapshot) -> Void = { _ in }
    var onUpdated: (RemoteSnapshot) -> Void = { _ in }
    private let client: RemoteClient
    private var runner: Task<Void, Never>?
    private var socket: (any RemoteSocket)?
    private var generation = UUID()
    private var pathMonitor: NWPathMonitor?
    private var identityChanged = false
    init(client: RemoteClient) { self.client = client }
    func restoreCached(_ snapshot: RemoteSnapshot) throws {
        guard snapshot.machineId == client.credential.machineId else { throw CoreError.invalidIdentity }
        try reducer.replace(snapshot); scope = snapshot.scope
    }
    func refresh(scope: ReadScope? = nil) async throws {
        do {
            let generation = self.generation
            let selected = (scope ?? self.scope).normalized
            let observed = try await client.session()
            try Task.checkCancellation()
            guard generation == self.generation else { throw CancellationError() }
            let snapshot = try await client.snapshot(scope: selected)
            try Task.checkCancellation()
            guard generation == self.generation else { throw CancellationError() }
            try reducer.replace(snapshot)
            onBaseline(snapshot)
            self.scope = selected; session = observed; connection = .connected
        } catch {
            if error as? CoreError == .identityChanged { requirePairingAfterIdentityChange() }
            throw error
        }
    }
    func start(scope: ReadScope = .all) {
        guard !identityChanged else { return }
        stop(); self.scope = scope.normalized
        let generation = self.generation
        connection = .connecting
        runner = Task { [weak self] in await self?.run(generation: generation) }
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            guard path.status == .satisfied else { return }
            Task { @MainActor [weak self] in self?.networkChanged(generation: generation) }
        }
        monitor.start(queue: DispatchQueue(label: "dev.treadle.iphone.network")); pathMonitor = monitor
    }
    func stop() {
        generation = UUID(); runner?.cancel(); runner = nil
        socket?.close(); socket = nil; pathMonitor?.cancel(); pathMonitor = nil
        if !identityChanged { connection = .stopped }
    }
    private func requirePairingAfterIdentityChange() {
        identityChanged = true; stop()
        connection = .pairingRequired(CoreError.identityChanged.localizedDescription)
    }
    func forget() { stop(); reducer.clear(); session = nil }
    private func networkChanged(generation: UUID) {
        guard generation == self.generation else { return }
        if case .pairingRequired = connection { return }
        if identityChanged { return }
        // Cancel a backoff as well as a receive; a new foreground run refreshes first.
        runner?.cancel(); socket?.close(); socket = nil
        runner = Task { [weak self] in await self?.run(generation: generation) }
    }
    private func run(generation: UUID) async {
        var retry = ReconnectPolicy()
        var fresh = true
        while !Task.isCancelled && generation == self.generation {
            do {
                if fresh { try await refresh(); fresh = false }
                let stream = try client.events(scope: scope, since: snapshot?.cursor)
                socket = stream
                while !Task.isCancelled && generation == self.generation {
                    let message = try await stream.receive()
                    try Task.checkCancellation()
                    guard case .text(let text) = message else { throw CoreError.invalidResponse }
                    let data = Data(text.utf8)
                    let event = try Wire.decode(RemoteEvent.self, from: data)
                    if case .unknown = event { continue }
                    let alerts = try reducer.apply(event)
                    if let snapshot {
                        if case .snapshot = event { onBaseline(snapshot) } else { onUpdated(snapshot) }
                    }
                    connection = .connected; retry.reset()
                    await onAttention(alerts)
                }
            } catch {
                guard !Task.isCancelled, generation == self.generation else { break }
                socket?.close(); socket = nil
                if error as? CoreError == .identityChanged { requirePairingAfterIdentityChange(); break }
                if error as? CoreError == .revoked || error as? CoreError == .invalidIdentity || error as? CoreError == .unsupportedVersion {
                    connection = .pairingRequired(error.localizedDescription); break
                }
                if error as? CoreError == .snapshotRequired { fresh = true; continue }
                connection = .offline(error.localizedDescription)
                do { try await Task.sleep(for: .seconds(retry.delay())) } catch { break }
            }
        }
    }
}
