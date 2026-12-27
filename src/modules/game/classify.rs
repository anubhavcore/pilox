//! Fullscreen classification of the foreground window (ARCHITECTURE §9.6). Pure: the platform
//! layer reads the window and shell state on a foreground or move event and passes it in.

/// `SHQueryUserNotificationState` result, by its documented numeric values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quns {
    NotPresent,
    /// A full-screen application is running, or presentation settings are applied.
    Busy,
    /// A Direct3D application owns the screen in exclusive mode.
    D3dFullScreen,
    Presentation,
    AcceptsNotifications,
    QuietTime,
    /// A full-screen Store app is running.
    App,
    Unknown,
}

impl Quns {
    pub fn from_raw(v: i32) -> Quns {
        match v {
            1 => Quns::NotPresent,
            2 => Quns::Busy,
            3 => Quns::D3dFullScreen,
            4 => Quns::Presentation,
            5 => Quns::AcceptsNotifications,
            6 => Quns::QuietTime,
            7 => Quns::App,
            _ => Quns::Unknown,
        }
    }
}

/// Physical pixels, right and bottom exclusive (a Win32 `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        self.left <= x && x < self.right && self.top <= y && y < self.bottom
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Foreground {
    pub window: RectI,
    /// Full rectangle of the monitor the window is on (not the work area).
    pub monitor: RectI,
    /// `WS_MAXIMIZE` is set.
    pub maximised: bool,
    /// `WS_CAPTION` is set: a title bar. A game or a full-screen video has none.
    pub captioned: bool,
    /// Desktop or taskbar (Progman, WorkerW, Shell_TrayWnd): they span the monitor but are
    /// not applications.
    pub shell: bool,
    /// One of Pilox's own windows.
    pub own: bool,
    /// Hidden or DWM-cloaked (a suspended Store app keeps a full-size window).
    pub hidden: bool,
    pub quns: Quns,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Fullscreen {
    #[default]
    None,
    /// A window covering the whole monitor: Pilox can draw over it (game strip).
    Borderless,
    /// Exclusive-mode Direct3D: nothing can be drawn over it, so the island hides.
    Exclusive,
    /// Presentation mode: the island hides so it does not appear on a projector.
    Presentation,
}

pub fn classify(f: &Foreground) -> Fullscreen {
    if f.own || f.shell || f.hidden {
        return Fullscreen::None;
    }
    match f.quns {
        Quns::D3dFullScreen => return Fullscreen::Exclusive,
        Quns::Presentation => return Fullscreen::Presentation,
        _ => {}
    }
    let m = f.monitor;
    let w = f.window;
    let covers = m.right > m.left
        && m.bottom > m.top
        && w.left <= m.left
        && w.top <= m.top
        && w.right >= m.right
        && w.bottom >= m.bottom;
    // A maximised window also covers the monitor when the taskbar auto-hides. It is an
    // ordinary window unless the shell itself reports a full-screen application, and never
    // when it keeps its title bar: on the owner's PC the shell reported "busy" for a maximised
    // File Explorer (another overlay runs there), and the clock gave way to the game strip.
    let ordinary = f.maximised && (f.captioned || !matches!(f.quns, Quns::Busy | Quns::App));
    if covers && !ordinary {
        Fullscreen::Borderless
    } else {
        Fullscreen::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: RectI = RectI {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    fn fg(window: RectI) -> Foreground {
        Foreground {
            window,
            monitor: MON,
            maximised: false,
            captioned: false,
            shell: false,
            own: false,
            hidden: false,
            quns: Quns::AcceptsNotifications,
        }
    }

    #[test]
    fn classifier_table() {
        let work_area = RectI {
            bottom: 1032,
            ..MON
        };
        let framed = RectI {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1088,
        };
        let second = RectI {
            left: 1920,
            top: 0,
            right: 4480,
            bottom: 1440,
        };
        let cases = [
            (
                "windowed",
                fg(RectI {
                    left: 100,
                    top: 100,
                    right: 900,
                    bottom: 700,
                }),
                Fullscreen::None,
            ),
            (
                "maximised above the taskbar",
                Foreground {
                    maximised: true,
                    ..fg(work_area)
                },
                Fullscreen::None,
            ),
            ("borderless game", fg(MON), Fullscreen::Borderless),
            (
                "borderless, one pixel short",
                fg(RectI {
                    bottom: 1079,
                    ..MON
                }),
                Fullscreen::None,
            ),
            (
                "borderless, larger than the monitor",
                fg(framed),
                Fullscreen::Borderless,
            ),
            (
                "maximised with an auto-hide taskbar",
                Foreground {
                    maximised: true,
                    ..fg(framed)
                },
                Fullscreen::None,
            ),
            (
                "maximised File Explorer while the shell reports busy (owner, Phase 9.1)",
                Foreground {
                    maximised: true,
                    captioned: true,
                    quns: Quns::Busy,
                    ..fg(framed)
                },
                Fullscreen::None,
            ),
            (
                "maximised video the shell calls full screen",
                Foreground {
                    maximised: true,
                    quns: Quns::Busy,
                    ..fg(framed)
                },
                Fullscreen::Borderless,
            ),
            (
                "store app full screen",
                Foreground {
                    maximised: true,
                    quns: Quns::App,
                    ..fg(MON)
                },
                Fullscreen::Borderless,
            ),
            (
                "exclusive d3d",
                Foreground {
                    quns: Quns::D3dFullScreen,
                    ..fg(MON)
                },
                Fullscreen::Exclusive,
            ),
            (
                "exclusive d3d reported before the resize",
                Foreground {
                    quns: Quns::D3dFullScreen,
                    ..fg(work_area)
                },
                Fullscreen::Exclusive,
            ),
            (
                "presentation mode",
                Foreground {
                    quns: Quns::Presentation,
                    ..fg(work_area)
                },
                Fullscreen::Presentation,
            ),
            (
                "desktop",
                Foreground {
                    shell: true,
                    ..fg(MON)
                },
                Fullscreen::None,
            ),
            (
                "desktop while a d3d app is flagged",
                Foreground {
                    shell: true,
                    quns: Quns::D3dFullScreen,
                    ..fg(MON)
                },
                Fullscreen::None,
            ),
            (
                "pilox itself",
                Foreground {
                    own: true,
                    ..fg(MON)
                },
                Fullscreen::None,
            ),
            (
                "cloaked full-size window",
                Foreground {
                    hidden: true,
                    ..fg(MON)
                },
                Fullscreen::None,
            ),
            (
                "second monitor borderless",
                Foreground {
                    monitor: second,
                    ..fg(second)
                },
                Fullscreen::Borderless,
            ),
            (
                "window on the wrong monitor",
                Foreground {
                    monitor: second,
                    ..fg(MON)
                },
                Fullscreen::None,
            ),
            (
                "empty monitor rect",
                Foreground {
                    monitor: RectI {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    },
                    ..fg(MON)
                },
                Fullscreen::None,
            ),
        ];
        for (name, f, want) in cases {
            assert_eq!(classify(&f), want, "{name}");
        }
    }

    #[test]
    fn raw_notification_states() {
        let all = [
            Quns::Unknown,
            Quns::NotPresent,
            Quns::Busy,
            Quns::D3dFullScreen,
            Quns::Presentation,
            Quns::AcceptsNotifications,
            Quns::QuietTime,
            Quns::App,
            Quns::Unknown,
        ];
        for (raw, want) in all.iter().enumerate() {
            assert_eq!(Quns::from_raw(raw as i32), *want);
        }
        assert_eq!(Quns::from_raw(-1), Quns::Unknown);
    }
}
