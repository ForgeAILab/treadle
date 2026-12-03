use super::{Config, Endpoint, daemon};
use gpui_kit::base::async_util::{Receiver, unbounded};
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, mpsc},
};

#[derive(Clone)]
struct Patch {
    path: Vec<String>,
    value: Option<Value>,
}

fn config_value(config: &Config) -> Value {
    let mut value = serde_json::to_value(config).expect("serializable configuration");
    for (name, profile) in &config.profiles {
        value["profiles"][name]["computer_use"] = Value::Bool(profile.computer_use);
    }
    value
}

fn diff(before: &Value, after: &Value, path: &mut Vec<String>, out: &mut Vec<Patch>) {
    if before == after {
        return;
    }
    if let (Some(before), Some(after)) = (before.as_object(), after.as_object()) {
        let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
        for key in keys {
            path.push(key.clone());
            match (before.get(key), after.get(key)) {
                (Some(before), Some(after)) => diff(before, after, path, out),
                (_, value) => out.push(Patch {
                    path: path.clone(),
                    value: value.cloned(),
                }),
            }
            path.pop();
        }
    } else {
        out.push(Patch {
            path: path.clone(),
            value: Some(after.clone()),
        });
    }
}

fn apply(config: &Config, patches: &[Patch]) -> Config {
    let mut value = config_value(config);
    for patch in patches {
        let mut parent = &mut value;
        for key in &patch.path[..patch.path.len() - 1] {
            if !parent[key].is_object() {
                parent[key] = serde_json::json!({});
            }
            parent = &mut parent[key];
        }
        let key = patch.path.last().expect("config field");
        if let Some(value) = &patch.value {
            parent[key] = value.clone();
        } else if let Some(parent) = parent.as_object_mut() {
            parent.remove(key);
        }
    }
    serde_json::from_value(value).expect("valid configuration patches")
}

struct Change {
    endpoint: Endpoint,
    row: String,
    patches: Vec<Patch>,
    global: bool,
    explicit: Vec<Patch>,
    move_profile: Option<String>,
}

fn scope_key(endpoint: &Endpoint, global: bool) -> String {
    if global {
        format!("{}#global", endpoint.url())
    } else {
        endpoint.url()
    }
}

#[derive(Default)]
struct State {
    confirmed: BTreeMap<String, Config>,
    pending: VecDeque<Change>,
    active: Option<Change>,
    errors: BTreeMap<(String, String), String>,
}

impl State {
    fn desired(&self, scope: &str) -> Option<Config> {
        let mut config = self.confirmed.get(scope)?.clone();
        for change in self
            .active
            .iter()
            .chain(self.pending.iter())
            .filter(|change| scope_key(&change.endpoint, change.global) == scope)
        {
            config = apply(&config, &change.patches);
        }
        Some(config)
    }

    fn enqueue(&mut self, endpoint: Endpoint, row: &str, before: &Config, config: &Config) -> bool {
        let scope = scope_key(&endpoint, config.global);
        if !self.confirmed.contains_key(&scope) {
            return false;
        }
        let mut patches = Vec::new();
        diff(
            &config_value(before),
            &config_value(config),
            &mut Vec::new(),
            &mut patches,
        );
        if config.layers.is_some()
            && let Some(path) = Config::row_path(row)
            && !patches.iter().any(|patch| patch.path == path)
        {
            let value = config_value(config);
            if let Some(value) = Config::row_value(&value, row) {
                patches.push(Patch {
                    path,
                    value: Some(value.clone()),
                });
            }
        }
        if patches.is_empty() {
            return false;
        }
        self.errors.remove(&(scope, row.into()));
        self.pending.push_back(Change {
            endpoint,
            row: row.into(),
            patches,
            global: config.global,
            explicit: Vec::new(),
            move_profile: None,
        });
        true
    }

    fn next(&mut self) -> Option<(Endpoint, Config)> {
        if self.active.is_some() {
            return None;
        }
        let change = self.pending.pop_front()?;
        let config = apply(
            &self.confirmed[&scope_key(&change.endpoint, change.global)],
            &change.patches,
        );
        let endpoint = change.endpoint.clone();
        self.active = Some(change);
        Some((endpoint, config))
    }

    fn finish(&mut self, result: Result<Config, String>) -> Update {
        let change = self.active.take().expect("active write");
        let scope = scope_key(&change.endpoint, change.global);
        let saved = match result {
            Ok(config) => {
                if config.layers.is_some() {
                    self.confirmed.insert(
                        scope_key(&change.endpoint, !change.global),
                        config.scoped(!change.global),
                    );
                }
                self.confirmed.insert(scope.clone(), config.clone());
                Some(config)
            }
            Err(error) => {
                self.errors.insert((scope, change.row.clone()), error);
                None
            }
        };
        Update {
            endpoint: change.endpoint,
            row: change.row,
            saved,
        }
    }
}

