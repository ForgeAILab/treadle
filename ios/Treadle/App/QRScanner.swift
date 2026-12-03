@preconcurrency import AVFoundation
import SwiftUI

private final class CameraCapture: @unchecked Sendable {
    let session = AVCaptureSession()
    let output = AVCaptureMetadataOutput()
    private let queue = DispatchQueue(label: "dev.treadle.iphone.camera")
    func configure() async -> Bool {
        await withCheckedContinuation { continuation in
            queue.async { [self] in
                guard let camera = AVCaptureDevice.default(for: .video),
                      let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input),
                      session.canAddOutput(output) else { continuation.resume(returning: false); return }
                session.beginConfiguration(); session.addInput(input); session.addOutput(output)
                output.metadataObjectTypes = [.qr]; session.commitConfiguration()
                continuation.resume(returning: true)
            }
        }
    }
    func start() { queue.async { [self] in if !session.isRunning { session.startRunning() } } }
    func stop() { queue.async { [self] in if session.isRunning { session.stopRunning() } } }
}
private final class ScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    let capture = CameraCapture()
    var onCode: ((String) -> Void)?
    var onError: ((String) -> Void)?
    var preview: AVCaptureVideoPreviewLayer?
    var delivered = false
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        Task { [weak self] in
            guard let self else { return }
            guard await AVCaptureDevice.requestAccess(for: .video) else {
                onError?("Camera access is off. Enable it in Settings to scan your Mac's code."); return
            }
            guard await capture.configure() else { onError?("The camera is unavailable. Scan again on an iPhone."); return }
            guard view.window != nil else { return }
            capture.output.setMetadataObjectsDelegate(self, queue: .main)
            let preview = AVCaptureVideoPreviewLayer(session: capture.session)
            preview.videoGravity = .resizeAspectFill; preview.frame = view.bounds
            view.layer.addSublayer(preview); self.preview = preview; capture.start()
        }
    }
    override func viewDidLayoutSubviews() { super.viewDidLayoutSubviews(); preview?.frame = view.bounds }
    override func viewDidDisappear(_ animated: Bool) { super.viewDidDisappear(animated); capture.stop() }
    nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput metadataObjects: [AVMetadataObject], from connection: AVCaptureConnection) {
        guard let code = (metadataObjects.first as? AVMetadataMachineReadableCodeObject)?.stringValue else { return }
        Task { @MainActor [weak self] in
            guard let self, !delivered else { return }
            delivered = true; capture.stop(); onCode?(code)
        }
    }
}
private struct CameraPreview: UIViewControllerRepresentable {
    let onCode: (String) -> Void; let onError: (String) -> Void
    func makeUIViewController(context: Context) -> ScannerController {
        let controller = ScannerController(); controller.onCode = onCode; controller.onError = onError; return controller
    }
    func updateUIViewController(_ uiViewController: ScannerController, context: Context) {}
    static func dismantleUIViewController(_ uiViewController: ScannerController, coordinator: ()) { uiViewController.capture.stop() }
}
struct QRScanner: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var error: String?
    let onCode: (String) -> Void
    var body: some View {
        NavigationStack {
            Group {
                if let error {
                    Form {
                        Text(error)
                        ActionButton(title: "Open Settings") { openURL(URL(string: UIApplication.openSettingsURLString)!) }
                        ActionButton(title: "Scan again") { self.error = nil }
                    }
                } else {
                    CameraPreview(onCode: { onCode($0); dismiss() }, onError: { error = $0 })
                        .overlay(alignment: .bottom) {
                            Text("Scan the QR in Treadle Settings → Remote access on your Mac.")
                                .font(.subheadline).padding(16).background(.regularMaterial)
                        }
                }
            }
            .navigationTitle("Scan Mac code")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() }.frame(minHeight: 44) } }
        }
    }
}
