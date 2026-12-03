pub use crate::pty_host::observations::*;

impl Reports {
    pub fn bind_run(&mut self, run: &crate::model::RunRecord) {
        self.bind_process(
            run.started_at,
            run.session
                .as_ref()
                .map(|session| serde_json::to_string(session).expect("session identity")),
        );
    }
}
