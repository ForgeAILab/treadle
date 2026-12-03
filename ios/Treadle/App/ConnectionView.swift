import SwiftUI

struct ConnectionView: View {
    @Bindable var model: ConnectionModel
    var canDismiss = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @State private var scanning = false
    @State private var qr: PairingQR?
    @State private var scanError: String?
    @State private var confirmForget = false
    var body: some View {
        NavigationStack {
            Form {
                if model.fixtureMode { Section { MacLabel("Sample data", .testTube) } }
                if !isSubmitting, let mac = model.selected, let store = model.store {
                    Section {
                        if model.macs.count > 1 {
                            Picker("Mac", selection: Binding(get: { mac.machineId }, set: { id in
                                if let selected = model.macs.first(where: { $0.machineId == id }) {
                                    do { try model.connect(selected) } catch { model.error = error.localizedDescription }
                                }
                            })) { ForEach(model.macs, id: \.machineId) { mac in Text(mac.name).tag(mac.machineId) } }
                                .frame(minHeight: 44)
                        }
                        ConnectionHeader(name: mac.name, state: store.connection, capturedAt: store.snapshot?.capturedAt)
                        Text(mac.origin).font(.subheadline).textSelection(.enabled)
                        if let snapshot = store.snapshot { Text("\(snapshot.projects.count) open projects") }
                        if case .offline = store.connection { ActionButton(title: "Retry") { store.start(scope: store.scope) } }
                        if case .pairingRequired = store.connection { Text("Forget this Mac, then scan a new code.") }
                    }
                    Section("Foreground alerts") {
                        Toggle("Notify while app is open", isOn: Binding(get: { model.alerts.enabled }, set: { enabled in Task { await model.setAlerts(enabled) } }))
                            .frame(minHeight: 44)
                        Text(permission).font(.subheadline).foregroundStyle(TreadleTheme.secondaryInk)
                        Text("New alerts require Treadle to be open on your iPhone.").font(.subheadline)
                    }
                    Section { ActionButton(title: "Forget Mac", role: .destructive) { confirmForget = true }.accessibilityIdentifier("forget-mac") }
                    Section {
                        Text(pairingDisclosure).font(.subheadline)
                        ActionButton(title: "Pair another Mac") { scanning = true }.disabled(isSubmitting)
                    }
                    #if DEBUG
                    if model.fixtureMode { Section { NavigationLink("Shared rows") { FoundationHarness(store: store) }.frame(minHeight: 44) } }
                    #endif
                } else if !isSubmitting {
                    Section {
                        Text("Connect to Treadle on your Mac over Tailscale.").font(.subheadline)
                        Text("Connect Tailscale on both devices. In Treadle Settings on your Mac, turn on Remote access, then scan its QR code.").font(.subheadline)
                        Text(pairingDisclosure).font(.subheadline)
                        ActionButton(title: "Pair a Mac") { scanning = true }.disabled(isSubmitting)
                        #if DEBUG
                        if model.fixtureMode, ProcessInfo.processInfo.arguments.contains("--pairing-test") {
                            ActionButton(title: "Scan sample QR") { scanSampleQR() }.disabled(isSubmitting)
                        }
                        #endif
                    }
                    if !model.macs.isEmpty {
                        Section("Paired Macs") {
                            ForEach(model.macs, id: \.machineId) { mac in
                                TreadleRow(title: mac.name, subtitle: mac.origin) { do { try model.connect(mac) } catch { model.error = error.localizedDescription } }
                            }
                        }
                    }
                }
                Section { NavigationLink("Acknowledgements") { AcknowledgementsView() }.frame(minHeight: 44) }
                if let qr, isSubmitting {
                    Section("Pairing address") {
                        Text(qr.origin).textSelection(.enabled)
                        Text("The QR pins your Mac's certificate. Treadle checks that identity before connecting.")
                        ProgressView { Text("Connecting…").foregroundStyle(.primary) }
                            .accessibilityIdentifier("pairing-connecting")
                        ActionButton(title: "Cancel pairing") { self.qr = nil; model.pairing.reset() }
                    }
                }
                if case .failed(let message) = model.pairing.state {
                    Section { LoadStateView(state: .error(message)) { model.pairing.reset(); scanning = true } }
                }
                if let error = scanError ?? model.error { Section { LoadStateView(state: .error(error)) { scanError = nil; model.error = nil; model.restore() } } }
            }
            .font(.subheadline).navigationTitle("Treadle").navigationBarTitleDisplayMode(.inline)
            .toolbar { if canDismiss { ToolbarItem(placement: .confirmationAction) {
                Button("Done") { dismiss() }.frame(minHeight: 44)
            } } }
            .sheet(isPresented: $scanning) {
                QRScanner(onCode: scan)
            }
            .confirmationDialog("Forget \(model.selected?.name ?? "Mac")?", isPresented: $confirmForget, titleVisibility: .visible) {
                Button("Forget Mac", role: .destructive) { model.forgetSelected() }.accessibilityIdentifier("forget-confirm")
            } message: { Text("Deletes pairing and drafts from this iPhone. Revoke this device on your Mac to remove its server access record.") }
            .task { await model.observePermission() }
            .onChange(of: scenePhase) { _, phase in
                if phase != .active { scanning = false; qr = nil }
            }
        }
    }
    private func scan(_ code: String) {
        guard !isSubmitting else { return }
        do {
            let value = try Wire.decode(PairingQR.self, from: Data(code.utf8))
            try value.validate(now: Int64(Date().timeIntervalSince1970 * 1000))
            qr = value; scanError = nil
            Task {
                let connected = await model.pair(value, deviceName: UIDevice.current.name)
                if !isSubmitting { qr = nil }
                if canDismiss, connected { dismiss() }
            }
        } catch { scanError = error.localizedDescription }
    }
    #if DEBUG
    private func scanSampleQR() {
        do {
            let fixture = try MobileFixtures().decode(PairingQR.self, "pairing/qr.json")
            let value: [String: JSONValue] = ["version": .number(1), "origin": .string(fixture.origin),
                "machine_id": .string(fixture.machineId), "secret": .string(fixture.secret),
                "tls_spki_sha256": .string(fixture.tlsSpkiSha256),
                "expires_at": .number(floor(Date().timeIntervalSince1970 * 1000) + 120000)]
            scan(String(decoding: try Wire.encode(value), as: UTF8.self))
        } catch { scanError = error.localizedDescription }
    }
    #endif
    private var isSubmitting: Bool { if case .submitting = model.pairing.state { true } else { false } }
    private var pairingDisclosure: String { "Scanning allows access to all open projects, responses, approvals, merges and terminal typing. Terminal typing can execute commands." }
    private var permission: String {
        switch model.notificationStatus {
        case .authorized: "Notifications allowed"
        case .denied: "Notifications off in Settings"
        case .notDetermined: "Permission not requested"
        default: "Notification permission is limited"
        }
    }
}

