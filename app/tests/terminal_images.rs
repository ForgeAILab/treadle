use gpui_cn::terminal::{
    Engine, EngineOptions, FixtureSource, FrameHandle, FrameSink, FrameSource, StartOptions,
    StreamSource, TerminalFrame, TerminalInput, Viewport,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RED: &[u8] = b"\x1b_Ga=T,f=32,s=1,v=1,i=7,p=1,c=2,r=3,C=1;/wAA/w==\x1b\\";

fn wait(
    sink: &FrameSink,
    handle: &dyn FrameHandle,
    done: impl Fn(&TerminalFrame) -> bool,
) -> Arc<TerminalFrame> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(snapshot) = sink.take() {
            handle.request_frame();
            if done(&snapshot.frame) {
                return snapshot.frame.clone();
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("image frame timed out");
}

fn frame(bytes: &[u8]) -> std::sync::Arc<gpui_cn::terminal::TerminalFrame> {
    let (sink, _wake) = FrameSink::new();
    let handle = Box::new(FixtureSource::new(bytes))
        .start(
            sink.clone(),
            StartOptions::default().with_viewport(Viewport::new(20, 10, 8, 16).unwrap()),
        )
        .unwrap();
    let snapshot = sink.take().expect("fixture frame");
    handle.close();
    snapshot.frame.clone()
}

#[test]
fn rgba_placements_keep_cells_crop_scale_pixels_and_z_order() {
    let frame = frame(b"\x1b[3;4H\x1b_Ga=T,f=32,s=2,v=1,i=7,p=1,c=4,r=2,x=1,w=1,z=2,C=1;/wAA/wD/AP8=\x1b\\\x1b_Ga=p,i=7,p=2,c=1,r=1,z=-1,C=1\x1b\\");
    assert_eq!(frame.images.len(), 2);
    let below = &frame.images[0];
    let above = &frame.images[1];
    assert_eq!((above.column, above.row), (3, 2));
    assert_eq!(above.source, (1, 0, 1, 1));
    assert_eq!(above.size, (32, 32));
    assert_eq!((below.z, above.z), (-1, 2));
    assert!(std::sync::Arc::ptr_eq(&below.pixels, &above.pixels));
    assert_eq!(
        above.pixels.as_bytes(0).unwrap(),
        &[0, 0, 255, 255, 0, 255, 0, 255]
    );
}

#[test]
fn png_is_decoded_and_rgb_gets_an_opaque_alpha_channel() {
    let png = frame(b"\x1b_Ga=T,f=100,i=1,c=1,r=1;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\");
    assert_eq!(png.images.len(), 1);
    assert_eq!(png.images[0].pixels.as_bytes(0).unwrap(), &[0, 0, 255, 255]);
    let gray = frame(b"\x1b_Ga=T,f=100,i=1,c=1,r=1;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNoAAAAggCBd81ytgAAAABJRU5ErkJggg==\x1b\\");
    assert_eq!(
        gray.images[0].pixels.as_bytes(0).unwrap(),
        &[128, 128, 128, 255]
    );
    let rgb = frame(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,c=1,r=1;AQID\x1b\\");
    assert_eq!(rgb.images[0].pixels.as_bytes(0).unwrap(), &[3, 2, 1, 255]);
}

#[test]
fn image_only_updates_replace_same_id_pixels_and_delete_without_changing_text() {
    let (source, peer) = StreamSource::new();
    let (sink, _wake) = FrameSink::new();
    let handle = Box::new(Engine::new(source, EngineOptions::default()))
        .start(sink.clone(), StartOptions::default())
        .unwrap();
    wait(&sink, handle.as_ref(), |_| true);
    for byte in RED {
        peer.output(&[*byte]);
    }
    let red = wait(&sink, handle.as_ref(), |f| f.images.len() == 1);
    peer.output(b"\x1b_Ga=T,f=32,s=1,v=1,i=7,p=1,c=2,r=3,C=1;AAD//w==\x1b\\");
    let blue = wait(&sink, handle.as_ref(), |f| {
        f.images
            .first()
            .is_some_and(|p| p.pixels.as_bytes(0).unwrap() == [255, 0, 0, 255])
    });
    assert_ne!(red.images[0].pixels.id, blue.images[0].pixels.id);
    assert_eq!(red.text(), blue.text());
    peer.output(b"\x1b_Ga=d,d=I,i=7\x1b\\");
    wait(&sink, handle.as_ref(), |f| f.images.is_empty());
    handle.close();
}

#[test]
fn scrolling_keeps_partially_visible_origins_and_scrollback_brings_images_back() {
    let (source, peer) = StreamSource::new();
    let (sink, _wake) = FrameSink::new();
    let viewport = Viewport::new(20, 4, 8, 16).unwrap();
    let handle = Box::new(Engine::new(source, EngineOptions::default()))
        .start(
            sink.clone(),
            StartOptions::default().with_viewport(viewport),
        )
        .unwrap();
    peer.output(RED);
    wait(&sink, handle.as_ref(), |f| f.images.len() == 1);
    peer.output(b"\r\n\r\n\r\n\r\n");
    let partial = wait(&sink, handle.as_ref(), |f| {
        f.images.first().is_some_and(|p| p.row == -1)
    });
    assert_eq!(partial.images[0].size, (16, 48));
    peer.output(b"\r\n\r\n\r\n");
    wait(&sink, handle.as_ref(), |f| f.images.is_empty());
    handle
        .input(TerminalInput::Scroll(
            gpui_cn::terminal::input::ScrollRequest::Top,
        ))
        .unwrap();
    wait(&sink, handle.as_ref(), |f| {
        f.images.first().is_some_and(|p| p.row == 0)
    });
    handle.close();
}

#[test]
fn resizing_recomputes_pixel_sizes_and_clear_reset_and_alternate_screen_drop_placements() {
    let (sink, _wake) = FrameSink::new();
    let handle = Box::new(FixtureSource::new(RED))
        .start(
            sink.clone(),
            StartOptions::default().with_viewport(Viewport::new(20, 10, 8, 16).unwrap()),
        )
        .unwrap();
    assert_eq!(sink.take().unwrap().frame.images[0].size, (16, 48));
    handle.resize(Viewport::new(8, 5, 10, 20).unwrap());
    assert_eq!(sink.take().unwrap().frame.images[0].size, (20, 60));
    for command in [b"\x1b[2J".as_slice(), b"\x1bc", b"\x1b[?1049h"] {
        let bytes = [RED, command].concat();
        assert!(frame(&bytes).images.is_empty(), "{command:?}");
    }
    let primary = frame(&[RED, b"\x1b[?1049h\x1b[?1049l"].concat());
    assert_eq!(primary.images.len(), 1);
}
