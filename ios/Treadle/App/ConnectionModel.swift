import Foundation
import Observation
import UserNotifications
import UIKit

@MainActor @Observable final class ConnectionModel {
    private(set) var macs: [PairedMac] = []
    private(set) var selected: PairedMac?
    private(set) var store: SnapshotStore?
    private(set) var navigationTarget: NavigationTarget?
    private(set) var client: RemoteClient?
    private(set) var decisions: DecisionSession?
    var terminal: AppTerminal?
    var destination: AppAttention?
    var error: String?
    var notificationStatus: UNAuthorizationStatus = .notDetermined
    let pairing: PairingCoordinator
    let actions = ActionCoordinator()
    let alerts: ForegroundAlerts
    private let sink: any ForegroundAlertSink
    private let vault: any CredentialVault
    private let transport: any RemoteTransport
    private let localState = LocalStateVault()
    private var foreground = true
    private var deferredNavigation: String?
    let fixtureMode: Bool
    init(vault: any CredentialVault = KeychainVault(), transport: any RemoteTransport = HTTPSTransport(),
         sink: any ForegroundAlertSink = AppForegroundAlertSink(), fixtureMode: Bool = false) {
        self.vault = vault; self.transport = transport; self.sink = sink; self.fixtureMode = fixtureMode
        #if DEBUG
        if fixtureMode, ProcessInfo.processInfo.arguments.contains("--pairing-test"), let fixtures = try? MobileFixtures() {
            let sample = FixtureTransport(fixtures: fixtures)
            sample.delay = .seconds(3)
            let rejected = ProcessInfo.processInfo.arguments.contains("--pairing-expired")
            if let reply = try? fixtures.response(rejected ? "errors/catalog.json" : "pairing/exchanges.json",
                                                  named: rejected ? "pairing_expired" : "submit_qr") { sample.scripted = [reply] }
            pairing = PairingCoordinator(transport: sample, vault: vault)
        } else { pairing = PairingCoordinator(transport: transport, vault: vault) }
        #else
        pairing = PairingCoordinator(transport: transport, vault: vault)
        #endif
        alerts = ForegroundAlerts(sink: sink)
        alerts.enabled = UserDefaults.standard.bool(forKey: "foregroundAlerts")
    }
    func restore() {
        #if DEBUG
        if fixtureMode, ProcessInfo.processInfo.arguments.contains("--pairing-test") { return }
        #endif
        do { macs = try vault.load(); if let mac = macs.first { try connect(mac) } }
        catch { self.error = error.localizedDescription }
    }
    func connect(_ mac: PairedMac) throws {
        let client = try RemoteClient(credential: mac, transport: transport)
        closeTerminal(revoked: true)
        store?.forget(); actions.onDraftsChanged = { _ in }; actions.forget(); alerts.forget()
        navigationTarget = nil; destination = nil; deferredNavigation = nil; selected = mac
        let next = SnapshotStore(client: client)
        next.onBaseline = { [weak self] snapshot in self?.alerts.baseline(snapshot); self?.save(snapshot) }
        next.onUpdated = { [weak self] snapshot in self?.save(snapshot) }
        next.onAttention = { [weak self] events in await self?.alerts.observe(events, machineId: mac.machineId) }
        if !fixtureMode {
            do {
                if let cached = try localState.snapshot(machineId: mac.machineId) { try next.restoreCached(cached) }
                actions.drafts = try localState.drafts(machineId: mac.machineId)
            } catch { self.error = error.localizedDescription }
            actions.onDraftsChanged = { [weak self] drafts in
                do { try self?.localState.saveDrafts(drafts, machineId: mac.machineId) }
                catch { self?.error = error.localizedDescription }
            }
        }
        store = next
        self.client = client
        decisions = DecisionSession(store: next, actions: actions, client: client)
        if foreground { next.start(scope: next.scope) }
    }
    func pair(_ qr: PairingQR, deviceName: String) async -> Bool {
        guard let mac = await pairing.submit(qr, deviceName: deviceName), foreground else { return false }
        do { macs = try vault.load(); try connect(mac); return true }
        catch { self.error = error.localizedDescription; return false }
    }
    func setForeground(_ foreground: Bool) {
        self.foreground = foreground; alerts.foreground = foreground
        if foreground {
            store?.start(scope: store?.scope ?? .all)
            if let target = deferredNavigation {
                deferredNavigation = nil
                Task { await navigate(target) }
            }
        }
        else {
            terminal?.session.stop(); store?.stop(); pairing.reset()
            UNUserNotificationCenter.current().removeAllPendingNotificationRequests()
        }
    }
    func forgetSelected() {
        guard let selected else { return }
        closeTerminal(revoked: true); destination = nil; deferredNavigation = nil; client = nil; decisions = nil
        store?.forget(); actions.onDraftsChanged = { _ in }; actions.forget(); alerts.forget(); navigationTarget = nil
        TerminalDrafts.shared.clear()
        do {
            try vault.forget(machineId: selected.machineId)
            if !fixtureMode { try localState.forget(machineId: selected.machineId) }
            macs = try vault.load(); self.selected = nil; store = nil; pairing.reset()
        } catch { self.error = error.localizedDescription }
    }
    func setAlerts(_ enabled: Bool) async {
        do {
            if enabled { _ = try await sink.requestAuthorization() }
            notificationStatus = await sink.authorization()
            alerts.enabled = enabled && notificationStatus == .authorized
            UserDefaults.standard.set(alerts.enabled, forKey: "foregroundAlerts")
        } catch { self.error = error.localizedDescription }
    }
    func observePermission() async { notificationStatus = await sink.authorization() }
    private func save(_ snapshot: RemoteSnapshot) {
        guard !fixtureMode else { return }
        do { try localState.save(snapshot) } catch { self.error = error.localizedDescription }
    }
    func navigate(_ opaque: String) async {
        guard foreground else { deferredNavigation = opaque; return }
        do {
            let target = try NavigationTarget.decode(opaque)
            guard let mac = macs.first(where: { $0.machineId == target.machineId }) else { throw CoreError.invalidIdentity }
            if selected?.machineId != mac.machineId { try connect(mac) }
            guard let current = store else { throw CoreError.disconnected }
            current.stop()
            do { try await current.refresh(scope: .all) }
            catch { current.start(scope: .all); throw error }
            guard let active = store, current === active, selected?.machineId == target.machineId else { return }
            guard foreground else { deferredNavigation = opaque; return }
            current.start(scope: .all)
            navigationTarget = target
            closeTerminal()
            destination = AppAttention(target: target)
        } catch { self.error = error.localizedDescription }
    }

