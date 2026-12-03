use super::*;
use gpui_cn::MenuItem;

pub(super) fn url(port: u16) -> String {
    format!("http://localhost:{port}")
}

pub(super) fn open_label(port: u16) -> String {
    format!("Open localhost:{port}")
}

pub(super) fn chip_label(ports: &[u16]) -> String {
    match ports {
        [] => String::new(),
        [port] => format!(":{port}"),
        [a, b] => format!(":{a} :{b}"),
        [port, rest @ ..] => format!(":{port} +{}", rest.len()),
    }
}

pub(super) fn chip(id: String, ports: &[u16]) -> AnyElement {
    if ports.is_empty() {
        return div().into_any_element();
    }
    let mut content = div().flex().items_center().gap(px(SPACE_1));
    for &port in if ports.len() == 2 { ports } else { &ports[..1] } {
        let label = if ports.len() > 2 {
            chip_label(ports)
        } else {
            format!(":{port}")
        };
        content = content.child(
            Button::new(SharedString::from(format!("{id}-{port}")))
                .ghost()
                .h(px(CONTROL))
                .px(px(SPACE_1))
                .min_w_0()
                .flex_none()
                .text_size(px(DETAIL_TEXT))
                .text_color(rgb(MUTED))
                .font_family("JetBrains Mono")
                .accessibility_label(open_label(port))
                .tooltip(open_label(port))
                .label(label)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url(port));
                }),
        );
    }
    content.into_any_element()
}

pub(super) fn menu_items(ports: &[u16]) -> Vec<MenuEntry> {
    let mut items = Vec::new();
    for &port in ports {
        items.push(
            MenuItem::new(
                SharedString::from(format!("port-open-{port}")),
                format!("Open localhost:{port}"),
            )
            .on_select(move |_, cx| cx.open_url(&url(port)))
            .into(),
        );
        items.push(
            MenuItem::new(
                SharedString::from(format!("port-copy-{port}")),
                format!("Copy URL :{port}"),
            )
            .on_select(move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(url(port))))
            .into(),
        );
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    #[test]
    fn chips_keep_ports_compact_and_handoff_exact_localhost_urls() {
        assert_eq!(chip_label(&[3000]), ":3000");
        assert_eq!(chip_label(&[3000, 4000]), ":3000 :4000");
        assert_eq!(chip_label(&[3000, 4000, 5000]), ":3000 +2");
        assert_eq!(url(3000), "http://localhost:3000");
    }

    struct Host;
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(chip("test-port".into(), &[3000, 4000, 5000]))
        }
    }
    #[gpui_kit::test]
    fn clicking_a_chip_hands_its_url_to_the_system(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.open_window(size(px(400.), px(200.)), |window, cx| {
            let host = cx.new(|_| Host);
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
            window.render_frame(cx);
            window.click("test-port-3000", cx);
        })
        .unwrap();
        assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:3000"));
    }
}