#if DEBUG
struct FoundationHarness: View {
    let store: SnapshotStore
    @State private var selected: RemoteTask?
    @State private var mode = "Steps"
    @State private var retries = 0
    var body: some View {
        List {
            Section("Sample states") {
                SecondaryPicker(title: "Content", choices: [("Steps", "Steps"), ("Changes", "Changes")], selection: $mode)
                Text("Selected: \(mode)")
                LoadStateView(state: .loading("Loading work…"))
                LoadStateView(state: .empty("Nothing needs you"))
                LoadStateView(state: .error("Mac unavailable")) { retries += 1 }
                Text("Retries: \(retries)")
            }
            ForEach(store.snapshot?.projects ?? [], id: \.projectId) { project in
                Section(project.name) {
                    ForEach((store.snapshot?.tasks ?? []).filter { $0.projectId == project.projectId }, id: \.id) { task in
                        TreadleRow(title: task.title, subtitle: "\(task.workspaceStatus.name) · \(task.progress.done)/\(task.progress.total)") { selected = task }
                    }
                }
            }
        }
        .navigationTitle("Shared rows").navigationBarTitleDisplayMode(.inline)
        .sheet(item: Binding(get: { selected.map(TaskSelection.init) }, set: { if $0 == nil { selected = nil } })) { item in
            NavigationStack {
                Form { Text(item.task.title); StatusLabel(status: item.task.workspaceStatus); Text(item.task.workspaceStatus.detail) }
                    .navigationTitle("Task status").navigationBarTitleDisplayMode(.inline)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { selected = nil }.frame(minHeight: 44) } }
            }
        }
    }
    private struct TaskSelection: Identifiable { let task: RemoteTask; var id: EntityKey { task.key }; init(_ task: RemoteTask) { self.task = task } }
}
#endif
