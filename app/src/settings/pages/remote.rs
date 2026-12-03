use super::*;
use crate::remote;
use serde_json::json;
use std::time::Duration;

pub(in crate::settings) struct Remote {
    endpoint: Endpoint,
    observed: Option<remote::Settings>,
    error: Option<String>,
    busy: bool,
    active: bool,
    generation: u64,
    revision: u64,
    poll: Option<Task<()>>,
    clock: Option<Task<()>>,
    pairing: Option<ActivePairing>,
    pairing_error: Option<String>,
    pairing_stopped: bool,
    pairing_progress: Option<&'static str>,
    cancellations: Cancellations,
    devices: Option<Vec<remote::Device>>,
    devices_error: Option<String>,
    devices_at: Option<u64>,
    armed: Option<(String, Instant)>,
    actions: Vec<remote::Action>,
    audit_offset: u64,
    audit_loaded: bool,
    audit_error: Option<String>,
    audit_at: Option<u64>,
    fixture: Option<remote::fixture::Fixture>,
}

type Cancellations = std::sync::Arc<std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>>;

struct Lease {
    endpoint: Option<Endpoint>,
    id: String,
    cancellations: Cancellations,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            let id = self.id.clone();
            let cancel = std::thread::spawn(move || {
                let _ = remote::cancel(&endpoint, &id);
            });
            self.cancellations.lock().unwrap().push(cancel);
        }
    }
}

struct ActivePairing {
    lease: Lease,
    status: remote::PairingStatus,
    qr: Option<std::sync::Arc<qrcode::QrCode>>,
}

enum Outcome {
    Pair(ActivePairing, remote::Settings),
    Cancelled,
    Devices(Vec<remote::Device>),
    Audit(remote::Audit),
}

impl ActivePairing {
    fn start(
        endpoint: Endpoint,
        mut settings: remote::Settings,
        cancellations: Cancellations,
        force_check: bool,
    ) -> Result<Outcome, String> {
        let pending = std::mem::take(&mut *cancellations.lock().unwrap());
        for cancel in pending {
            let _ = cancel.join();
        }
        if force_check || !settings.verified(now()) {
            settings = remote::verify(&endpoint)?;
        }
        let pairing = remote::pair(&endpoint)?;
        let mut active = Self::create(endpoint.clone(), pairing, cancellations)?;
        active.update(
            remote::pairing(&endpoint, &active.lease.id).map_err(|error| error.to_string())?,
        );
        Ok(Outcome::Pair(active, settings))
    }
    fn create(
        endpoint: Endpoint,
        pairing: remote::Pairing,
        cancellations: Cancellations,
    ) -> Result<Self, String> {
        let lease = Lease {
            endpoint: Some(endpoint),
            id: pairing.pairing_id.clone(),
            cancellations,
        };
        let bytes = serde_json::to_vec(&pairing.qr).map_err(|e| e.to_string())?;
        let expires_at = pairing.qr["expires_at"]
            .as_u64()
            .ok_or_else(|| "The Mac server returned an invalid pairing expiry.".to_string())?;
        let qr = qrcode::QrCode::new(bytes)
            .map_err(|_| "Couldn't draw the pairing code.".to_string())?;
        Ok(Self {
            lease,
            status: remote::PairingStatus {
                pairing_id: pairing.pairing_id,
                state: remote::PairingState::Qr,
                device_id: None,
                device_name: None,
                expires_at,
            },
            qr: Some(std::sync::Arc::new(qr)),
        })
    }

    fn update(&mut self, status: remote::PairingStatus) {
        if status.pairing_id != self.lease.id {
            return;
        }
        if status.state != remote::PairingState::Qr {
            self.qr = None;
            self.lease.endpoint.take();
        }
        self.status = status;
    }
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

fn timestamp(at: u64) -> String {
    chrono::DateTime::from_timestamp_millis(at.min(i64::MAX as u64) as i64)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".into())
}

fn qr_view(qr: std::sync::Arc<qrcode::QrCode>) -> impl IntoElement {
    // Integer modules and a four-module quiet zone keep the code scannable.
    let side = (qr.width() + 8) as f32 * 3.;
    div()
        .id("remote-qr")
        .role(AccessibleRole::Image)
        .aria_label("iPhone pairing QR code")
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    window.paint_quad(fill(bounds, rgb(0xffffff)));
                    for y in 0..qr.width() {
                        for x in 0..qr.width() {
                            if qr[(x, y)] == qrcode::Color::Dark {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        bounds.origin
                                            + point(
                                                px((x + 4) as f32 * 3.),
                                                px((y + 4) as f32 * 3.),
                                            ),
                                        size(px(3.), px(3.)),
                                    ),
                                    rgb(0),
                                ));
                            }
                        }
                    }
                },
            )
            .size(px(side)),
        )
        .test_support()
}

impl Remote {
    pub(in crate::settings) fn new(
        endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_window_visibility(window, |view, _, window, cx| {
            if !window.is_visible() {
                view.deactivate();
            }
            cx.notify();
        })
        .detach();
        Self {
            endpoint: endpoint.machine(),
            observed: None,
            error: None,
            busy: false,
            active: false,
            generation: 0,
            revision: 0,
            poll: None,
            clock: None,
            pairing: None,
            pairing_error: None,
            pairing_stopped: false,
            pairing_progress: None,
            cancellations: Default::default(),
            devices: None,
            devices_error: None,
            devices_at: None,
            armed: None,
            actions: Vec::new(),
            audit_offset: 0,
            audit_loaded: false,
            audit_error: None,
            audit_at: None,
            fixture: None,
        }
    }

