import XCTest
import SwiftUI
@testable import Treadle

@MainActor final class I2ScreenTests: XCTestCase {
    private var window: UIWindow?

    func testFeatureScreensInBothAppearancesWithLargeText() async throws {
        let rig = try await DecisionTestRig()
        for dark in [false, true] {
            let appearance = dark ? "dark-large" : "light-large"
            try await capture("needs-\(appearance)", dark: dark,
                              view: NeedsView(session: rig.session, macName: "Fixture Mac", sampleData: true, openTerminal: { _ in }))
            let permission = try XCTUnwrap(rig.session.store.snapshot?.needs.first { $0.kind == "permission" })
            try await capture("permission-\(appearance)", dark: dark, bottom: true,
                              view: sample(NeedDetailView(need: permission, session: rig.session, openTerminal: { _ in })))
            let reply = try XCTUnwrap(rig.session.store.snapshot?.needs.first { $0.kind == "reply" })
            rig.session.actions.drafts[reply.key] = "Include the JSON fixture.\nKeep the VT bytes unchanged."
            try await capture("reply-\(appearance)", dark: dark,
                              view: sample(NeedDetailView(need: reply, session: rig.session, openTerminal: { _ in })))

            let plan = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
            await plan.load()
            XCTAssertNil(plan.error)
            try await capture("plan-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: plan)))
            let review = ApprovalDetailModel(key: try rig.task("t45").key, session: rig.session, isReview: true)
            await review.load()
            review.note = "Please verify the fixture output."
            try await capture("review-\(appearance)", dark: dark, bottom: true, view: sample(ApprovalDetailView(model: review)))
            try await capture("merge-queue-\(appearance)", dark: dark,
                              view: MergeView(session: rig.session, macName: "Fixture Mac", sampleData: true))
            let merge = MergeDetailModel(key: try rig.task("t46").key, session: rig.session)
            await merge.load()
            XCTAssertNil(merge.error)
            try await capture("merge-preview-\(appearance)", dark: dark, view: sample(MergeDetailView(model: merge)))
            try await capture("merge-actions-\(appearance)", dark: dark, bottom: true, view: sample(MergeDetailView(model: merge)))
            let held = MergeDetailModel(key: try rig.task("t47").key, session: rig.session)
            await held.load()
            try await capture("merge-retry-\(appearance)", dark: dark, bottom: true, view: sample(MergeDetailView(model: held)))
        }
        window?.isHidden = true; window = nil
    }

    func testLoadingEmptyOfflineAndDeliveryStates() async throws {
        let rig = try await DecisionTestRig()
        try await capture("states-light-large", dark: false, view: NavigationStack {
            List {
                Section("Sample data") {
                    LoadStateView(state: .loading("Loading needs…"))
                    LoadStateView(state: .empty("Nothing needs you"))
                    LoadStateView(state: .error("Mac unavailable")) {}
                    ForEach(["Delivered", "Steered", "Queued", "Held", "Unverified", "Failed"], id: \.self) { Text($0) }
                }
            }.navigationTitle("States")
        })
        rig.session.store.stop()
        XCTAssertFalse(rig.session.canAct)
        try await capture("cached-dark-large", dark: true,
                          view: NeedsView(session: rig.session, macName: "Fixture Mac", sampleData: true, openTerminal: { _ in }))
        window?.isHidden = true; window = nil
    }

    func testPlanDocumentsAndFailureStatesInBothAppearances() async throws {
        for dark in [false, true] {
            let appearance = dark ? "dark-large" : "light-large"
            let rig = try await DecisionTestRig()
            let model = ApprovalDetailModel(key: try rig.task("t44").key, session: rig.session, isReview: false)
            await model.load()
            XCTAssertTrue(model.canAct)
            try await capture("t300-proposal-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: model)))
            model.selectedDocumentPath = model.documents[1].path
            XCTAssertEqual(model.selectedDocument?.shortName, "validation.md")
            try await capture("t300-validation-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: model)))
            model.note = "Please keep the byte limits explicit."
            try await capture("t300-steps-\(appearance)", dark: dark, bottom: true, view: sample(ApprovalDetailView(model: model)))
            rig.transport.scripted = [try rig.plan("plans/unavailable.json")]
            await model.load()
            model.selectedDocumentPath = model.documents[1].path
            XCTAssertFalse(model.canAct)
            try await capture("t300-oversized-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: model)))
            model.selectedDocumentPath = model.documents[0].path
            try await capture("t300-missing-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: model)))
            rig.transport.scripted = [try rig.fixtures.response("plans/exchanges.json", named: "no_longer_pending")]
            await model.load()
            try await capture("t300-read-error-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: model)))
            rig.transport.planDelay = .seconds(30)
            let loading = Task { await model.load() }
            await Task.yield()
            XCTAssertTrue(model.loading)
            try await capture("t300-loading-\(appearance)", dark: dark, view: sample(ApprovalDetailView(model: model)))
            loading.cancel(); await loading.value
        }
        window?.isHidden = true; window = nil
    }

    private func sample<V: View>(_ view: V) -> some View {
        NavigationStack {
            VStack(spacing: 0) {
                Text("Sample data").font(.caption).padding(4)
                    .frame(maxWidth: .infinity).background(Color(uiColor: .systemBackground))
                view
            }
        }
    }

    private func capture<V: View>(_ name: String, dark: Bool, bottom: Bool = false, view: V) async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        window?.isHidden = true
        let window = UIWindow(windowScene: scene)
        let host = UIHostingController(rootView: view.environment(\.dynamicTypeSize, .accessibility3))
        window.rootViewController = host
        window.overrideUserInterfaceStyle = dark ? .dark : .light
        self.window = window
        window.makeKeyAndVisible()
        try await Task.sleep(for: .milliseconds(500))
        window.layoutIfNeeded()
        if bottom, let scroll = findScroll(in: host.view) {
            for _ in 0..<8 {
                let y = max(-scroll.adjustedContentInset.top, scroll.contentSize.height - scroll.bounds.height + scroll.adjustedContentInset.bottom)
                scroll.setContentOffset(CGPoint(x: 0, y: y), animated: false)
                try await Task.sleep(for: .milliseconds(100))
                scroll.layoutIfNeeded()
            }
        }
        XCTAssertGreaterThan(window.bounds.width, 300)
        let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        let attachment = XCTAttachment(image: image)
        attachment.name = name; attachment.lifetime = .keepAlways
        add(attachment)
        let documents = try XCTUnwrap(FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first)
        let done = documents.appendingPathComponent("i2-capture-done")
        try? FileManager.default.removeItem(at: done)
        try Data(name.utf8).write(to: documents.appendingPathComponent("i2-capture-ready"), options: .atomic)
        if FileManager.default.fileExists(atPath: documents.appendingPathComponent("i2-capture-active").path) {
            var captured = false
            for _ in 0..<100 {
                if (try? String(contentsOf: done, encoding: .utf8)) == name { captured = true; break }
                try await Task.sleep(for: .milliseconds(100))
            }
            XCTAssertTrue(captured, "simctl capture must finish before changing screens: \(name)")
        } else { try await Task.sleep(for: .seconds(1)) }
    }
    private func findScroll(in view: UIView) -> UIScrollView? {
        if let scroll = view as? UIScrollView { return scroll }
        return view.subviews.lazy.compactMap { self.findScroll(in: $0) }.first
    }
}
