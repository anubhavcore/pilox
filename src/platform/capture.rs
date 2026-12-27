//! Capture endpoints for the global mic mute and the call timer (ARCHITECTURE §9.7). Every
//! active capture endpoint's `IAudioEndpointVolume` (mute), and its `IAudioSessionManager2` with
//! an `IAudioSessionNotification` plus one `IAudioSessionEvents` per session, so a capture
//! session becoming active (a call starting) is an event, not a poll. Lives on T2; callbacks
//! only call a `fn` sink (docs/RULES.md §3). Every registration is undone on drop.

use windows::core::{implement, Ref, Result, BOOL, GUID, PCWSTR};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive,
    IAudioSessionControl, IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionManager2,
    IAudioSessionNotification, IAudioSessionNotification_Impl, IMMDevice, IMMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};

/// Capture endpoints handled at most (USB headsets, webcams, arrays: a handful in practice).
pub const MAX_ENDPOINTS: usize = 16;
/// Sessions watched per endpoint at most.
pub const MAX_SESSIONS: usize = 64;

/// (endpoint id, muted).
pub type MuteState = (String, bool);

/// Called when a capture session appeared or changed state.
pub type SessionSink = fn();

#[implement(IAudioSessionEvents)]
struct SessionEvents {
    sink: SessionSink,
}

impl IAudioSessionEvents_Impl for SessionEvents_Impl {
    fn OnDisplayNameChanged(&self, _name: &PCWSTR, _ctx: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _path: &PCWSTR, _ctx: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _v: f32, _mute: BOOL, _ctx: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(
        &self,
        _count: u32,
        _volumes: *const f32,
        _changed: u32,
        _ctx: *const GUID,
    ) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _param: *const GUID, _ctx: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _state: AudioSessionState) -> Result<()> {
        (self.sink)();
        Ok(())
    }
    fn OnSessionDisconnected(&self, _reason: AudioSessionDisconnectReason) -> Result<()> {
        (self.sink)();
        Ok(())
    }
}

#[implement(IAudioSessionNotification)]
struct SessionCreated {
    sink: SessionSink,
}

impl IAudioSessionNotification_Impl for SessionCreated_Impl {
    fn OnSessionCreated(&self, _session: Ref<IAudioSessionControl>) -> Result<()> {
        (self.sink)();
        Ok(())
    }
}

/// One session with its events registration.
struct Session {
    control: IAudioSessionControl,
    events: IAudioSessionEvents,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: unregisters the events object registered on this control.
        unsafe {
            let _ = self
                .control
                .UnregisterAudioSessionNotification(&self.events);
        }
    }
}

/// One active capture endpoint. Field order is drop order: sessions, then the manager
/// notification, then the COM objects.
struct Endpoint {
    sessions: Vec<Session>,
    notify: Option<IAudioSessionNotification>,
    manager: Option<IAudioSessionManager2>,
    volume: IAudioEndpointVolume,
    id: String,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.sessions.clear();
        if let (Some(m), Some(n)) = (&self.manager, &self.notify) {
            // SAFETY: unregisters the notification registered on this manager.
            unsafe {
                let _ = m.UnregisterSessionNotification(n);
            }
        }
    }
}

fn device_id(d: &IMMDevice) -> Result<String> {
    // SAFETY: GetId returns a CoTaskMem string that is copied and freed exactly once.
    unsafe {
        let p = d.GetId()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s)
    }
}

/// Every active capture endpoint, with session watching.
pub struct Capture {
    endpoints: Vec<Endpoint>,
    sink: SessionSink,
}

