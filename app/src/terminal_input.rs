//! Share the terminal's input handle with the host's wheel policy.

use gpui_cn::terminal::{
    FrameHandle, FrameSink, FrameSource, InputRejected, StartOptions, TerminalColors,
    TerminalInput, Viewport,
    frame::{CellSelection, CursorShape},
};
use gpui_kit::base::async_util;
use std::{cell::RefCell, io, rc::Rc};

#[derive(Clone, Default)]
pub struct InputHandle(Rc<RefCell<Option<Rc<dyn FrameHandle>>>>);

impl InputHandle {
    pub fn input(&self, input: TerminalInput) {
        if let Some(handle) = self.0.borrow().as_ref() {
            let _ = handle.input(input);
        }
    }

    pub fn close(&self) {
        if let Some(handle) = self.0.borrow().as_ref() {
            handle.close();
        }
    }
}

pub fn with_input(source: impl FrameSource) -> (impl FrameSource, InputHandle) {
    let input = InputHandle::default();
    (
        Source {
            source,
            input: input.clone(),
        },
        input,
    )
}

struct Source<S> {
    source: S,
    input: InputHandle,
}

impl<S: FrameSource> FrameSource for Source<S> {
    fn start(
        self: Box<Self>,
        sink: FrameSink,
        options: StartOptions,
    ) -> io::Result<Box<dyn FrameHandle>> {
        let Self { source, input } = *self;
        let handle: Rc<dyn FrameHandle> = Rc::from(Box::new(source).start(sink, options)?);
        input.0.replace(Some(handle.clone()));
        Ok(Box::new(Handle(handle)))
    }
}

struct Handle(Rc<dyn FrameHandle>);

impl FrameHandle for Handle {
    fn input(&self, input: TerminalInput) -> Result<(), InputRejected> {
        self.0.input(input)
    }
    fn input_backlog(&self) -> usize {
        self.0.input_backlog()
    }
    fn resize(&self, viewport: Viewport) {
        self.0.resize(viewport);
    }
    fn set_visible(&self, visible: bool) {
        self.0.set_visible(visible);
    }
    fn request_frame(&self) {
        self.0.request_frame();
    }
    fn set_colors(&self, colors: TerminalColors) {
        self.0.set_colors(colors);
    }
    fn set_cursor(&self, shape: CursorShape, blinking: bool) {
        self.0.set_cursor(shape, blinking);
    }
    fn copy(&self, selection: CellSelection) -> Option<async_util::Receiver<io::Result<String>>> {
        self.0.copy(selection)
    }
    fn close(&self) {
        self.0.close();
    }
}
