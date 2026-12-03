use super::*;

impl Settings {
    pub(super) fn notifications_page(&self, cx: &mut Context<Self>) -> Div {
        div()
            .child(self.section("TASK EVENTS"))
            .child(self.toggle_row(
                "notify-waiting",
                "Waiting for your input",
                "",
                self.draft.notify.waiting,
                cx,
            ))
            .child(self.toggle_row(
                "notify-stuck",
                "Stuck without progress",
                "",
                self.draft.notify.stuck,
                cx,
            ))
            .child(self.toggle_row(
                "notify-done",
                "Task finished",
                "",
                self.draft.notify.done,
                cx,
            ))
            .child(self.toggle_row(
                "notify-hold",
                "Hold updates while you type",
                "Waiting, stuck and plan approval notifications arrive immediately.",
                self.draft.hold_updates(),
                cx,
            ))
    }
}
