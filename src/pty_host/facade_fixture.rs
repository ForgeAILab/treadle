use super::*;

pub(super) fn fixture_runtimes() -> &'static Mutex<BTreeMap<PathBuf, Weak<runtime::Runtime>>> {
    static RUNTIMES: std::sync::OnceLock<Mutex<BTreeMap<PathBuf, Weak<runtime::Runtime>>>> =
        std::sync::OnceLock::new();
    RUNTIMES.get_or_init(Default::default)
}

impl Terminal {
    pub fn spawn_hosted(
        spec: Spawn<'_>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Self>> {
        Self::spawn_hosted_with_settings(spec, Arc::default(), on_exit)
    }

    pub fn spawn_hosted_with_settings(
        spec: Spawn<'_>,
        settings: Arc<RwLock<TerminalSettings>>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Self>> {
        Self::spawn_hosted_kind(spec, settings, TerminalKind::Agent, on_exit)
    }

    pub fn spawn_hosted_shell(
        spec: Spawn<'_>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Self>> {
        Self::spawn_hosted_kind(spec, Arc::default(), TerminalKind::Shell, on_exit)
    }

    fn spawn_hosted_kind(
        spec: Spawn<'_>,
        settings: Arc<RwLock<TerminalSettings>>,
        kind: TerminalKind,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Self>> {
        let directory = Path::new("/tmp").join(format!("thf-{}", runtime::new_id()?.as_str()));
        let root = Arc::new(crate::fixture_cleanup::FixtureRoot::new(directory.clone())?);
        let host = Host::fixture(&directory)?;
        let start = directory.join("start");
        // Start with a no-op SGR after attachment so even a fast first paint
        // reaches the facade's work clock before the fixture is returned.
        let mut args = vec![
            "-c".into(),
            r#"while [ ! -f "$1" ]; do /bin/sleep 0.01; done; shift; printf '\033[0m'; exec "$@""#
                .into(),
            "fixture".into(),
            start.to_string_lossy().into_owned(),
            spec.program.into(),
        ];
        args.extend_from_slice(spec.args);
        let mut terminal = host.create(
            kind,
            Owner {
                tenant: Id::new("tenant").unwrap(),
                workspace: Id::new("root").unwrap(),
            },
            Spawn {
                program: "/bin/sh",
                args: &args,
                ..spec
            },
            settings,
            on_exit,
        )?;
        std::fs::write(start, b"")?;
        let deadline = std::time::Instant::now() + crate::test_wait::LIMIT;
        while terminal.last_output_at().is_none() && terminal.exit_code().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "fixture startup output is observed"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Arc::get_mut(&mut terminal)
            .expect("new fixture terminal")
            .fixture_root = Some(root);
        Ok(terminal)
    }

    pub(super) fn fixture_engine(&self) -> Arc<engine::Terminal> {
        let Backend::Hosted(term) = &self.backend else {
            panic!("fixture engine requires a hosted terminal");
        };
        let runtime = fixture_runtimes()
            .lock()
            .unwrap()
            .get(&term.host.manifest.directory)
            .and_then(Weak::upgrade);
        let runtime = runtime.expect("live fixture runtime");
        runtime.slot(&term.target()).unwrap().live().unwrap()
    }

    pub(crate) fn fixture_output(&self, bytes: &[u8]) {
        let engine = self.fixture_engine();
        engine.fixture_output(bytes);
        let sequence = engine.status().sequence;
        if let Backend::Hosted(term) = &self.backend {
            let deadline = std::time::Instant::now() + crate::test_wait::LIMIT;
            while term.state.lock().unwrap().sequence < sequence {
                assert!(
                    std::time::Instant::now() < deadline,
                    "fixture output reaches the facade"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            term.view(0, 0).expect("observe fixture output");
        }
    }
}
