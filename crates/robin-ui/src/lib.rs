//! Standalone iOS-inspired Liquid Glass UI crate for Robin, powered by Rune (`anomalyco/rune`).
//! Features large continuous-feel corners (`28-32pt` glass sheets, `999pt` full pills),
//! GPU `backdrop_blur`, specular `border_gradient`, and flat iOS grouped lists (zero card-in-card).

#![forbid(unsafe_code)]

use robin_protocol::{BufferProfile, CodecConfig};
use rune::tok::{motion, type_};
use rune::{Color, Cx, El, col, el, row, text};
use uuid::Uuid;

/// Platform layout hint so the same Liquid Glass UI adapts cleanly between Windows and Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPlatform {
    #[default]
    Desktop,
    Mobile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceItem {
    pub device_id: Uuid,
    pub name: String,
    pub address: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamStatus {
    #[default]
    Idle,
    Discovering,
    Connecting,
    Streaming,
    Reconnecting { attempt: u32 },
}

/// Actions emitted by UI interactions for the host app (Windows or Android) to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum RobinUiAction {
    ToggleStream,
    SelectDevice(Uuid),
    SwitchCodec(CodecConfig),
    SetBufferProfile(BufferProfile),
    ToggleAutoReconnect(bool),
    ToggleAutoResume(bool),
    ToggleLaunchOnStartup(bool),
    ToggleMute(bool),
}

/// Complete reactive state rendered by `robin_view`.
#[derive(Debug, Clone)]
pub struct RobinUiState {
    pub platform: UiPlatform,
    pub local_device_name: String,
    pub active_output_device: String,
    pub status: StreamStatus,
    pub codec: CodecConfig,
    pub buffer_profile: BufferProfile,
    pub muted: bool,
    pub auto_reconnect: bool,
    pub auto_resume: bool,
    pub launch_on_startup: bool,
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_percent: f32,
    /// Normalized 0.0..=1.0 audio level driving the Liquid Glass visualizer.
    pub audio_level: f32,
    /// 12-band normalized visualizer levels (0.0..=1.0).
    pub spectrum: [f32; 12],
    pub devices: Vec<DeviceItem>,
    pub pending_actions: Vec<RobinUiAction>,
}

impl Default for RobinUiState {
    fn default() -> Self {
        Self {
            platform: UiPlatform::Desktop,
            local_device_name: "Robin Studio".into(),
            active_output_device: "System Audio Loopback".into(),
            status: StreamStatus::Idle,
            codec: CodecConfig::default(),
            buffer_profile: BufferProfile::Balanced,
            muted: false,
            auto_reconnect: true,
            auto_resume: true,
            launch_on_startup: true,
            rtt_ms: 0.0,
            jitter_ms: 0.0,
            loss_percent: 0.0,
            audio_level: 0.0,
            spectrum: [0.15; 12],
            devices: Vec::new(),
            pending_actions: Vec::new(),
        }
    }
}

impl RobinUiState {
    pub fn drain_actions(&mut self) -> Vec<RobinUiAction> {
        std::mem::take(&mut self.pending_actions)
    }

    pub fn push_action(&mut self, action: RobinUiAction) {
        self.pending_actions.push(action);
    }

    /// Update the 12-bar visualizer smoothly from a scalar RMS level.
    pub fn set_audio_level(&mut self, rms: f32) {
        let clamped = rms.clamp(0.0, 1.0);
        self.audio_level = clamped;
        const WEIGHTS: [f32; 12] = [
            0.42, 0.65, 0.88, 1.0, 0.92, 0.78, 0.70, 0.86, 0.96, 0.76, 0.58, 0.38,
        ];
        for (slot, w) in self.spectrum.iter_mut().zip(WEIGHTS) {
            *slot = (clamped * w).clamp(0.12, 1.0);
        }
    }
}