    func openTerminal(_ key: EntityKey) {
        guard foreground, let store, store.connection == .connected, let client,
              let descriptor = store.snapshot?.terminals.first(where: { $0.key == key }) else {
            error = "Reconnect and refresh before opening this terminal."; return
        }
        closeTerminal()
        terminal = AppTerminal(session: TerminalSession(client: client, terminal: descriptor))
    }
    func closeTerminal(revoked: Bool = false) {
        if revoked { terminal?.session.revoke() } else { terminal?.session.stop() }
        terminal = nil
    }
    func connectionChanged(_ connection: SnapshotStore.Connection) {
        if case .pairingRequired = connection { closeTerminal(revoked: true); destination = nil }
        else if case .offline = connection { closeTerminal() }
        else if connection == .stopped && foreground { closeTerminal() }
    }
}

struct AppTerminal: Identifiable {
    let id = UUID()
    let session: TerminalSession
}
struct AppAttention: Identifiable {
    let id = UUID()
    let target: NavigationTarget
}

@MainActor final class AppForegroundAlertSink: ForegroundAlertSink {
    private let sink = LocalAlertSink()
    func authorization() async -> UNAuthorizationStatus { await sink.authorization() }
    func requestAuthorization() async throws -> Bool { try await sink.requestAuthorization() }
    func deliver(_ event: AttentionEvent) async throws {
        guard UIApplication.shared.applicationState == .active else { return }
        try await sink.deliver(event)
    }
}
