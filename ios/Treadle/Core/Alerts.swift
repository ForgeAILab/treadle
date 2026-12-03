import Foundation
import Observation
import UserNotifications

@MainActor protocol ForegroundAlertSink {
    func authorization() async -> UNAuthorizationStatus
    func requestAuthorization() async throws -> Bool
    func deliver(_ event: AttentionEvent) async throws
}
@MainActor final class LocalAlertSink: ForegroundAlertSink {
    private let center = UNUserNotificationCenter.current()
    func authorization() async -> UNAuthorizationStatus { await center.notificationSettings().authorizationStatus }
    func requestAuthorization() async throws -> Bool { try await center.requestAuthorization(options: [.alert, .sound]) }
    func deliver(_ event: AttentionEvent) async throws {
        let content = UNMutableNotificationContent()
        content.title = "Treadle"
        content.body = switch event.kind {
        case "need": "An agent needs your response."
        case "review": "Work is waiting for review."
        default: "A merge needs attention."
        }
        content.userInfo = ["target": event.target]
        try await center.add(UNNotificationRequest(identifier: event.eventId, content: content, trigger: nil))
    }
}
@MainActor @Observable final class ForegroundAlerts {
    var enabled = false
    var foreground = false
    var answering: EntityKey?
    private var seen = Set<String>()
    private let sink: any ForegroundAlertSink
    init(sink: any ForegroundAlertSink) { self.sink = sink }
    func baseline(_ snapshot: RemoteSnapshot) {
        for need in snapshot.needs {
            seen.insert("\(snapshot.machineId)/\(need.projectId)/\(need.taskId)/need/\(need.needId)")
        }
        for task in snapshot.tasks {
            if let review = task.context.reviewRevision, task.workspaceStatus.gate == "review" {
                seen.insert("\(snapshot.machineId)/\(task.projectId)/\(task.id)/review/\(review)")
            }
            if let merge = task.context.mergeRevision, ["held", "conflicts", "check_failed"].contains(task.merge.key) {
                seen.insert("\(snapshot.machineId)/\(task.projectId)/\(task.id)/merge_held/\(merge)")
            }
        }
    }
    func observe(_ events: [AttentionEvent], machineId: String) async {
        for event in events {
            let identityKey = switch event.kind { case "need": "need_id"; case "review": "review_revision"; case "merge_held": "merge_revision"; default: "" }
            guard event.version == 1, event.machineId == machineId,
                  let identity = event.identity[identityKey],
                  let target = try? NavigationTarget.decode(event.target), target.machineId == machineId,
                  target.projectId == event.projectId, target.taskId == event.taskId else { continue }
            let key = "\(machineId)/\(event.projectId)/\(event.taskId)/\(event.kind)/\(identity)"
            guard seen.insert(key).inserted else { continue }
            guard foreground, enabled, answering != EntityKey(projectId: event.projectId, id: event.taskId),
                  await sink.authorization() == .authorized else { continue }
            try? await sink.deliver(event)
        }
    }
    func forget() { seen.removeAll(); answering = nil }
}