pub(super) struct Update {
    pub endpoint: Endpoint,
    pub row: String,
    pub saved: Option<Config>,
}

pub(super) struct Writer {
    state: Arc<Mutex<State>>,
    wake: mpsc::Sender<()>,
}

impl Writer {
    pub fn new() -> (Self, Receiver<Update>) {
        let state = Arc::new(Mutex::new(State::default()));
        let worker = state.clone();
        let (wake, signals) = mpsc::channel();
        let (updates, receiver) = unbounded();
        std::thread::spawn(move || {
            while signals.recv().is_ok() {
                loop {
                    let job = worker.lock().unwrap().next();
                    let Some((endpoint, config)) = job else {
                        break;
                    };
                    let (method, path, body) = if config.layers.is_some() {
                        let state = worker.lock().unwrap();
                        let change = state.active.as_ref().unwrap();
                        let patches: Vec<_> = change.patches.iter().chain(&change.explicit).map(|patch| {
                            serde_json::json!({"path":patch.path,"value":patch.value,"remove":patch.value.is_none()})
                        }).collect();
                        (
                            "PATCH",
                            "/api/config/scopes",
                            serde_json::json!({
                                "scope":if change.global {"global"} else {"project"},
                                "patches":patches,"move_profile":change.move_profile
                            }),
                        )
                    } else {
                        ("PUT", "/api/config", serde_json::to_value(config).unwrap())
                    };
                    let result =
                        daemon::request_json::<Config>(&endpoint, method, path, Some(body));
                    let update = worker.lock().unwrap().finish(result);
                    let _ = updates.try_send(update);
                }
            }
        });
        (Self { state, wake }, receiver)
    }

    pub fn seed(&self, endpoint: &Endpoint, config: Config) {
        let mut state = self.state.lock().unwrap();
        let scope = scope_key(endpoint, config.global);
        if !state
            .active
            .iter()
            .chain(state.pending.iter())
            .any(|change| scope_key(&change.endpoint, change.global) == scope)
        {
            state.confirmed.insert(scope, config);
        }
    }

    pub fn enqueue(&self, endpoint: &Endpoint, row: &str, before: &Config, config: &Config) {
        if self
            .state
            .lock()
            .unwrap()
            .enqueue(endpoint.clone(), row, before, config)
        {
            let _ = self.wake.send(());
        }
    }

    #[cfg(test)]
    pub fn desired(&self, endpoint: &Endpoint) -> Option<Config> {
        self.desired_scoped(endpoint, false)
    }
    pub fn desired_scoped(&self, endpoint: &Endpoint, global: bool) -> Option<Config> {
        self.state
            .lock()
            .unwrap()
            .desired(&scope_key(endpoint, global))
    }
    #[cfg(test)]
    pub fn error(&self, endpoint: &Endpoint, row: &str) -> Option<String> {
        self.error_scoped(endpoint, false, row)
    }
    pub fn error_scoped(&self, endpoint: &Endpoint, global: bool, row: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .errors
            .get(&(scope_key(endpoint, global), row.into()))
            .cloned()
    }

