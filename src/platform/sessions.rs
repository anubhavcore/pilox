//! Per-app volume for Pilox Remote's mixer (Remote Phase 4A): the audio sessions of the default
//! output, each app's volume and mute (`ISimpleAudioVolume`). Like the capture side
//! (`capture.rs`), session changes are events: an `IAudioSessionNotification` for new sessions
//! and one `IAudioSessionEvents` per session (volume, state, gone), each only calling a `fn`
//! sink (docs/RULES.md §3). Exists only while a phone has the Apps tab open; every registration is
//! undone on drop. Lives on T2 (MTA).

use windows::core::{implement, Interface, Ref, Result, BOOL, GUID, PCWSTR};
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive,
    AudioSessionStateExpired, IAudioSessionControl, IAudioSessionControl2, IAudioSessionEvents,
    IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDeviceEnumerator, ISimpleAudioVolume,
};
use windows::Win32::System::Com::CLSCTX_ALL;

/// Sessions watched at most (a browser with many tabs still shares a few).
pub const MAX_SESSIONS: usize = 64;

/// Called when a session appeared, changed state or volume (not by Pilox), or went away.
pub type Sink = fn();

/// The event context Pilox's own volume writes carry: their change notifications are not
/// echoed back as signals (the phone that moved the slider already shows the value).
const OWN: GUID = GUID::from_u128(0x5f1c_7a52_3b0e_4d91_9a7e_51c0_8d2e_4a11);

#[implement(IAudioSessionEvents)]
struct Events {
    sink: Sink,
}

impl IAudioSessionEvents_Impl for Events_Impl {
    fn OnDisplayNameChanged(&self, _name: &PCWSTR, _ctx: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _path: &PCWSTR, _ctx: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _v: f32, _mute: BOOL, ctx: *const GUID) -> Result<()> {
        // SAFETY: a non-null context points to the GUID the writer passed, live for the call.
        if ctx.is_null() || unsafe { *ctx } != OWN {
            (self.sink)();
        }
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
struct Created {
    sink: Sink,
}

impl IAudioSessionNotification_Impl for Created_Impl {
    fn OnSessionCreated(&self, _session: Ref<IAudioSessionControl>) -> Result<()> {
        (self.sink)();
        Ok(())
    }
}

/// One app session with its events registration.
struct Session {
    control: IAudioSessionControl,
    events: IAudioSessionEvents,
    volume: ISimpleAudioVolume,
    pid: u32,
    active: bool,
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

/// One app's sound: its process, volume (0..=1), mute, and whether it is playing now.
#[derive(Clone, Debug, PartialEq)]
pub struct AppVolume {
    pub pid: u32,
    pub volume: f32,
    pub muted: bool,
    pub active: bool,
}

/// The default output's app sessions, watched. Field order is drop order: the sessions, then
/// the manager's notification, then the manager.
pub struct RenderSessions {
    sessions: Vec<Session>,
    notify: Option<IAudioSessionNotification>,
    manager: IAudioSessionManager2,
    sink: Sink,
}

impl Drop for RenderSessions {
    fn drop(&mut self) {
        self.sessions.clear();
        if let Some(n) = &self.notify {
            // SAFETY: unregisters the notification registered on this manager.
            unsafe {
                let _ = self.manager.UnregisterSessionNotification(n);
            }
        }
    }
}

impl RenderSessions {
    /// The default output's session manager, with new-session notifications.
    pub fn open(en: &IMMDeviceEnumerator, sink: Sink) -> Result<Self> {
        // SAFETY: COM calls on live objects owned by this thread.
        let manager: IAudioSessionManager2 = unsafe {
            en.GetDefaultAudioEndpoint(eRender, eMultimedia)?
                .Activate(CLSCTX_ALL, None)?
        };
        let n: IAudioSessionNotification = Created { sink }.into();
        // SAFETY: registers an object this value owns and unregisters on drop.
        let notify = unsafe { manager.RegisterSessionNotification(&n) }
            .is_ok()
            .then_some(n);
        Ok(Self {
            sessions: Vec::new(),
            notify,
            manager,
            sink,
        })
    }

    /// Re-registers events on the current sessions and returns every app's sound, one entry
    /// per process (its sessions together), Pilox and the system sounds left out. Enumerating
    /// is also what makes Windows send new-session notifications.
    pub fn rescan(&mut self) -> Vec<AppVolume> {
        self.sessions.clear();
        let me = std::process::id();
        let sink = self.sink;
        // SAFETY: COM calls on live objects; each registered events object is owned by a
        // `Session` that unregisters it on drop.
        unsafe {
            if let Ok(list) = self.manager.GetSessionEnumerator() {
                let n = list.GetCount().unwrap_or(0).clamp(0, MAX_SESSIONS as i32);
                for i in 0..n {
                    let Ok(control) = list.GetSession(i) else {
                        continue;
                    };
                    let Ok(c2) = control.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    // S_OK: the system sounds session; S_FALSE: an app's.
                    if c2.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK {
                        continue;
                    }
                    let state = control.GetState().unwrap_or(AudioSessionStateExpired);
                    let pid = c2.GetProcessId().unwrap_or(0);
                    if state == AudioSessionStateExpired || pid == 0 || pid == me {
                        continue;
                    }
                    let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                        continue;
                    };
                    let events: IAudioSessionEvents = Events { sink }.into();
                    if control.RegisterAudioSessionNotification(&events).is_ok() {
                        self.sessions.push(Session {
                            control,
                            events,
                            volume,
                            pid,
                            active: state == AudioSessionStateActive,
                        });
                    }
                }
            }
        }
        let mut out: Vec<AppVolume> = Vec::new();
        for s in &self.sessions {
            // SAFETY: reads on a live session volume.
            let (v, m) = unsafe {
                (
                    s.volume.GetMasterVolume().unwrap_or(1.0),
                    s.volume.GetMute().map(|b| b.as_bool()).unwrap_or(false),
                )
            };
            match out.iter_mut().find(|a| a.pid == s.pid) {
                // An app's sessions move together; it reads as its loudest and as muted only
                // when all of them are.
                Some(a) => {
                    a.volume = a.volume.max(v);
                    a.muted &= m;
                    a.active |= s.active;
                }
                None => out.push(AppVolume {
                    pid: s.pid,
                    volume: v,
                    muted: m,
                    active: s.active,
                }),
            }
        }
        out
    }

    /// Sets every session of `pid`; how many took it.
    pub fn set_volume(&self, pid: u32, v: f32) -> usize {
        let v = v.clamp(0.0, 1.0);
        self.each(pid, |s| {
            // SAFETY: a write on a live session volume with a context GUID that outlives it.
            unsafe { s.SetMasterVolume(v, &OWN) }
        })
    }

    pub fn set_mute(&self, pid: u32, mute: bool) -> usize {
        self.each(pid, |s| {
            // SAFETY: as `set_volume`.
            unsafe { s.SetMute(mute, &OWN) }
        })
    }

    fn each(&self, pid: u32, f: impl Fn(&ISimpleAudioVolume) -> Result<()>) -> usize {
        self.sessions
            .iter()
            .filter(|s| s.pid == pid)
            .filter(|s| f(&s.volume).is_ok())
            .count()
    }
}