/// iOS Liquid Glass color palette & specular highlight tokens (Display-P3).
#[derive(Clone, Copy)]
pub struct GlassPalette {
    pub canvas_bg: Color,
    pub orb_cyan: Color,
    pub orb_indigo: Color,
    pub orb_teal: Color,
    pub glass_surface: Color,
    pub glass_surface_elevated: Color,
    pub specular_top: Color,
    pub specular_bottom: Color,
    pub hairline: Color,
    pub glass_hover: Color,
    pub glass_press: Color,
    pub accent_cyan: Color,
    pub accent_emerald: Color,
    pub accent_amber: Color,
    pub accent_rose: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub shadow_deep: Color,
    pub shadow_soft: Color,
}

impl GlassPalette {
    pub fn ios_liquid_dark() -> Self {
        Self {
            canvas_bg: Color::p3a(0.03, 0.045, 0.09, 1.0),
            orb_cyan: Color::p3a(0.12, 0.74, 1.0, 0.36),
            orb_indigo: Color::p3a(0.46, 0.32, 1.0, 0.30),
            orb_teal: Color::p3a(0.14, 0.88, 0.72, 0.22),
            glass_surface: Color::p3a(1.0, 1.0, 1.0, 0.085),
            glass_surface_elevated: Color::p3a(1.0, 1.0, 1.0, 0.17),
            specular_top: Color::p3a(1.0, 1.0, 1.0, 0.36),
            specular_bottom: Color::p3a(1.0, 1.0, 1.0, 0.08),
            hairline: Color::p3a(1.0, 1.0, 1.0, 0.09),
            glass_hover: Color::p3a(1.0, 1.0, 1.0, 0.14),
            glass_press: Color::p3a(1.0, 1.0, 1.0, 0.22),
            accent_cyan: Color::p3a(0.24, 0.82, 1.0, 1.0),
            accent_emerald: Color::p3a(0.20, 0.90, 0.62, 1.0),
            accent_amber: Color::p3a(1.0, 0.78, 0.28, 1.0),
            accent_rose: Color::p3a(1.0, 0.36, 0.44, 1.0),
            text_primary: Color::p3a(0.98, 0.99, 1.0, 0.96),
            text_secondary: Color::p3a(0.78, 0.85, 0.95, 0.68),
            shadow_deep: Color::p3a(0.0, 0.02, 0.06, 0.45),
            shadow_soft: Color::p3a(0.0, 0.03, 0.08, 0.24),
        }
    }
}

/// Large super-rounded iOS Liquid Glass sheet (`radius = 30pt`).
fn liquid_sheet(p: GlassPalette, key: &str, pad: f32, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .padding(pad)
        .radius(30.0)
        .fill(p.glass_surface)
        .backdrop_blur(28.0)
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .shadow(2.0, 10.0, p.shadow_soft)
        .shadow(16.0, 40.0, p.shadow_deep)
        .child(content)
}

/// iOS grouped section: title sits outside above a single flat Liquid Glass sheet.
fn ios_section(p: GlassPalette, key: &str, title: &str, rows: Vec<El>) -> El {
    let count = rows.len();
    let mut list = col().key(format!("{key}-list")).w_full();
    for (idx, item) in rows.into_iter().enumerate() {
        list = list.child(item);
        if idx + 1 < count {
            list = list.child(
                el().key(format!("{key}-sep-{idx}"))
                    .h(1.0)
                    .ml(16.0)
                    .mr(16.0)
                    .fill(p.hairline)
                    .a11y_hidden(),
            );
        }
    }

    col()
        .key(key)
        .w_full()
        .gap(8.0)
        .child(
            text(title)
                .font(type_::SECTION)
                .color(p.text_secondary)
                .ml(14.0),
        )
        .child(liquid_sheet(p, &format!("{key}-sheet"), 6.0, list))
}