    pub(super) fn activate(&mut self, endpoint: Endpoint, cx: &mut Context<Self>) {
        let endpoint = self
            .fixture
            .as_ref()
            .map_or_else(|| endpoint.machine(), |f| f.endpoint.clone());
        if self.active && self.endpoint == endpoint {
            return;
        }
        self.deactivate();
        if self.endpoint != endpoint {
            self.observed = None;
            self.error = None;
            self.devices = None;
            self.devices_at = None;
            self.actions.clear();
            self.audit_offset = 0;
            self.audit_loaded = false;
            self.audit_at = None;
            self.busy = false;
            self.pairing_progress = None;
        }
        self.endpoint = endpoint.clone();
        self.active = true;
        self.pairing_stopped = false;
        self.pairing_error = None;
        let generation = self.generation;
        self.clock = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if view
                    .update(cx, |view, cx| {
                        view.expire(now());
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.poll = Some(cx.spawn(async move |view, cx| {
            loop {
                let Ok((revision, offset, pairing)) = view.update(cx, |view, _| {
                    (
                        view.revision,
                        view.audit_offset,
                        view.pairing.as_ref().map(|p| p.lease.id.clone()),
                    )
                }) else {
                    break;
                };
                let endpoint = endpoint.clone();
                let result = background(move || {
                    Ok((
                        remote::settings(&endpoint),
                        remote::devices(&endpoint),
                        remote::audit(&endpoint, offset),
                        pairing.map(|id| (id.clone(), remote::pairing(&endpoint, &id))),
                    ))
                })
                .recv()
                .await;
                if view
                    .update(cx, |view, cx| {
                        if view.generation != generation || view.revision != revision || view.busy {
                            return;
                        }
                        match result {
                            Ok(Ok((settings, devices, audit, pairing))) => {
                                match settings {
                                    Ok(settings) => {
                                        if !settings.enabled
                                            || !settings.can_probe()
                                            || view.observed.as_ref().is_some_and(|old| {
                                                old.origin != settings.origin
                                                    || old.port != settings.port
                                                    || old.machine_id != settings.machine_id
                                                    || old.tls_spki_sha256
                                                        != settings.tls_spki_sha256
                                            })
                                        {
                                            view.pairing = None;
                                        }
                                        view.observed = Some(settings);
                                        view.error = None;
                                    }
                                    Err(error) => view.error = Some(error),
                                }
                                match devices {
                                    Ok(devices) => {
                                        view.update_devices(devices.devices);
                                    }
                                    Err(error) => view.devices_error = Some(error),
                                }
                                match audit {
                                    Ok(audit) => {
                                        view.actions.extend(audit.records);
                                        let excess = view.actions.len().saturating_sub(100);
                                        view.actions.drain(..excess);
                                        view.audit_offset = audit.next_offset;
                                        view.audit_loaded = audit.eof;
                                        view.audit_at = Some(now());
                                        view.audit_error = None;
                                    }
                                    Err(error) => view.audit_error = Some(error),
                                }
                                if let Some((id, result)) = pairing {
                                    if view.pairing.as_ref().is_some_and(|p| p.lease.id == id) {
                                        match result {
                                            Ok(status) => {
                                                view.pairing_stopped |=
                                                    status.state != remote::PairingState::Qr;
                                                view.pairing.as_mut().unwrap().update(status);
                                                view.pairing_error = None;
                                            }
                                            Err(error) => {
                                                let renew = !view.pairing_stopped
                                                    && error.code.as_deref()
                                                        == Some("pairing_expired");
                                                view.pairing = None;
                                                view.pairing_stopped |= error.code.as_deref()
                                                    == Some("pairing_rejected");
                                                view.pairing_error = (!renew
                                                    && !view.pairing_stopped)
                                                    .then_some(error.to_string());
                                            }
                                        }
                                    }
                                }
                                view.expire(now());
                                view.create_pairing(false, cx);
                            }
                            Ok(Err(error)) => view.error = Some(error),
                            Err(_) => {
                                view.error = Some("Couldn't read remote access. Retry.".into())
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }

    pub(super) fn configure_fixture(&mut self, mode: &str) {
        match remote::fixture::Fixture::start(mode) {
            Ok(fixture) => {
                self.fixture = Some(fixture);
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn deactivate(&mut self) {
        self.poll = None;
        self.clock = None;
        self.pairing = None;
        self.pairing_error = None;
        self.armed = None;
        self.active = false;
        self.generation += 1;
    }

    fn expire(&mut self, now: u64) {
        if let Some(pairing) = &mut self.pairing {
            if now >= pairing.status.expires_at {
                pairing.qr = None;
                // Poll the daemon before renewing: a phone may have submitted since the last read.
            }
        }
        if self
            .armed
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(5))
        {
            self.armed = None;
        }
    }

    fn run(
        &mut self,
        resource: &'static str,
        work: impl FnOnce(Endpoint) -> Result<Outcome, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.revision += 1;
        let generation = self.generation;
        let endpoint = self.endpoint.clone();
        let target = endpoint.clone();
        let result = background(move || work(endpoint));
        cx.spawn(async move |view, cx| {
            let result = result.recv().await;
            let _ = view.update(cx, |view, cx| {
                if view.endpoint != target {
                    return;
                }
                view.busy = false;
                view.pairing_progress = None;
                view.revision += 1;
                if view.generation != generation {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(Outcome::Pair(pairing, settings))) => {
                        view.observed = Some(settings);
                        view.pairing_stopped |= pairing.status.state != remote::PairingState::Qr;
                        view.pairing = Some(pairing);
                        view.pairing_error = None;
                        view.expire(now());
                    }
                    Ok(Ok(Outcome::Cancelled)) => view.pairing_error = None,
                    Ok(Ok(Outcome::Devices(devices))) => {
                        view.update_devices(devices);
                    }
                    Ok(Ok(Outcome::Audit(audit))) => {
                        view.actions.extend(audit.records);
                        let excess = view.actions.len().saturating_sub(100);
                        view.actions.drain(..excess);
                        view.audit_offset = audit.next_offset;
                        view.audit_loaded = audit.eof;
                        view.audit_error = None;
                        view.audit_at = Some(now());
                    }
                    Ok(Err(error)) => view.operation_error(resource, error),
                    Err(_) => view.operation_error(
                        resource,
                        "The Mac server didn't answer. Refresh before trying again.".into(),
                    ),
                }
                view.create_pairing(false, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn operation_error(&mut self, resource: &str, error: String) {
        match resource {
            "devices" => self.devices_error = Some(error),
            "audit" => self.audit_error = Some(error),
            _ => self.pairing_error = Some(error),
        }
    }

    fn update_devices(&mut self, devices: Vec<remote::Device>) {
        if self.pairing.as_ref().is_some_and(|pairing| {
            pairing.status.state == remote::PairingState::Paired
                && devices.iter().any(|device| {
                    Some(&device.device_id) == pairing.status.device_id.as_ref()
                        && device.revoked_at.is_some()
                })
        }) {
            self.pairing = None;
            self.pairing_stopped = false;
            self.pairing_error = None;
        }
        self.devices = Some(devices);
        self.devices_error = None;
        self.devices_at = Some(now());
    }

    fn create_pairing(&mut self, force_check: bool, cx: &mut Context<Self>) {
        if !self.active
            || self.busy
            || self.pairing_stopped
            || self.pairing_error.is_some()
            || self.error.is_some()
            || !self
                .observed
                .as_ref()
                .is_some_and(|s| s.enabled && s.tailscale_address.is_some())
            || self.pairing.is_some()
        {
            return;
        }
        let settings = self.observed.clone().unwrap();
        self.pairing_progress = Some(if force_check || !settings.verified(now()) {
            "Checking connection…"
        } else {
            "Creating pairing code…"
        });
        let cancellations = self.cancellations.clone();
        self.run(
            "pairing",
            move |endpoint| ActivePairing::start(endpoint, settings, cancellations, force_check),
            cx,
        );
    }

    pub(super) fn dismiss_pairing(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .pairing
            .as_ref()
            .is_some_and(|p| p.status.state == remote::PairingState::Paired)
        {
            return false;
        }
        let Some(mut pairing) = self.pairing.take() else {
            return false;
        };
        self.pairing_stopped = true;
        pairing.qr = None;
        // Hiding the secret is immediate, even if cancellation cannot reach the daemon.
        let result = background(move || {
            remote::cancel(pairing.lease.endpoint.as_ref().unwrap(), &pairing.lease.id)?;
            pairing.lease.endpoint.take();
            drop(pairing);
            Ok(Outcome::Cancelled)
        });
        cx.spawn(async move |view, cx| {
            if let Ok(Err(error)) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.pairing_error = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
        true
    }

    pub(super) fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_pairing(cx) {
            return true;
        }
        if self.armed.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    fn pairing_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut body = div()
            .id("remote-pairing-body")
            .flex()
            .flex_col()
            .items_start()
            .gap(px(SPACE_2));
        if let Some(pairing) = &self.pairing {
            if pairing.status.state == remote::PairingState::Paired {
                let name = pairing.status.device_name.as_deref().unwrap_or("iPhone");
                let label = format!("iPhone '{name}' connected");
                let device_id = pairing.status.device_id.clone();
                return body
                    .child(
                        row_text()
                            .id("remote-phone-name")
                            .role(AccessibleRole::Label)
                            .aria_label(label.clone())
                            .child(label)
                            .test_support(),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(SPACE_2))
                            .child(
                                Button::new("remote-phone-remove")
                                    .outline()
                                    .label("Remove")
                                    .accessibility_label(format!("Remove {name}"))
                                    .disabled(self.busy || device_id.is_none())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        if let Some(id) = device_id.clone() {
                                            view.run(
                                                "pairing",
                                                move |endpoint| {
                                                    remote::revoke(&endpoint, &id).map(|devices| {
                                                        Outcome::Devices(devices.devices)
                                                    })
                                                },
                                                cx,
                                            );
                                        }
                                    })),
                            )
                            .child(
                                Button::new("remote-pair-another")
                                    .outline()
                                    .label("Pair another iPhone")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.pairing = None;
                                        view.pairing_stopped = false;
                                        view.pairing_error = None;
                                        view.create_pairing(false, cx);
                                    })),
                            ),
                    );
            }
            let seconds = pairing
                .status
                .expires_at
                .saturating_sub(now())
                .div_ceil(1000);
            if let Some(qr) = &pairing.qr {
                body = body
                    .child(metadata("Scan with Treadle on your iPhone.").id("remote-scan-help"))
                    .child(qr_view(qr.clone()));
            }
            body = body
                .child(metadata(format!("Expires in {seconds}s")).id("remote-pair-countdown"))
                .child(
                    Button::new("remote-pair-cancel")
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.dismiss_pairing(cx);
                        })),
                );
        } else if let Some(progress) = self.pairing_progress {
            body = body.child(metadata(progress).id("remote-pair-progress").test_support());
        } else if self.pairing_error.is_some() {
            body = body.child(
                Button::new("remote-pair-retry")
                    .outline()
                    .label("Try again")
                    .disabled(self.busy)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.pairing_error = None;
                        view.pairing_stopped = false;
                        view.create_pairing(true, cx);
                    })),
            );
        } else {
            body = body.child(
                metadata(match &self.observed {
                    None => "Loading remote access…",
                    Some(s) if !s.enabled => "Turn on remote access to pair an iPhone.",
                    Some(s) if s.tailscale_address.is_none() => {
                        "Connect Tailscale on this Mac and your iPhone to pair."
                    }
                    Some(_) if self.pairing_stopped => "Pairing ended.",
                    Some(_) => "Preparing pairing code…",
                })
                .id("remote-pair-help")
                .test_support(),
            );
        }
        body
    }

    fn devices_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut body = div().id("remote-devices-body").flex().flex_col();
        match &self.devices {
            None if self.devices_error.is_none() => body = body.child(metadata("Loading devices…")),
            None => {}
            Some(devices) if devices.is_empty() => {
                body = body.child(metadata("No paired devices."))
            }
            Some(devices) => {
                for device in devices {
                    let id = device.device_id.clone();
                    let armed = self.armed.as_ref().is_some_and(|(current, at)| {
                        current == &id && at.elapsed() < Duration::from_secs(5)
                    });
                    let name = device.name.clone();
                    let detail = format!(
                        "Added {} · Last seen {}",
                        timestamp(device.created_at),
                        device
                            .last_seen_at
                            .map(timestamp)
                            .unwrap_or_else(|| "Never".into())
                    );
                    let control = if device.revoked_at.is_some() {
                        metadata("Revoked").id("remote-revoked").into_any_element()
                    } else {
                        Button::new(SharedString::from(format!("remote-revoke-{id}")))
                            .ghost()
                            .label(if armed { "Revoke?" } else { "Revoke" })
                            .accessibility_label(format!(
                                "{} {name}",
                                if armed { "Confirm revoke" } else { "Revoke" }
                            ))
                            .text_color(rgb(if armed { RED } else { MUTED }))
                            .disabled(self.busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if view.armed.as_ref().is_some_and(|(current, at)| {
                                    current == &id && at.elapsed() < Duration::from_secs(5)
                                }) {
                                    view.armed = None;
                                    let id = id.clone();
                                    view.run(
                                        "devices",
                                        move |endpoint| {
                                            remote::revoke(&endpoint, &id)
                                                .map(|d| Outcome::Devices(d.devices))
                                        },
                                        cx,
                                    );
                                } else {
                                    view.armed = Some((id.clone(), Instant::now()));
                                    cx.notify();
                                }
                            }))
                            .into_any_element()
                    };
                    body = body.child(
                        super::projects::compact_row(
                            &format!("remote-device-{}", device.device_id),
                            &device.name,
                            div().child(metadata("All open projects").id("remote-device-scope")),
                            detail,
                            control,
                        )
                        .hover(|s| s.bg(rgb(HOVER)))
                        .on_mouse_down_out(cx.listener(
                            |view, _, _, cx| {
                                view.armed = None;
                                cx.notify();
                            },
                        )),
                    );
                }
            }
        }
        body.when(self.devices_error.is_some(), |v| {
            v.children(self.devices_at.map(|at| {
                metadata(format!("Last read {}", timestamp(at))).id("remote-devices-last-read")
            }))
        })
    }

    fn retry_devices(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.run(
            "devices",
            |endpoint| remote::devices(&endpoint).map(|d| Outcome::Devices(d.devices)),
            cx,
        )
    }

    fn retry_audit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let offset = self.audit_offset;
        self.run(
            "audit",
            move |endpoint| remote::audit(&endpoint, offset).map(Outcome::Audit),
            cx,
        );
    }

    /// The server's remote-settings error, shown when pairing hasn't failed.
    fn observed_error(&self) -> Option<String> {
        self.observed
            .as_ref()
            .and_then(|s| s.error.clone())
            .filter(|_| self.pairing_error.is_none())
    }

    fn actions_view(&self, _cx: &mut Context<Self>) -> Stateful<Div> {
        let mut body = div().id("remote-actions-body").flex().flex_col();
        if self.actions.is_empty() {
            body = body.child(metadata(if self.audit_error.is_some() {
                "Couldn't read recent actions."
            } else if self.audit_loaded {
                "No recent actions."
            } else {
                "Loading recent actions…"
            }));
        }
        for (index, action) in self.actions.iter().rev().enumerate() {
            let device = self
                .devices
                .as_ref()
                .and_then(|devices| {
                    devices
                        .iter()
                        .find(|d| Some(&d.device_id) == action.device_id.as_ref())
                })
                .map(|d| d.name.as_str())
                .or(action.device_id.as_deref())
                .unwrap_or("Mac");
            body = body.child(super::projects::compact_row(
                &format!("remote-action-{index}"),
                &format!(
                    "{} · {}",
                    action.action.replace('_', " "),
                    action.result.replace('_', " ")
                ),
                div(),
                format!(
                    "{} · {device} · {} / {}",
                    timestamp(action.at),
                    action.project_id.as_deref().unwrap_or("Mac"),
                    action.task_id.as_deref().unwrap_or("")
                ),
                div(),
            ));
        }
        body.when(self.audit_error.is_some(), |v| {
            v.children(self.audit_at.map(|at| {
                metadata(format!("Last read {}", timestamp(at))).id("remote-actions-last-read")
            }))
        })
    }

    fn change(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.revision += 1;
        self.error = None;
        self.pairing = None;
        let endpoint = self.endpoint.clone();
        let selected_endpoint = endpoint.clone();
        let result = background(move || remote::patch(&endpoint, body));
        cx.spawn(async move |view, cx| {
            let result = result.recv().await;
            let _ = view.update(cx, |view, cx| {
                if view.endpoint != selected_endpoint {
                    return;
                }
                view.busy = false;
                view.revision += 1;
                match result {
                    Ok(Ok(settings)) => {
                        view.observed = Some(settings);
                        view.pairing_stopped = false;
                        view.pairing_error = None;
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some("Couldn't change remote access. Retry.".into()),
                }
                view.create_pairing(false, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn access(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let enabled = self.observed.as_ref().is_some_and(|s| s.enabled);
        div()
            .id("remote-access-body")
            .child(setting_row_labelled(
                "remote-enabled",
                "Allow remote access",
                "Paired devices can approve work and type commands in all open projects.",
                Switch::new("remote-toggle")
                    .checked(enabled)
                    .disabled(self.busy || self.observed.is_none())
                    .accessibility_label("Allow remote access")
                    .on_change(cx.listener(|view, checked, _, cx| {
                        view.change(json!({"enabled": *checked}), cx)
                    })),
                None,
                None,
            ))
            .when(self.busy && self.pairing_progress.is_none(), |v| {
                v.child(metadata("Waiting for the Mac server…"))
            })
    }

    fn connection(&self, _cx: &mut Context<Self>) -> Stateful<Div> {
        let settings = self.observed.as_ref();
        let origin = settings.and_then(|s| s.origin.clone());
        let status = settings.map_or("Loading remote access…", |s| s.status());
        div()
            .id("remote-connection-body")
            .flex()
            .flex_col()
            .items_start()
            .gap(px(SPACE_2))
            .child(
                metadata(status)
                    .id("remote-connection-status")
                    .text_color(rgb(if settings.is_some_and(|s| s.verified(now())) {
                        GREEN
                    } else {
                        MUTED
                    }))
                    .test_support(),
            )
            .child(setting_row_labelled(
                "remote-address",
                "Tailscale address",
                "Observed by the Mac server.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(
                        metadata(origin.clone().unwrap_or_else(|| {
                            settings.map_or_else(
                                || "Loading address…".into(),
                                |s| format!("No address · Port {}", s.port),
                            )
                        }))
                        .id("remote-observed-address"),
                    )
                    .child(
                        Button::new("remote-copy-address")
                            .ghost()
                            .label("Copy")
                            .accessibility_label("Copy Tailscale address")
                            .disabled(origin.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(origin) = &origin {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        origin.clone(),
                                    ));
                                }
                            }),
                    ),
                None,
                None,
            ))
            .child(
                metadata(
                    "Connect Tailscale on both devices, then scan with Treadle on your iPhone.",
                )
                .id("remote-address-help"),
            )
    }
}

impl Settings {
    pub(super) fn remote_page(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.remote.update(cx, |view, cx| {
            if window.is_visible() {
                view.activate(self.endpoint.clone(), cx);
            } else if view.active {
                view.deactivate();
            }
        });
        let remote = self.remote.read(cx);
        let access = remote.error.clone().map(|error| {
            error_mark("remote-error", error).retry(
                "remote-retry",
                "Retry loading remote access",
                cx.listener(|view, _, _, cx| {
                    view.remote.update(cx, |remote, cx| {
                        remote.deactivate();
                        remote.activate(view.endpoint.clone(), cx);
                    });
                }),
            )
        });
        let connection = remote
            .observed_error()
            .map(|error| error_mark("remote-observed-error", error));
        let pairing = remote
            .pairing_error
            .clone()
            .map(|error| error_mark("remote-pair-error", error));
        let devices = remote.devices_error.clone().map(|error| {
            error_mark("remote-devices-error", error).retry(
                "remote-devices-retry",
                "Retry loading devices",
                cx.listener(|view, _, _, cx| {
                    view.remote
                        .update(cx, |remote, cx| remote.retry_devices(cx))
                }),
            )
        });
        let audit = remote.audit_error.clone().map(|error| {
            error_mark("remote-audit-error", error).retry(
                "remote-audit-retry",
                "Retry loading recent actions",
                cx.listener(|view, _, _, cx| {
                    view.remote.update(cx, |remote, cx| remote.retry_audit(cx))
                }),
            )
        });
        div()
            .child(self.section_with_error("ACCESS", access))
            .child(
                self.remote
                    .update(cx, |view, cx| view.access(cx))
                    .when(!self.row_matches("remote-enabled"), |v| v.hidden()),
            )
            .child(self.section_with_error("CONNECTION", connection))
            .child(
                self.remote
                    .update(cx, |view, cx| view.connection(cx))
                    .when(!self.row_matches("remote-address"), |v| v.hidden()),
            )
            .child(self.section_with_error("PAIR IPHONE", pairing))
            .child(
                self.remote
                    .update(cx, |view, cx| view.pairing_view(cx))
                    .when(!self.row_matches("remote-pairing"), |v| v.hidden()),
            )
            .child(self.section_with_error("DEVICES", devices))
            .child(
                self.remote
                    .update(cx, |view, cx| view.devices_view(cx))
                    .when(!self.row_matches("remote-devices"), |v| v.hidden()),
            )
            .child(self.section_with_error("RECENT ACTIONS", audit))
            .child(
                self.remote
                    .update(cx, |view, cx| view.actions_view(cx))
                    .when(!self.row_matches("remote-actions"), |v| v.hidden()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    fn open(cx: &mut TestAppContext, mode: &str) -> (AnyWindowHandle, Entity<Settings>) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/private/tmp/t264-no-project.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut settings = None;
        let window = cx.open_window(size(px(900.), px(900.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Settings::new(endpoint.clone(), window, cx);
                view.select_launch_page("remote", cx);
                view.remote
                    .update(cx, |remote, _| remote.configure_fixture(mode));
                view
            });
            settings = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        (window.into(), settings.unwrap())
    }

    fn wait(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        settings: &Entity<Settings>,
        predicate: impl Fn(&Remote) -> bool,
    ) {
        let deadline = crate::test_wait::deadline();
        loop {
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            if cx.read(|cx| predicate(settings.read(cx).remote.read(cx))) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "remote fixture didn't reach the expected state"
            );
            cx.executor().advance_clock(Duration::from_millis(50));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[gpui_kit::test]
    fn enable_checks_pairs_renews_and_closes_without_clicks(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "off");
        wait(cx, window, &settings, |r| r.observed.is_some());
        cx.update_window(window, |_, window, cx| {
            assert!(window.try_find("remote-pair-start").is_none());
            assert!(window.try_find("remote-verify").is_none());
            assert_ne!(window.find("remote-toggle").disabled(), Some(true));
            assert!(window.try_find("remote-save-address").is_none());
            assert!(window.try_find("remote-serve-command").is_none());
            window.click("remote-toggle", cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            assert_eq!(
                window.find("remote-connection-status").label(),
                Some("Available")
            );
            window.click("remote-copy-address", cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                settings
                    .read(cx)
                    .remote
                    .read(cx)
                    .observed
                    .as_ref()
                    .unwrap()
                    .origin
                    .clone(),
            );
        })
        .unwrap();
        wait(cx, window, &settings, |r| r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            assert!(window.find("remote-qr").visible());
            settings.read(cx).remote.clone().update(cx, |r, cx| {
                let deadline = r.pairing.as_ref().unwrap().status.expires_at;
                r.fixture
                    .as_ref()
                    .unwrap()
                    .state
                    .lock()
                    .unwrap()
                    .pairing
                    .as_mut()
                    .unwrap()["expires_at"] = json!(now() - 1);
                r.expire(deadline);
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("remote-qr").is_none());
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy && r.pairing.as_ref().is_some_and(|p| p.qr.is_some())
        });
        cx.update_window(window, |_, window, cx| {
            settings.update(cx, |s, cx| s.select_page(Page::Projects, cx));
            window.render_frame(cx);
            assert!(settings.read(cx).remote.read(cx).pairing.is_none());
            window.remove_window();
        })
        .unwrap();
    }

    fn count(r: &Remote, method: &str, path: &str) -> usize {
        r.fixture
            .as_ref()
            .unwrap()
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == method && p == path)
            .count()
    }

    #[gpui_kit::test]
    fn opening_verified_page_creates_one_qr_without_a_probe(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "verified");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            assert!(window.find("remote-qr").visible());
            let r = settings.read(cx).remote.read(cx);
            assert_eq!(count(r, "POST", "/api/remote/probes"), 0);
            assert_eq!(count(r, "POST", "/api/remote/pairings"), 1);
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn opening_unverified_page_checks_once_before_creating_qr(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "unverified");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            let r = settings.read(cx).remote.read(cx);
            assert!(r.observed.as_ref().unwrap().verified(now()));
            assert_eq!(count(r, "POST", "/api/remote/probes"), 1);
            assert_eq!(count(r, "POST", "/api/remote/pairings"), 1);
            let requests = r.fixture.as_ref().unwrap().requests.lock().unwrap();
            let complete = requests
                .iter()
                .position(|(_, p, _)| p.ends_with("/complete"))
                .unwrap();
            let pair = requests
                .iter()
                .position(|(m, p, _)| m == "POST" && p == "/api/remote/pairings")
                .unwrap();
            assert!(complete < pair);
            drop(requests);
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn stale_verification_is_refreshed_on_open(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "stale");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            assert_eq!(
                count(
                    settings.read(cx).remote.read(cx),
                    "POST",
                    "/api/remote/probes"
                ),
                1
            );
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn failed_automatic_check_waits_for_retry_without_creating_qr(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "probe_failed");
        wait(cx, window, &settings, |r| {
            !r.busy && r.pairing_error.is_some()
        });
        cx.update_window(window, |_, window, cx| {
            let r = settings.read(cx).remote.read(cx);
            assert!(r.pairing.is_none());
            assert!(
                r.pairing_error
                    .as_ref()
                    .unwrap()
                    .contains("TLS self-check failed.")
            );
            assert_eq!(count(r, "POST", "/api/remote/probes"), 1);
            assert_eq!(count(r, "POST", "/api/remote/pairings"), 0);
            assert_eq!(window.find("remote-pair-retry").label(), Some("Try again"));
            r.fixture
                .as_ref()
                .unwrap()
                .state
                .lock()
                .unwrap()
                .probe_failed = false;
            window.click("remote-pair-retry", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("remote-pair-progress").label(),
                Some("Checking connection…")
            );
        })
        .unwrap();
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            let r = settings.read(cx).remote.read(cx);
            assert_eq!(count(r, "POST", "/api/remote/probes"), 2);
            assert!(window.find("remote-qr").visible());
            assert!(window.try_find("remote-pair-retry").is_none());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn hiding_window_cancels_qr_and_showing_it_starts_again(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "verified");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
        wait(cx, window, &settings, |r| {
            count(r, "DELETE", "/api/remote/pairings/fixture-pairing-1") == 1
        });
        cx.read(|cx| {
            let r = settings.read(cx).remote.read(cx);
            assert!(!r.active);
            assert!(r.pairing.is_none());
            assert_eq!(count(r, "POST", "/api/remote/pairings"), 1);
        });
        cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            assert_eq!(
                count(
                    settings.read(cx).remote.read(cx),
                    "POST",
                    "/api/remote/pairings"
                ),
                2
            );
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn close_during_creation_cancels_the_late_qr(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "delayed");
        wait(cx, window, &settings, |r| {
            r.busy && count(r, "POST", "/api/remote/pairings") == 1
        });
        cx.update_window(window, |_, window, cx| {
            settings.update(cx, |s, cx| s.select_page(Page::Projects, cx));
            window.render_frame(cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy && count(r, "DELETE", "/api/remote/pairings/fixture-pairing-1") == 1
        });
        cx.update_window(window, |_, window, cx| {
            assert!(settings.read(cx).remote.read(cx).pairing.is_none());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn external_disable_cancels_the_displayed_qr(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "verified");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.read(|cx| {
            let r = settings.read(cx).remote.read(cx);
            let mut state = r.fixture.as_ref().unwrap().state.lock().unwrap();
            state.settings["enabled"] = json!(false);
            state.settings["availability"] = json!("off");
        });
        wait(cx, window, &settings, |r| {
            r.pairing.is_none() && count(r, "DELETE", "/api/remote/pairings/fixture-pairing-1") == 1
        });
        cx.update_window(window, |_, window, cx| {
            assert_eq!(
                count(
                    settings.read(cx).remote.read(cx),
                    "POST",
                    "/api/remote/pairings"
                ),
                1
            );
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn submitted_phone_prevents_renewal_after_the_qr_deadline(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "verified");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.read(|cx| {
            let r = settings.read(cx).remote.read(cx);
            let mut state = r.fixture.as_ref().unwrap().state.lock().unwrap();
            let pairing = state.pairing.as_mut().unwrap();
            pairing["state"] = json!("paired");
            pairing["device_id"] = json!("20000000-0000-4000-8000-000000000001");
            pairing["device_name"] = json!("Fixture iPhone");
            pairing["expires_at"] = json!(now() - 1);
        });
        wait(cx, window, &settings, |r| r.pairing_stopped);
        cx.update_window(window, |_, window, cx| {
            settings
                .read(cx)
                .remote
                .clone()
                .update(cx, |r, _| r.expire(now()));
            window.render_frame(cx);
            assert!(window.try_find("remote-qr").is_none());
            assert_eq!(
                window.find("remote-phone-name").label(),
                Some("iPhone 'Fixture iPhone' connected")
            );
            assert_eq!(
                count(
                    settings.read(cx).remote.read(cx),
                    "POST",
                    "/api/remote/pairings"
                ),
                1
            );
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn disconnected_tailscale_keeps_access_enabled_and_cannot_verify_or_pair(
        cx: &mut TestAppContext,
    ) {
        let (window, settings) = open(cx, "disconnected");
        wait(cx, window, &settings, |r| r.observed.is_some());
        cx.update_window(window, |_, window, cx| {
            assert!(
                settings
                    .read(cx)
                    .remote
                    .read(cx)
                    .observed
                    .as_ref()
                    .unwrap()
                    .enabled
            );
            assert_eq!(
                window.find("remote-connection-status").label(),
                Some("Tailscale not connected")
            );
            assert!(window.try_find("remote-verify").is_none());
            assert!(window.try_find("remote-pair-start").is_none());
            assert!(window.try_find("remote-qr").is_none());
            assert_eq!(window.find("remote-copy-address").disabled(), Some(true));
            assert_ne!(window.find("remote-toggle").disabled(), Some(true));
            window.remove_window();
        })
        .unwrap();
    }

    #[test]
    fn qr_encodes_the_complete_daemon_payload_including_its_pin() {
        let data: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../docs/mobile/pairing/exchanges.json"
        ))
        .unwrap();
        let payload = data["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "create_qr")
            .unwrap()["response"]["body"]
            .clone();
        assert_eq!(payload["qr"]["tls_spki_sha256"].as_str().unwrap().len(), 43);
        let expected = qrcode::QrCode::new(serde_json::to_vec(&payload["qr"]).unwrap()).unwrap();
        let pairing = ActivePairing::create(
            Endpoint::unix("/private/tmp/t314-no-pairing.sock"),
            serde_json::from_value(payload).unwrap(),
            Default::default(),
        )
        .unwrap();
        let actual = pairing.qr.as_ref().unwrap();
        assert_eq!(actual.width(), expected.width());
        assert_eq!(actual.to_colors(), expected.to_colors());
    }

    #[gpui_kit::test]
    fn paired_phone_can_start_another_qr_without_revoking_the_first(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "paired");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            assert!(window.try_find("remote-qr").is_none());
            assert_eq!(
                window.find("remote-phone-name").label(),
                Some("iPhone 'Fixture iPhone' connected")
            );
            for id in [
                "remote-confirm-code",
                "remote-pair-confirm",
                "remote-pair-cancel",
                "remote-pair-countdown",
            ] {
                assert!(window.try_find(id).is_none());
            }
            window.click("remote-pair-another", cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy
                && r.pairing
                    .as_ref()
                    .is_some_and(|p| p.status.state == remote::PairingState::Qr)
        });
        cx.update_window(window, |_, window, cx| {
            let remote = settings.read(cx).remote.read(cx);
            assert_eq!(count(remote, "POST", "/api/remote/pairings"), 2);
            assert_eq!(
                count(
                    remote,
                    "DELETE",
                    "/api/remote/devices/20000000-0000-4000-8000-000000000001"
                ),
                0
            );
            assert!(remote.devices.as_ref().unwrap()[0].revoked_at.is_none());
            assert!(window.find("remote-qr").visible());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn remove_revokes_the_connected_phone_then_creates_a_new_qr(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "paired");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            window.click("remote-phone-remove", cx);
            assert!(settings.read(cx).remote.read(cx).pairing.is_some());
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy
                && r.pairing
                    .as_ref()
                    .is_some_and(|p| p.status.state == remote::PairingState::Qr)
        });
        cx.update_window(window, |_, window, cx| {
            let remote = settings.read(cx).remote.read(cx);
            assert!(remote.devices.as_ref().unwrap()[0].revoked_at.is_some());
            assert_eq!(
                count(
                    remote,
                    "DELETE",
                    "/api/remote/devices/20000000-0000-4000-8000-000000000001"
                ),
                1
            );
            assert!(window.find("remote-qr").visible());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn failed_remove_keeps_the_confirmed_connected_phone(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "paired");
        wait(cx, window, &settings, |r| !r.busy && r.pairing.is_some());
        cx.update_window(window, |_, window, cx| {
            settings
                .read(cx)
                .remote
                .read(cx)
                .fixture
                .as_ref()
                .unwrap()
                .state
                .lock()
                .unwrap()
                .revoke_failed = true;
            window.click("remote-phone-remove", cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy && r.pairing_error.is_some()
        });
        cx.update_window(window, |_, window, cx| {
            let remote = settings.read(cx).remote.read(cx);
            assert!(remote.devices.as_ref().unwrap()[0].revoked_at.is_none());
            assert!(
                remote
                    .pairing
                    .as_ref()
                    .is_some_and(|p| p.status.state == remote::PairingState::Paired)
            );
            assert_eq!(
                window.find("remote-phone-name").label(),
                Some("iPhone 'Fixture iPhone' connected")
            );
            assert_eq!(count(remote, "POST", "/api/remote/pairings"), 1);
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn device_list_revocation_clears_the_connected_pane(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "paired");
        wait(cx, window, &settings, |r| {
            !r.busy && r.pairing.is_some() && r.devices.is_some()
        });
        cx.update_window(window, |_, window, cx| {
            let revoke = "remote-revoke-20000000-0000-4000-8000-000000000001";
            window.click(revoke, cx);
            window.click(revoke, cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy
                && r.pairing
                    .as_ref()
                    .is_some_and(|p| p.status.state == remote::PairingState::Qr)
        });
        cx.update_window(window, |_, window, cx| {
            assert!(window.try_find("remote-phone-name").is_none());
            assert!(window.find("remote-qr").visible());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn device_revoke_arms_then_waits_for_daemon_and_keeps_action_metadata(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "devices");
        wait(cx, window, &settings, |r| {
            !r.busy && r.devices.is_some() && r.audit_loaded
        });
        let revoke = "remote-revoke-20000000-0000-4000-8000-000000000001";
        cx.update_window(window, |_, window, cx| {
            assert_eq!(settings.read(cx).remote.read(cx).actions.len(), 3);
            window.click(revoke, cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(revoke).label(),
                Some("Confirm revoke Fixture iPhone")
            );
            assert!(
                !settings
                    .read(cx)
                    .remote
                    .read(cx)
                    .fixture
                    .as_ref()
                    .unwrap()
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(m, _, _)| m == "DELETE")
            );
            window.click(revoke, cx);
            let remote = settings.read(cx).remote.read(cx);
            assert!(remote.busy);
            assert!(remote.devices.as_ref().unwrap()[0].revoked_at.is_none());
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy && r.devices.as_ref().unwrap()[0].revoked_at.is_some()
        });
        cx.update_window(window, |_, window, _cx| {
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn retry_reads_keep_last_verified_devices_and_actions(cx: &mut TestAppContext) {
        let (window, settings) = open(cx, "devices");
        wait(cx, window, &settings, |r| {
            !r.busy && r.devices.is_some() && r.audit_loaded
        });
        cx.update_window(window, |_, window, cx| {
            settings.read(cx).remote.clone().update(cx, |r, cx| {
                r.devices_error = Some("Fixture read failed.".into());
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                settings
                    .read(cx)
                    .remote
                    .read(cx)
                    .devices
                    .as_ref()
                    .unwrap()
                    .len(),
                1
            );
            window.click("remote-devices-retry", cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy && r.devices_error.is_none()
        });
        cx.update_window(window, |_, window, cx| {
            settings.read(cx).remote.clone().update(cx, |r, cx| {
                r.audit_error = Some("Fixture read failed.".into());
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(settings.read(cx).remote.read(cx).actions.len(), 3);
            window.scroll(
                "remote-qr",
                ScrollDelta::Pixels(point(px(0.), px(-600.))),
                cx,
            );
            window.click("remote-audit-retry", cx);
        })
        .unwrap();
        wait(cx, window, &settings, |r| {
            !r.busy && r.audit_error.is_none()
        });
        cx.update_window(window, |_, window, cx| {
            assert_eq!(settings.read(cx).remote.read(cx).actions.len(), 3);
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn failed_toggle_keeps_confirmed_value_and_reports_error(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/tmp/t264-absent-remote.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut settings = None;
        let window = cx.open_window(size(px(900.), px(750.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Settings::new(endpoint.clone(), window, cx);
                view.select_launch_page("remote", cx);
                view.remote.update(cx, |remote, _| {
                    let data: serde_json::Value = serde_json::from_str(include_str!(
                        "../../../../docs/mobile/pairing/admin.json"
                    ))
                    .unwrap();
                    remote.observed = Some(
                        serde_json::from_value(
                            data["cases"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .find(|case| case["name"] == "enable_listener")
                                .unwrap()["response"]["body"]
                                .clone(),
                        )
                        .unwrap(),
                    );
                    remote.active = true;
                });
                view
            });
            settings = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let settings = settings.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(settings.read(cx).app_scope);
            assert!(window.find("remote-toggle").visible());
            window.click("remote-toggle", cx);
            let remote = settings.read(cx).remote.read(cx);
            assert!(remote.busy);
            assert!(
                remote.observed.as_ref().unwrap().enabled,
                "pending switch stays confirmed"
            );
        })
        .unwrap();
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
            if cx.read(|cx| !settings.read(cx).remote.read(cx).busy) {
                break;
            }
        }
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let remote = settings.read(cx).remote.read(cx);
            assert!(!remote.busy);
            assert!(remote.observed.as_ref().unwrap().enabled);
            assert!(remote.error.is_some());
            window.click("remote-retry", cx);
            window.remove_window();
        })
        .unwrap();
    }
}
