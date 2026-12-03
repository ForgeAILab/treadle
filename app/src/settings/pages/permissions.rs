use super::*;

impl Settings {
    pub(super) fn permissions_page(&self, cx: &mut Context<Self>) -> Div {
        use crate::permissions::{self, Grant};
        div()
            .flex()
            .flex_col()
            .child(self.section("COMPUTER USE"))
            .children(
                [Grant::ScreenRecording, Grant::Accessibility]
                    .into_iter()
                    .map(|grant| {
                        div()
                            .id(SharedString::from(format!(
                                "settings-permission-{}",
                                grant.name()
                            )))
                            .child(
                                permissions::grant_row_with(
                                    grant,
                                    permissions::current_row_state(grant, cx),
                                    "settings-grant",
                                    self.row_error(grant.name())
                                        .map(permissions::GrantError::Label),
                                    cx.listener(move |view, _, _, cx| {
                                        view.row_errors.remove(grant.name());
                                        if let Err(error) = permissions::apply(grant, cx) {
                                            view.row_errors.insert(grant.name().into(), error);
                                        }
                                        cx.notify();
                                    }),
                                    cx.listener(|view, _, _, cx| {
                                        view.row_errors.remove("Screen Recording");
                                        if let Err(error) = permissions::reopen(cx) {
                                            view.row_errors
                                                .insert("Screen Recording".into(), error);
                                        }
                                        cx.notify();
                                    }),
                                )
                                .when(self.last_row(grant.name()), |row| row.border_b_0()),
                            )
                            .anchor_scroll(
                                self.row_anchors
                                    .get(&format!("{:?}/{}", self.page, grant.name()))
                                    .cloned(),
                            )
                            .when(!self.row_matches(grant.name()), |row| row.hidden())
                    }),
            )
    }
}