fn status_pill(p: GlassPalette, status: StreamStatus) -> El {
    let (label, dot_color) = match status {
        StreamStatus::Idle => ("Ready", p.text_secondary),
        StreamStatus::Discovering => ("Listening", p.accent_cyan),
        StreamStatus::Connecting => ("Connecting", p.accent_amber),
        StreamStatus::Streaming => ("Live", p.accent_emerald),
        StreamStatus::Reconnecting { .. } => ("Reconnecting", p.accent_amber),
    };

    row()
        .key("status-badge")
        .px(14.0)
        .py(7.0)
        .gap(8.0)
        .center_y()
        .radius(999.0)
        .fill(p.glass_surface_elevated)
        .backdrop_blur(20.0)
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .child(
            el().key("status-dot")
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(dot_color),
        )
        .child(text(label).font(type_::SECTION).color(p.text_primary))
}

/// Full-pill iOS Segmented Control for Opus vs Lossless PCM.
fn ios_codec_segmented(p: GlassPalette, current: CodecConfig) -> El {
    let is_lossless = current.is_lossless();

    let opus_seg = el()
        .key("codec-opus")
        .role("button")
        .label("Opus Low Latency")
        .focusable(true)
        .grow(1.0)
        .py(9.0)
        .center()
        .radius(999.0)
        .fill(if !is_lossless {
            p.glass_surface_elevated
        } else {
            Color::p3a(0.0, 0.0, 0.0, 0.0)
        })
        .border_gradient(
            if !is_lossless { 1.0 } else { 0.0 },
            p.specular_top,
            p.specular_bottom,
        )
        .hover(p.glass_hover)
        .press(p.glass_press)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut RobinUiState| {
            let next = CodecConfig::Opus {
                bitrate_kbps: 192,
                frame_ms: 10,
                fec: true,
            };
            s.codec = next;
            s.push_action(RobinUiAction::SwitchCodec(next));
        })
        .child(
            text("Opus · 192k")
                .font(type_::BODY)
                .color(if !is_lossless {
                    p.text_primary
                } else {
                    p.text_secondary
                }),
        );

    let pcm_seg = el()
        .key("codec-pcm")
        .role("button")
        .label("Lossless PCM")
        .focusable(true)
        .grow(1.0)
        .py(9.0)
        .center()
        .radius(999.0)
        .fill(if is_lossless {
            p.glass_surface_elevated
        } else {
            Color::p3a(0.0, 0.0, 0.0, 0.0)
        })
        .border_gradient(
            if is_lossless { 1.0 } else { 0.0 },
            p.specular_top,
            p.specular_bottom,
        )
        .hover(p.glass_hover)
        .press(p.glass_press)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut RobinUiState| {
            let next = CodecConfig::Pcm16 { frame_ms: 5 };
            s.codec = next;
            s.push_action(RobinUiAction::SwitchCodec(next));
        })
        .child(
            text("Lossless PCM")
                .font(type_::BODY)
                .color(if is_lossless {
                    p.text_primary
                } else {
                    p.text_secondary
                }),
        );

    row()
        .key("codec-pill")
        .w_full()
        .padding(4.0)
        .gap(4.0)
        .radius(999.0)
        .fill(Color::p3a(0.0, 0.0, 0.0, 0.22))
        .child(opus_seg)
        .child(pcm_seg)
}

/// Frameless iOS pill selector for Jitter Buffer profile (no heavy borders).
fn buffer_selector_row(p: GlassPalette, current: BufferProfile) -> El {
    let mk_pill = |key: &'static str, label: &'static str, profile: BufferProfile| {
        let active = current == profile;
        el().key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .px(12.0)
            .py(6.0)
            .radius(999.0)
            .fill(if active {
                p.glass_surface_elevated
            } else {
                Color::p3a(0.0, 0.0, 0.0, 0.0)
            })
            .hover(p.glass_hover)
            .press(p.glass_press)
            .motion(motion::SNAPPY)
            .on_press(move |s: &mut RobinUiState| {
                s.buffer_profile = profile;
                s.push_action(RobinUiAction::SetBufferProfile(profile));
            })
            .child(text(label).font(type_::SECTION).color(if active {
                p.text_primary
            } else {
                p.text_secondary
            }))
    };

    row()
        .key("buffer-row")
        .w_full()
        .center_y()
        .justify_between()
        .px(4.0)
        .child(text("Buffer").font(type_::SECTION).color(p.text_secondary))
        .child(
            row()
                .key("buffer-pills")
                .gap(4.0)
                .child(mk_pill("buf-ultra", "20ms", BufferProfile::UltraLow))
                .child(mk_pill("buf-bal", "Balanced", BufferProfile::Balanced))
                .child(mk_pill("buf-stable", "Stable", BufferProfile::Stable)),
        )
}

