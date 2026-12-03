use super::*;

impl Settings {
    pub(super) fn delivery_page(&self, page: Div, cx: &mut Context<Self>) -> Div {
        page.child(self.section("DESKTOP"))
            .child(
                self.setting_row(
                    "test-notifications",
                    "Test desktop notifications",
                    "",
                    Button::new("test-notification")
                        .outline()
                        .label("Send test notification")
                        .accessibility_label("Send test desktop notification")
                        .h(px(ROW))
                        .px(px(SPACE_2))
                        .disabled(self.testing_notification)
                        .on_click(cx.listener(|view, _, _, cx| view.test_notification(cx))),
                ),
            )
            .child(div().h(px(ROW * 2.)).py(px(SPACE_1)).child(metadata(
                self.notification_result.clone().unwrap_or_default(),
            )))
    }
}

impl Settings {
    fn test_notification(&mut self, cx: &mut Context<Self>) {
        if self.testing_notification {
            return;
        }
        self.testing_notification = true;
        self.notification_result = None;
        let reports = crate::notifications::deliver(vec![crate::notifications::Notification {
            task_id: "root".into(),
            task_title: "Treadle".into(),
            body: "Test notification from Treadle".into(),
        }]);
        cx.spawn(async move |view, cx| {
            if let Ok(report) = reports.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.testing_notification = false;
                    view.notification_result = Some(report);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
