import Foundation
import Observation

@MainActor @Observable final class BoardAttention {
    private(set) var events: [AttentionEvent] = []
    private(set) var unseenEventIds: Set<String> = []
    private weak var store: SnapshotStore?

    func attach(to store: SnapshotStore) {
        guard self.store !== store else { return }
        self.store = store; events = []; unseenEventIds = []
        let previous = store.onAttention
        store.onAttention = { [weak self, weak store] events in
            await previous(events)
            guard let self, let store, self.store === store else { return }
            self.receive(events, machineId: store.snapshot?.machineId)
        }
    }

    func receive(_ incoming: [AttentionEvent], machineId: String?) {
        for event in incoming where event.version == 1 && event.machineId == machineId {
            guard !events.contains(where: { $0.semanticId == event.semanticId }) else { continue }
            events.append(event); unseenEventIds.insert(event.semanticId)
        }
    }

    func opened(_ workspace: EntityKey, catalog: BoardCatalog) {
        let keys = Set(catalog.agents(in: workspace).map(\.key))
        for event in events where keys.contains(EntityKey(projectId: event.projectId, id: event.taskId)) {
            unseenEventIds.remove(event.semanticId)
        }
    }
}

enum BoardConnection {
    @MainActor static func refresh(_ store: SnapshotStore) async throws {
        store.stop()
        do {
            try await store.refresh(scope: .all)
            store.start(scope: .all)
        } catch {
            store.start(scope: .all)
            throw error
        }
    }
}