/// Frameless floating audio visualizer directly on the hero Liquid Glass sheet.
fn floating_spectrum(p: GlassPalette, s: &RobinUiState) -> El {
    let active = matches!(s.status, StreamStatus::Streaming) && !s.muted;
    let mut bars = row()
        .key("spectrum-bars")
        .w_full()
        .h(38.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .justify_between();

    for (idx, level) in s.spectrum.iter().enumerate() {
        let bar_h = if active {
            (level.clamp(0.12, 1.0) * 32.0).max(6.0)
        } else {
            5.0
        };
        let color = if !active {
            Color::p3a(1.0, 1.0, 1.0, 0.20)
        } else if idx % 3 == 0 {
            p.accent_cyan
        } else if idx % 3 == 1 {
            p.accent_emerald
        } else {
            Color::p3a(0.62, 0.78, 1.0, 0.92)
        };
        bars = bars.child(
            el().key(format!("bar-{idx}"))
                .size(6.0, bar_h)
                .radius(999.0)
                .fill(color)
                .motion(motion::SNAPPY),
        );
    }
    bars
}

/// Clean frameless 3-column iOS typographic telemetry strip separated by hairline dividers.
fn telemetry_strip(p: GlassPalette, s: &RobinUiState) -> El {
    let metric = |key: &str, label: &str, val: String| {
        col()
            .key(key)
            .grow(1.0)
            .center()
            .gap(2.0)
            .child(text(val).font(type_::BODY).color(p.text_primary))
            .child(text(label).font(type_::SECTION).color(p.text_secondary))
    };

    let vdiv = |key: &str| {
        el().key(key)
            .size(1.0, 24.0)
            .fill(p.hairline)
            .a11y_hidden()
    };

    row()
        .key("telemetry-row")
        .w_full()
        .py(4.0)
        .center_y()
        .child(metric("rtt", "Latency", format!("{:.1} ms", s.rtt_ms)))
        .child(vdiv("t-sep-1"))
        .child(metric("jitter", "Jitter", format!("{:.1} ms", s.jitter_ms)))
        .child(vdiv("t-sep-2"))
        .child(metric("loss", "Loss", format!("{:.2}%", s.loss_percent)))
}

/// Flat iOS Settings-style toggle row (no inner border/card).
fn ios_toggle_row(
    p: GlassPalette,
    key: &str,
    label: &str,
    on: bool,
    on_toggle: fn(&mut RobinUiState),
) -> El {
    let knob = el()
        .key(format!("{key}-knob"))
        .size(22.0, 22.0)
        .radius(11.0)
        .fill(p.text_primary)
        .absolute(if on { 22.0 } else { 2.0 }, 2.0);

    let switch = el()
        .key(format!("{key}-switch"))
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(46.0, 26.0)
        .radius(999.0)
        .fill(if on {
            p.accent_emerald
        } else {
            Color::p3a(1.0, 1.0, 1.0, 0.18)
        })
        .motion(motion::SNAPPY)
        .on_press(on_toggle)
        .child(knob);

    row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(11.0)
        .center_y()
        .justify_between()
        .radius(24.0)
        .hover(p.glass_hover)
        .child(text(label).font(type_::BODY).color(p.text_primary))
        .child(switch)
}

/// Root Rune view function shared by both Windows Desktop and Android Mobile.
pub fn robin_view(s: &RobinUiState, _cx: &mut Cx<RobinUiState>) -> El {
    let p = GlassPalette::ios_liquid_dark();
    let is_streaming = matches!(s.status, StreamStatus::Streaming);
    let pad = match s.platform {
        UiPlatform::Desktop => 22.0,
        UiPlatform::Mobile => 16.0,
    };

    // Soft ambient liquid light blobs behind the glass sheets.
    let orb_top = el()
        .key("orb-top")
        .size(240.0, 240.0)
        .radius(120.0)
        .fill(p.orb_cyan)
        .blur(70.0)
        .absolute(-30.0, -50.0)
        .a11y_hidden();

    let orb_mid = el()
        .key("orb-mid")
        .size(210.0, 210.0)
        .radius(105.0)
        .fill(p.orb_teal)
        .blur(64.0)
        .absolute(210.0, 150.0)
        .a11y_hidden();

    let orb_bottom = el()
        .key("orb-bottom")
        .size(280.0, 280.0)
        .radius(140.0)
        .fill(p.orb_indigo)
        .blur(78.0)
        .absolute(30.0, 470.0)
        .a11y_hidden();

    // Header
    let header = row()
        .key("header")
        .w_full()
        .px(6.0)
        .center_y()
        .justify_between()
        .child(
            col()
                .key("brand")
                .gap(2.0)
                .child(text("Robin").font(type_::TITLE).color(p.text_primary))
                .child(
                    text(s.active_output_device.clone())
                        .font(type_::SECTION)
                        .color(p.text_secondary),
                ),
        )
        .child(status_pill(p, s.status));

    // Floating full-pill action buttons (Mute + Start/Stop)
    let mute_pill = el()
        .key("mute-btn")
        .role("button")
        .label(if s.muted { "Unmute" } else { "Mute" })
        .focusable(true)
        .px(20.0)
        .py(13.0)
        .center()
        .radius(999.0)
        .fill(if s.muted {
            Color::p3a(1.0, 0.36, 0.44, 0.28)
        } else {
            p.glass_surface_elevated
        })
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .hover(p.glass_hover)
        .press(p.glass_press)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut RobinUiState| {
            s.muted = !s.muted;
            let v = s.muted;
            s.push_action(RobinUiAction::ToggleMute(v));
        })
        .child(
            text(if s.muted { "Muted" } else { "Mute" })
                .font(type_::BODY)
                .color(if s.muted {
                    p.accent_rose
                } else {
                    p.text_primary
                }),
        );

    let primary_pill = el()
        .key("primary-cta")
        .role("button")
        .label(if is_streaming {
            "Stop Streaming"
        } else {
            "Start Streaming"
        })
        .focusable(true)
        .grow(1.0)
        .py(13.0)
        .center()
        .radius(999.0)
        .fill(if is_streaming {
            Color::p3a(0.95, 0.30, 0.36, 0.34)
        } else {
            Color::p3a(0.22, 0.82, 1.0, 0.30)
        })
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .hover(p.glass_hover)
        .press(p.glass_press)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut RobinUiState| {
            s.status = match s.status {
                StreamStatus::Streaming => StreamStatus::Idle,
                _ => StreamStatus::Streaming,
            };
            s.push_action(RobinUiAction::ToggleStream);
        })
        .child(
            text(if is_streaming {
                "Stop Streaming"
            } else {
                "Start Streaming"
            })
            .font(type_::BODY)
            .color(p.text_primary),
        );

    // Single airy Hero Liquid Glass sheet (no nested cards inside)
    let hero_sheet = liquid_sheet(
        p,
        "hero-card",
        18.0,
        col()
            .key("hero-inner")
            .w_full()
            .gap(14.0)
            .child(ios_codec_segmented(p, s.codec))
            .child(buffer_selector_row(p, s.buffer_profile))
            .child(floating_spectrum(p, s))
            .child(telemetry_strip(p, s))
            .child(
                row()
                    .key("cta-row")
                    .w_full()
                    .gap(10.0)
                    .child(mute_pill)
                    .child(primary_pill),
            ),
    );

    // iOS Grouped Section: Nearby Devices (flat rows, no card-in-card)
    let device_rows: Vec<El> = if s.devices.is_empty() {
        vec![
            row()
                .key("dev-empty")
                .w_full()
                .px(16.0)
                .py(14.0)
                .child(
                    text("Scanning local network via mDNS & UDP…")
                        .font(type_::SECTION)
                        .color(p.text_secondary),
                ),
        ]
    } else {
        s.devices
            .iter()
            .map(|dev| {
                let dev_id = dev.device_id;
                row()
                    .key(format!("dev-{dev_id}"))
                    .w_full()
                    .px(16.0)
                    .py(12.0)
                    .center_y()
                    .justify_between()
                    .radius(24.0)
                    .hover(p.glass_hover)
                    .press(p.glass_press)
                    .focusable(true)
                    .on_press(move |state: &mut RobinUiState| {
                        state.push_action(RobinUiAction::SelectDevice(dev_id));
                    })
                    .child(
                        col()
                            .key(format!("dev-info-{dev_id}"))
                            .gap(2.0)
                            .child(text(dev.name.clone()).font(type_::BODY).color(p.text_primary))
                            .child(
                                text(dev.address.clone())
                                    .font(type_::SECTION)
                                    .color(p.text_secondary),
                            ),
                    )
                    .child(
                        text(if dev.connected { "Connected" } else { "Connect" })
                            .font(type_::SECTION)
                            .color(if dev.connected {
                                p.accent_emerald
                            } else {
                                p.accent_cyan
                            }),
                    )
            })
            .collect()
    };

    let devices_section = ios_section(p, "devices-card", "NEARBY DEVICES", device_rows);

    // iOS Grouped Section: Continuity (flat toggle rows)
    let mut continuity_rows = vec![
        ios_toggle_row(
            p,
            "auto-reconnect",
            "Auto Reconnect",
            s.auto_reconnect,
            |s| {
                s.auto_reconnect = !s.auto_reconnect;
                let v = s.auto_reconnect;
                s.push_action(RobinUiAction::ToggleAutoReconnect(v));
            },
        ),
        ios_toggle_row(
            p,
            "auto-resume",
            "Resume on Restart",
            s.auto_resume,
            |s| {
                s.auto_resume = !s.auto_resume;
                let v = s.auto_resume;
                s.push_action(RobinUiAction::ToggleAutoResume(v));
            },
        ),
    ];

    if s.platform == UiPlatform::Desktop {
        continuity_rows.push(ios_toggle_row(
            p,
            "launch-startup",
            "Launch on Startup",
            s.launch_on_startup,
            |s| {
                s.launch_on_startup = !s.launch_on_startup;
                let v = s.launch_on_startup;
                s.push_action(RobinUiAction::ToggleLaunchOnStartup(v));
            },
        ));
    }

    let continuity_section = ios_section(p, "recovery-card", "CONTINUITY", continuity_rows);

    let foreground = col()
        .key("foreground")
        .w_full()
        .h_full()
        .padding(pad)
        .gap(18.0)
        .child(header)
        .child(hero_sheet)
        .child(devices_section)
        .child(continuity_section);

    el().key("robin-root")
        .w_full()
        .h_full()
        .fill(p.canvas_bg)
        .child(orb_top)
        .child(orb_mid)
        .child(orb_bottom)
        .child(foreground)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn liquid_glass_controls_emit_expected_actions() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(RobinUiState::default(), robin_view, (420.0, 780.0), env);
        rt.frame(0.0);

        let (x, y) = rt.find("codec-pcm").expect("PCM pill button should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.codec.is_lossless());

        let (x, y) = rt.find("buf-ultra").expect("Ultra buffer pill should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.buffer_profile, BufferProfile::UltraLow);

        let (x, y) = rt.find("mute-btn").expect("Mute button should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.muted);

        let actions = rt.state.drain_actions();
        assert_eq!(
            actions,
            vec![
                RobinUiAction::SwitchCodec(CodecConfig::Pcm16 { frame_ms: 5 }),
                RobinUiAction::SetBufferProfile(BufferProfile::UltraLow),
                RobinUiAction::ToggleMute(true),
            ]
        );
    }
}