    pub fn operation(
        &self,
        endpoint: &Endpoint,
        global: bool,
        row: &str,
        path: Option<Vec<String>>,
        value: Option<Value>,
        move_profile: Option<String>,
    ) {
        let mut state = self.state.lock().unwrap();
        let key = scope_key(endpoint, global);
        if !state.confirmed.contains_key(&key) {
            return;
        }
        state.errors.remove(&(key, row.into()));
        state.pending.push_back(Change {
            endpoint: endpoint.clone(),
            row: row.into(),
            global,
            patches: Vec::new(),
            explicit: path
                .into_iter()
                .map(|path| Patch {
                    path,
                    value: value.clone(),
                })
                .collect(),
            move_profile,
        });
        let _ = self.wake.send(());
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod layer_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_slots_apply_and_reset_in_both_scopes() {
        for global in [false, true] {
            let endpoint = Endpoint::unix("/tmp/treadle-check-slots-settings.sock");
            let mut baseline = Config::default();
            baseline.global = global;
            let mut state = State::default();
            state
                .confirmed
                .insert(scope_key(&endpoint, global), baseline.clone());
            let mut changed = baseline.clone();
            changed.checks.max_parallel = 1;
            assert!(state.enqueue(endpoint.clone(), "checks-max-parallel", &baseline, &changed));
            let saved = state.next().unwrap().1;
            assert_eq!(saved.checks.max_parallel, 1);
            state.finish(Ok(saved));
            assert!(changed.reset("checks-max-parallel"));
            assert_eq!(changed.checks.max_parallel, 2);
        }
    }

    #[test]
    fn auto_fix_rows_apply_and_reset_live_in_both_scopes() {
        for global in [false, true] {
            let endpoint = Endpoint::unix("/tmp/treadle-review-fix-settings.sock");
            let mut baseline = Config::default();
            baseline.global = global;
            for row in ["review-auto-fix", "review-auto-fix-rounds"] {
                let mut state = State::default();
                state
                    .confirmed
                    .insert(scope_key(&endpoint, global), baseline.clone());
                let mut changed = baseline.clone();
                if row == "review-auto-fix" {
                    changed.review.auto_fix = false;
                } else {
                    changed.review.auto_fix_rounds = 5;
                }
                assert!(state.enqueue(endpoint.clone(), row, &baseline, &changed));
                let saved = state.next().unwrap().1;
                assert_eq!(saved.global, global);
                assert_eq!(saved.review, changed.review);
                state.finish(Ok(saved));
                let mut reset = changed.clone();
                assert!(reset.reset(row));
                assert!(state.enqueue(endpoint.clone(), row, &changed, &reset));
                assert_eq!(state.next().unwrap().1.review, baseline.review);
            }
        }
    }

    #[test]
    fn worker_hibernate_on_pass_rolls_back_failed_writes_and_reset_applies_live() {
        let endpoint = Endpoint::unix("/tmp/treadle-disconnected-1.sock");
        let baseline = Config::default();
        let mut state = State::default();
        state.confirmed.insert(endpoint.url(), baseline.clone());
        let mut disabled = baseline.clone();
        disabled.review.hibernate_on_pass = false;
        assert!(state.enqueue(
            endpoint.clone(),
            "review-hibernate-on-pass",
            &baseline,
            &disabled
        ));
        assert!(!state.next().unwrap().1.review.hibernate_on_pass);
        state.finish(Err("write rejected".into()));
        assert!(
            state
                .desired(&endpoint.url())
                .unwrap()
                .review
                .hibernate_on_pass
        );
        assert!(state.enqueue(
            endpoint.clone(),
            "review-hibernate-on-pass",
            &baseline,
            &disabled
        ));
        let saved = state.next().unwrap().1;
        state.finish(Ok(saved));
        let mut reset = disabled.clone();
        assert!(reset.reset("review-hibernate-on-pass"));
        assert!(state.enqueue(endpoint, "review-hibernate-on-pass", &disabled, &reset));
        assert!(state.next().unwrap().1.review.hibernate_on_pass);
    }

    #[test]
    fn global_and_project_writes_have_separate_confirmed_values_and_false_is_explicit() {
        let endpoint = Endpoint::unix("/tmp/treadle-disconnected-1.sock");
        let project: Config = serde_json::from_value(
            serde_json::json!({"profiles":{"shared":{"agent":"codex","computer_use":true}}}),
        )
        .unwrap();
        let mut global = project.clone();
        global.global = true;
        let mut state = State::default();
        state
            .confirmed
            .insert(scope_key(&endpoint, false), project.clone());
        state
            .confirmed
            .insert(scope_key(&endpoint, true), global.clone());
        let mut edited = project.clone();
        edited.profiles.get_mut("shared").unwrap().computer_use = false;
        assert!(state.enqueue(endpoint.clone(), "profile-shared", &project, &edited));
        assert_eq!(state.pending[0].patches.len(), 1);
        assert_eq!(
            state.pending[0].patches[0].path,
            ["profiles", "shared", "computer_use"]
        );
        assert_eq!(state.pending[0].patches[0].value, Some(Value::Bool(false)));
        state.next().unwrap();
        state.finish(Err("project write failed".into()));
        assert!(state.desired(&scope_key(&endpoint, true)).unwrap().global);
        assert!(
            state.desired(&scope_key(&endpoint, true)).unwrap().profiles["shared"].computer_use
        );
        assert!(
            state
                .errors
                .contains_key(&(scope_key(&endpoint, false), "profile-shared".into()))
        );
        assert!(
            !state
                .errors
                .contains_key(&(scope_key(&endpoint, true), "profile-shared".into()))
        );
    }

    #[test]
    fn transport_applies_each_change_once_and_get_reflects_rollback_and_next_write() {
        use std::{
            io::{Read, Write},
            time::{Duration, Instant},
        };
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            let mut stored = Config::default();
            for index in 0..3 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    header.push(byte[0]);
                }
                let header = String::from_utf8(header).unwrap();
                let len: usize = header
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|len| len.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; len];
                socket.read_exact(&mut body).unwrap();
                let (status, body) = if index == 0 {
                    assert!(header.starts_with("PUT /api/config "));
                    let config: Config = serde_json::from_slice(&body).unwrap();
                    assert_eq!(config.max_workers, 12);
                    (
                        "503 Unavailable",
                        r#"{"error":"fixture rejected write"}"#.to_owned(),
                    )
                } else {
                    if index == 1 {
                        assert!(header.starts_with("PUT /api/config "));
                        stored = serde_json::from_slice(&body).unwrap();
                        assert_eq!(stored.max_workers, 6);
                        assert!(stored.notify.done);
                    } else {
                        assert!(header.starts_with("GET /api/config "));
                    }
                    ("200 OK", serde_json::to_string(&stored).unwrap())
                };
                write!(
                    socket,
                    "HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let (writer, updates) = Writer::new();
        let baseline = Config::default();
        writer.seed(&endpoint, baseline.clone());
        let mut first = baseline.clone();
        first.max_workers = 12;
        writer.enqueue(&endpoint, "max-workers", &baseline, &first);
        let mut second = first.clone();
        second.notify.done = true;
        writer.enqueue(&endpoint, "notify-done", &first, &second);
        let deadline = crate::test_wait::deadline();
        let mut received = 0;
        while received < 2 {
            if updates.try_recv().is_ok() {
                received += 1;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            writer
                .error(&endpoint, "max-workers")
                .unwrap()
                .contains("fixture rejected write")
        );
        assert_eq!(writer.desired(&endpoint).unwrap().max_workers, 6);
        let loaded: Config = daemon::request_json(&endpoint, "GET", "/api/config", None).unwrap();
        assert!(loaded.notify.done);
        assert_eq!(loaded.max_workers, 6);
        server.join().unwrap();
    }

    #[test]
    fn writes_are_serial_and_failed_fields_cannot_leak_into_later_puts() {
        let endpoint = Endpoint::unix("/tmp/treadle-disconnected-1.sock");
        let scope = endpoint.url();
        let mut state = State::default();
        let config = Config::default();
        state.confirmed.insert(scope.clone(), config.clone());
        let mut desired = config.clone();
        desired.max_workers = 12;
        assert!(state.enqueue(endpoint.clone(), "max-workers", &config, &desired));
        let before = desired.clone();
        desired.notify.done = true;
        assert!(state.enqueue(endpoint.clone(), "notify-done", &before, &desired));
        let (_, first) = state.next().unwrap();
        assert_eq!(first.max_workers, 12);
        assert!(state.next().is_none());
        state.finish(Err("write rejected".into()));
        assert_eq!(state.desired(&scope).unwrap().max_workers, 6);
        assert!(state.desired(&scope).unwrap().notify.done);
        let (_, second) = state.next().unwrap();
        assert_eq!(second.max_workers, 6);
        assert!(second.notify.done);
        state.finish(Ok(second));
        assert!(
            state
                .errors
                .contains_key(&(scope.clone(), "max-workers".into()))
        );
        assert!(state.next().is_none());
        let mut reset = state.desired(&scope).unwrap();
        let before = reset.clone();
        reset.reset("notify-done");
        state.enqueue(endpoint, "notify-done", &before, &reset);
        assert!(!state.next().unwrap().1.notify.done);
    }

    #[test]
    fn same_row_edits_and_project_switches_rebase_on_confirmed_values() {
        let a = Endpoint::unix("/tmp/treadle-disconnected-1.sock");
        let b = Endpoint::unix("/tmp/treadle-disconnected-2.sock");
        let mut state = State::default();
        state.confirmed.insert(a.url(), Config::default());
        state.confirmed.insert(b.url(), Config::default());
        for (endpoint, value) in [(&a, 9), (&a, 10), (&b, 11)] {
            let mut config = state.desired(&endpoint.url()).unwrap();
            let before = config.clone();
            config.max_workers = value;
            state.enqueue(endpoint.clone(), "max-workers", &before, &config);
        }
        state.next().unwrap();
        state.finish(Err("failed".into()));
        let (_, second) = state.next().unwrap();
        assert_eq!(second.max_workers, 10);
        state.finish(Ok(second));
        let (endpoint, third) = state.next().unwrap();
        assert_eq!(endpoint, b);
        assert_eq!(third.max_workers, 11);
        assert_eq!(state.confirmed[&a.url()].max_workers, 10);
    }
}
