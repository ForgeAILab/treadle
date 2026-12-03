import SwiftUI
import UserNotifications

enum FoundationInfo {
    static let title = "Treadle"
}

@main
struct TreadleApp: App {
    @UIApplicationDelegateAdaptor(NotificationDelegate.self) private var delegate
    @Environment(\.scenePhase) private var scenePhase
    @State private var model: ConnectionModel
    init() {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("--fixtures"), let fixtures = try? MobileFixtures(),
           let session = try? fixtures.decode(RemoteSession.self, "session.json"),
           let qr = try? fixtures.decode(PairingQR.self, "pairing/qr.json") {
            let transport = AppFixtureTransport(fixtures: fixtures)
            let vault = FixtureVault()
            vault.macs = [PairedMac(machineId: session.machineId, deviceId: session.device.deviceId, name: session.machineName,
                                   origin: session.origin, token: "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM", tlsSpkiSha256: qr.tlsSpkiSha256)]
            if ProcessInfo.processInfo.arguments.contains("--offline") { transport.base.failWith = CoreError.disconnected }
            _model = State(initialValue: ConnectionModel(vault: vault, transport: transport, fixtureMode: true))
            return
        }
        #endif
        _model = State(initialValue: ConnectionModel())
    }
    var body: some Scene {
        WindowGroup {
            AppHomeView(model: model)
                .font(.subheadline)
                .task { model.setForeground(scenePhase == .active); model.restore() }
                .onChange(of: scenePhase) { _, phase in model.setForeground(phase == .active) }
                .onReceive(NotificationCenter.default.publisher(for: .treadleNavigation)) { note in
                    if let target = note.object as? String { Task { await model.navigate(target) } }
                }
        }
    }
}

extension Notification.Name { static let treadleNavigation = Notification.Name("dev.treadle.navigation") }
final class NotificationDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = self; return true
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        await MainActor.run { UIApplication.shared.applicationState == .active ? [.banner, .sound] : [] }
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        if let target = response.notification.request.content.userInfo["target"] as? String {
            await MainActor.run { NotificationCenter.default.post(name: .treadleNavigation, object: target) }
        }
    }
}

#if DEBUG
@MainActor final class FixtureVault: CredentialVault {
    var macs: [PairedMac] = []
    func load() throws -> [PairedMac] { macs }
    func save(_ mac: PairedMac) throws { macs.removeAll { $0.machineId == mac.machineId }; macs.append(mac) }
    func forget(machineId: String) throws { macs.removeAll { $0.machineId == machineId } }
}
#endif
