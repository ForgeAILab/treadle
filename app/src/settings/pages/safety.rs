use super::*;

impl Settings {
    pub(super) fn safety_page(&self, cx: &mut Context<Self>) -> Div {
        div().child(self.section("APPROVAL POLICY"))
                .child(self.toggle_row("allow-yolo", "Allow yolo approval", "", self.draft.allow_yolo, cx))
                .child(metadata("Yolo allows agents to run commands and edit files without approval or sandbox protection."))
    }
}
