use super::*;

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.page == Page::Terminal && self.baseline.is_some() && !self.terminal_fonts_loaded {
            self.rebuild_terminal_selects(window, cx);
        }
        self.sync_scope(window, cx);
        self.rebuild_project_picker(window, cx);
        if self.baseline.is_some()
            && !self.load_state.busy()
            && let Some(query) = self.launch_query.take()
        {
            self.search
                .update(cx, |search, cx| search.set_value(query.clone(), window, cx));
            self.query = query;
            self.search_changed(window, cx);
        }
        if self.baseline.is_some()
            && !self.load_state.busy()
            && let Some(name) = self.launch_profile.take()
        {
            if self.profiles().iter().any(|profile| profile.name == name) {
                self.edit(Some(name), window, cx);
            } else {
                self.error = Some(format!("Profile {name} was not found."));
            }
        }
        self.apply_fixture_selection(window, cx);
        if self.page != Page::Remote {
            self.remote.update(cx, |view, _| view.deactivate());
        }
        let content = if !self.query.trim().is_empty()
            && !self
                .search_entries()
                .iter()
                .any(|row| row.score(&self.query).is_some())
        {
            div().child(
                metadata(format!("No settings match “{}”.", self.query)).id("settings-no-results"),
            )
        } else if self.page == Page::Settled {
            self.settled_page(cx)
        } else if self.baseline.is_some() {
            match self.page {
                Page::Profiles => self.profiles_page(window, cx),
                Page::Memory => self.memory_page(cx),
                Page::Terminal => self.terminal_page(cx),
                Page::Review => self.review_page(cx),
                Page::Merge => self.merge_page(cx),
                Page::Skills => self.agent_skills(cx),
                Page::Monitor => self.monitor_page(cx),
                Page::Workspaces => self.workspaces_page(cx),
                Page::Settled => unreachable!(),
                Page::Safety => self.safety_page(cx),
                Page::Notifications => self.notifications_page(cx),
                Page::Delivery => self.delivery_page(div(), cx),
                Page::Permissions => self.permissions_page(cx),
                Page::Projects => self.projects_page(cx),
                Page::Remote => self.remote_page(window, cx),
            }
        } else if self.page == Page::Skills {
            self.agent_skills(cx)
        } else if self.page == Page::Delivery {
            self.delivery_page(div(), cx)
        } else if self.page == Page::Permissions {
            self.permissions_page(cx)
        } else if self.page == Page::Projects {
            self.projects_page(cx)
        } else if self.page == Page::Remote {
            self.remote_page(window, cx)
        } else {
            div()
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .key_context("TreadleSettings")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if view.remote.update(cx, |remote, cx| remote.escape(cx))
                        || view.cancel_profile_delete(cx)
                        || view.close_picker(window, cx)
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                    } else if !gpui_kit::base::GlobalState::is_in_deferred_context(cx) {
                        view.escape(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }
            }))
            .on_action(|_: &crate::workbench::CloseSettings, window, _| window.remove_window())
            .on_action(
                cx.listener(|view, _: &crate::workbench::EscapeSettings, window, cx| {
                    if !view.remote.update(cx, |remote, cx| remote.escape(cx))
                        && !view.cancel_profile_delete(cx)
                    {
                        view.escape(window, cx);
                    }
                }),
            )
            .child(
                TitleBar::new()
                    .inset(false)
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(NAV_WIDTH))
                    .h(px(TITLE_HEIGHT))
                    .pt_0()
                    .pl(px(if cfg!(target_os = "macos") {
                        TRAFFIC_LIGHT_PADDING
                    } else {
                        SPACE_3
                    }))
                    .bg(rgb(PANEL)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_stretch()
                    .child(self.nav(cx))
                    .child(
                        div()
                            .id("settings-page")
                            .role(AccessibleRole::Group)
                            .aria_label(self.page.label())
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .tab_group()
                            .tab_index(1)
                            .child(self.settings_header(cx))
                            .child(self.config_banner(cx))
                            .when(self.page == Page::Settled, |page| {
                                page.child(self.settled_toolbar())
                            })
                            .when(
                                self.load_state.busy()
                                    && self.baseline.is_none()
                                    && !self.page.app_wide(),
                                |view| {
                                    view.child(
                                        page_status().child(
                                            metadata("Loading settings…")
                                                .id("settings-loading")
                                                .role(AccessibleRole::Label)
                                                .aria_label("Loading settings…"),
                                        ),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "settings-scroll-{}",
                                        self.page.label()
                                    )))
                                    .flex_1()
                                    .min_h_0()
                                    .tab_group()
                                    .tab_index(2)
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scrolls[&self.page])
                                    .px(px(SETTINGS_CONTENT_PADDING))
                                    .pb(px(SETTINGS_SECTION_SPACE))
                                    .child(content),
                            ),
                    ),
            )
    }
}
