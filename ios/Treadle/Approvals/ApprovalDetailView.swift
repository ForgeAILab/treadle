import SwiftUI

struct ApprovalDetailView: View {
    @State var model: ApprovalDetailModel
    @State private var comment = ""
    @State private var commentTarget = ""
    @State private var sendingPlanBack = false
    private var note: Binding<String> { Binding(get: { model.note }, set: { model.note = $0 }) }

    var body: some View {
        Form {
            DecisionConnectionWarning(session: model.session)
            if model.isReview && model.loading { LoadStateView(state: .loading("Loading context…")) }
            if model.isReview, let error = model.error {
                LoadStateView(state: .error(error)) { Task { await model.load() } }
            }
            if let detail = model.detail {
                Section {
                    Text(detail.title).font(.subheadline.weight(.semibold)).lineLimit(2)
                    if let task = model.session.store.snapshot?.tasks.first(where: { $0.key == model.key }) {
                        StatusLabel(status: task.workspaceStatus)
                    }
                }
            }
            if !model.isReview { PlanDocumentSection(model: model) }
            if let detail = model.detail {
                if !model.isReview {
                    Section("Plan notes") {
                        Text(detail.plan.state.capitalized)
                        ForEach(Array((detail.plan.notes ?? []).enumerated()), id: \.offset) { _, note in CompactText(text: note, title: "Plan note") }
                        if let unavailable = detail.plan.unavailable { CompactText(text: unavailable, title: "Plan") }
                    }
                }
                Section(model.isReview ? "Work and checks" : "Proposed steps") {
                    ForEach(detail.steps, id: \.id) { step in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(step.title).font(.subheadline).lineLimit(2)
                            if model.isReview { Text(step.status.capitalized).font(.caption) }
                            let details = [step.summary, step.note, step.verification].compactMap { $0 }.joined(separator: "\n")
                            if !details.isEmpty { CompactText(text: details, title: "Step \(step.id)") }
                        }.accessibilityElement(children: .combine)
                    }
                    if let summary = detail.review?.summary { CompactText(text: summary, title: "Review summary") }
                    if let task = model.session.store.snapshot?.tasks.first(where: { $0.key == model.key }), let check = task.check {
                        StatusLabel(check: check, workspaceStatus: task.workspaceStatus)
                        if check.logAvailable {
                            NavigationLink("Check log") { RetainedLogView(key: model.key, kind: "check", client: model.session.client) }
                                .frame(minHeight: 44)
                        }
                    }
                }
                if model.isReview {
                    Section("Reviewed files") {
                        if model.report?.files.isEmpty == true { Text("No changed files") }
                        ForEach(model.report?.files ?? [], id: \.path) { file in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(file.path).lineLimit(2).textSelection(.enabled)
                                Text("+\(file.insertions)  −\(file.deletions)").font(.caption)
                                if let note = file.note { CompactText(text: note, title: "File note") }
                            }
                        }
                    }
                    Section("Evidence") {
                        if model.evidence.isEmpty { Text("No attached evidence") }
                        ForEach(model.evidence) { evidence in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(evidence.label ?? evidence.id).font(.subheadline).lineLimit(2)
                                if let plain = evidence.plain { BoardCode(text: plain) }
                                else { Text("Image evidence is available on your Mac.").font(.subheadline) }
                            }
                        }
                    }
                    Section("Comments") {
                        ForEach(model.comments) { entry in CompactText(text: entry.note, title: "Comment") }
                        Picker("About", selection: $commentTarget) {
                            Text("Choose").tag("")
                            ForEach(detail.steps, id: \.id) { step in Text("Step \(step.id)").tag("step:\(step.id)") }
                            ForEach(model.evidence) { evidence in Text(evidence.label ?? evidence.id).tag("evidence:\(evidence.id)") }
                        }.frame(minHeight: 44)
                        TextField("Comment", text: $comment, axis: .vertical).lineLimit(2...6)
                        ActionButton(title: "Add comment") {
                            let parts = commentTarget.split(separator: ":", maxSplits: 1).map(String.init)
                            model.comments.append(ReviewComment(step: parts.first == "step" ? parts.last : nil,
                                                                evidence: parts.first == "evidence" ? parts.last : nil, note: comment))
                            comment = ""
                        }.disabled(commentTarget.isEmpty || comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !model.canAct)
                    }
                }
                Section("Decision") {
                    if model.isReview || sendingPlanBack {
                        TextField(model.isReview ? "Review note" : "Plan feedback", text: note, axis: .vertical)
                            .lineLimit(2...6).disabled(model.session.actions.isPending)
                    }
                    if !sendingPlanBack {
                        ActionButton(title: model.isReview ? "Approve" : "Approve plan", pending: model.session.actions.isPending) {
                            Task { await model.submit(approve: true) }
                        }.disabled(!model.canAct)
                    }
                    ActionButton(title: model.isReview ? "Request changes" : "Send back", role: .destructive) {
                        if !model.isReview && !sendingPlanBack { sendingPlanBack = true }
                        else { Task { await model.submit(approve: false) } }
                    }.disabled(!model.canAct || ((model.isReview ? model.comments.isEmpty : sendingPlanBack)
                        && model.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
                    if sendingPlanBack {
                        ActionButton(title: "Cancel") { sendingPlanBack = false }
                            .disabled(model.session.actions.isPending)
                    }
                }
                if model.changed { Section { Text("The plan or tree changed. Refresh and review the new context.") } }
            }
            DecisionFeedback(session: model.session, refreshed: { Task { await model.load() } })
        }
        .compactDetails()
        .navigationTitle(model.isReview ? "Review" : "Plan")
        .navigationBarTitleDisplayMode(.inline)
        .task { if model.detail == nil && model.error == nil { await model.load() } }
    }
}