impl Capture {
    pub fn open(en: &IMMDeviceEnumerator, sink: SessionSink) -> Result<Self> {
        let mut endpoints = Vec::new();
        // SAFETY: COM calls on live objects owned by this thread.
        unsafe {
            let list = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let n = list.GetCount()?.min(MAX_ENDPOINTS as u32);
            for i in 0..n {
                let d = list.Item(i)?;
                let volume: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None)?;
                let mut ep = Endpoint {
                    sessions: Vec::new(),
                    notify: None,
                    manager: None,
                    volume,
                    id: device_id(&d)?,
                };
                // Session watching is best effort: an endpoint without it still mutes.
                if let Ok(m) = d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) {
                    let n: IAudioSessionNotification = SessionCreated { sink }.into();
                    if m.RegisterSessionNotification(&n).is_ok() {
                        ep.notify = Some(n);
                    }
                    ep.manager = Some(m);
                }
                endpoints.push(ep);
            }
        }
        let mut c = Self { endpoints, sink };
        c.rescan();
        Ok(c)
    }

    /// Re-registers session events on the current sessions and returns how many capture
    /// sessions are active. Called after any session signal.
    pub fn rescan(&mut self) -> usize {
        let mut active = 0;
        let sink = self.sink;
        for ep in &mut self.endpoints {
            ep.sessions.clear();
            let Some(m) = &ep.manager else {
                continue;
            };
            // SAFETY: COM calls on live objects; each registered events object is owned by a
            // `Session` that unregisters it on drop.
            unsafe {
                let Ok(list) = m.GetSessionEnumerator() else {
                    continue;
                };
                let n = list.GetCount().unwrap_or(0).clamp(0, MAX_SESSIONS as i32);
                for i in 0..n {
                    let Ok(control) = list.GetSession(i) else {
                        continue;
                    };
                    if control
                        .GetState()
                        .is_ok_and(|s| s == AudioSessionStateActive)
                    {
                        active += 1;
                    }
                    let events: IAudioSessionEvents = SessionEvents { sink }.into();
                    if control.RegisterAudioSessionNotification(&events).is_ok() {
                        ep.sessions.push(Session { control, events });
                    }
                }
            }
        }
        active
    }

    /// (endpoint id, muted) for every endpoint.
    pub fn mutes(&self) -> Vec<(String, bool)> {
        self.endpoints
            .iter()
            .map(|e| {
                // SAFETY: getter on a live endpoint volume object.
                let m = unsafe { e.volume.GetMute() }.is_ok_and(|b| b.as_bool());
                (e.id.clone(), m)
            })
            .collect()
    }

    /// Applies a mute state per endpoint id; endpoints not listed are left alone.
    pub fn set_mutes(&self, plan: &[(String, bool)]) -> Result<()> {
        for e in &self.endpoints {
            if let Some((_, m)) = plan.iter().find(|(id, _)| *id == e.id) {
                // SAFETY: setter on a live object; a null event context is allowed.
                unsafe { e.volume.SetMute(*m, std::ptr::null())? };
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.endpoints.is_empty()
    }
}

/// What the global mute toggle does (pure): when any endpoint is live, mute them all and
/// remember the states before; when all are muted, put back what was remembered (endpoints
/// that were already muted stay muted), or unmute all when nothing was remembered.
/// Returns the plan and what to remember next.
pub fn toggle_plan(
    current: &[MuteState],
    saved: Option<&[MuteState]>,
) -> (Vec<MuteState>, Option<Vec<MuteState>>) {
    if current.iter().any(|(_, m)| !m) {
        let plan = current.iter().map(|(id, _)| (id.clone(), true)).collect();
        return (plan, Some(current.to_vec()));
    }
    let plan = current
        .iter()
        .map(|(id, _)| {
            let before = saved
                .and_then(|s| s.iter().find(|(sid, _)| sid == id))
                .is_some_and(|(_, m)| *m);
            (id.clone(), before)
        })
        .collect();
    (plan, None)
}

/// True when every endpoint is muted (an empty list counts as not muted). Pure.
pub fn all_muted(states: &[(String, bool)]) -> bool {
    !states.is_empty() && states.iter().all(|(_, m)| *m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[(&str, bool)]) -> Vec<(String, bool)> {
        v.iter().map(|(a, b)| (a.to_string(), *b)).collect()
    }

    #[test]
    fn toggle_mutes_all_then_restores_exactly() {
        let before = s(&[("a", false), ("b", true), ("c", false)]);
        let (plan, saved) = toggle_plan(&before, None);
        assert_eq!(plan, s(&[("a", true), ("b", true), ("c", true)]));
        let saved = saved.expect("remembers");
        let (back, saved2) = toggle_plan(&plan, Some(&saved));
        assert_eq!(back, before, "b was muted before and stays muted");
        assert!(saved2.is_none());
    }

    #[test]
    fn all_muted_without_memory_unmutes_all() {
        let (plan, saved) = toggle_plan(&s(&[("a", true), ("b", true)]), None);
        assert_eq!(plan, s(&[("a", false), ("b", false)]));
        assert!(saved.is_none());
        // An endpoint that appeared while muted is unmuted (it has no remembered state).
        let saved = s(&[("a", false)]);
        let (plan, _) = toggle_plan(&s(&[("a", true), ("new", true)]), Some(&saved));
        assert_eq!(plan, s(&[("a", false), ("new", false)]));
    }

    #[test]
    fn all_muted_needs_endpoints() {
        assert!(!all_muted(&[]));
        assert!(all_muted(&s(&[("a", true)])));
        assert!(!all_muted(&s(&[("a", true), ("b", false)])));
    }
}
