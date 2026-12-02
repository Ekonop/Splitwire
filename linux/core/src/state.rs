//! Runtime state and the event stream consumed by supervisors and the tray.

use crate::health::HealthReport;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Off,
    Starting,
    On,
    Stopping,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeState {
    pub phase: Phase,
    /// "off" | "warp" | "bypass" | "both"
    pub mode: String,
    pub warp_phase: Phase,
    pub bypass_phase: Phase,
    pub started_at: Option<u64>,
    pub endpoint: Option<String>,
    pub warp_status: String,
    pub warp_full_tunnel: bool,
    pub warp_protocol: Option<String>,
    pub ciadpi_pid: Option<u32>,
    pub bind: Option<String>,
    pub socks_port: u16,
    pub pac_port: u16,
    pub pac_url: Option<String>,
    pub http_proxy: Option<String>,
    pub https_proxy: Option<String>,
    pub socks_proxy: Option<String>,
    pub desktop_backend: String,
    pub error: Option<ApiError>,
    pub health: Option<HealthReport>,
    pub updated_at: u64,
}

impl RuntimeState {
    /// Recomputes the aggregate `mode` and `phase` from `warp_phase` and `bypass_phase`.
    pub fn recompute_overall(&mut self) {
        let w_active = matches!(self.warp_phase, Phase::On | Phase::Starting | Phase::Stopping);
        let b_active = matches!(self.bypass_phase, Phase::On | Phase::Starting | Phase::Stopping);
        self.mode = match (w_active, b_active) {
            (true, true) => "both".into(),
            (true, false) => "warp".into(),
            (false, true) => "bypass".into(),
            (false, false) => {
                if self.warp_phase == Phase::Failed {
                    "warp".into()
                } else if self.bypass_phase == Phase::Failed {
                    "bypass".into()
                } else {
                    "off".into()
                }
            }
        };
        self.phase = if self.warp_phase == Phase::Starting || self.bypass_phase == Phase::Starting {
            Phase::Starting
        } else if self.warp_phase == Phase::Stopping || self.bypass_phase == Phase::Stopping {
            Phase::Stopping
        } else if self.warp_phase == Phase::On || self.bypass_phase == Phase::On {
            Phase::On
        } else if self.warp_phase == Phase::Failed || self.bypass_phase == Phase::Failed {
            Phase::Failed
        } else {
            Phase::Off
        };
    }
}

impl Default for RuntimeState {
    fn default() -> Self {
        RuntimeState {
            phase: Phase::Off,
            mode: "off".into(),
            warp_phase: Phase::Off,
            bypass_phase: Phase::Off,
            started_at: None,
            endpoint: None,
            warp_status: String::new(),
            warp_full_tunnel: false,
            warp_protocol: None,
            ciadpi_pid: None,
            bind: None,
            socks_port: 0,
            pac_port: 0,
            pac_url: None,
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            desktop_backend: "none".into(),
            error: None,
            health: None,
            updated_at: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub at: u64,
    pub kind: String,
    pub message: String,
    pub state: RuntimeState,
}

#[derive(Default)]
pub struct EventBus {
    seq: AtomicU64,
    subs: Mutex<Vec<Sender<Event>>>,
    recent: Mutex<VecDeque<Event>>,
}

impl EventBus {
    pub fn publish(&self, kind: &str, message: impl Into<String>, state: RuntimeState) -> Event {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let event = Event {
            seq,
            at: crate::now(),
            kind: kind.to_string(),
            message: message.into(),
            state,
        };
        {
            let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
            recent.push_back(event.clone());
            while recent.len() > 200 {
                recent.pop_front();
            }
        }
        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain(|s| s.send(event.clone()).is_ok());
        event
    }

    pub fn subscribe(&self) -> std::sync::mpsc::Receiver<Event> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.subs.lock().unwrap_or_else(|e| e.into_inner()).push(tx);
        rx
    }

    pub fn recent(&self) -> Vec<Event> {
        self.recent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_fan_out_and_are_bounded() {
        let bus = EventBus::default();
        let rx = bus.subscribe();
        let e = bus.publish("phase", "starting", RuntimeState::default());
        assert_eq!(e.seq, 1);
        assert_eq!(rx.recv().unwrap().kind, "phase");
        for _ in 0..250 {
            bus.publish("tick", "x", RuntimeState::default());
        }
        assert_eq!(bus.recent().len(), 200);
    }

    #[test]
    fn recomputes_overall_mode_and_phase() {
        let mut s = RuntimeState::default();
        assert_eq!(s.mode, "off");
        assert_eq!(s.phase, Phase::Off);

        s.warp_phase = Phase::On;
        s.recompute_overall();
        assert_eq!(s.mode, "warp");
        assert_eq!(s.phase, Phase::On);

        s.bypass_phase = Phase::On;
        s.recompute_overall();
        assert_eq!(s.mode, "both");
        assert_eq!(s.phase, Phase::On);

        s.warp_phase = Phase::Off;
        s.recompute_overall();
        assert_eq!(s.mode, "bypass");
        assert_eq!(s.phase, Phase::On);

        s.bypass_phase = Phase::Off;
        s.recompute_overall();
        assert_eq!(s.mode, "off");
        assert_eq!(s.phase, Phase::Off);
    }
}
