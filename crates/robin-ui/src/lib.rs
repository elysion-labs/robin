//! Standalone Liquid Glass UI crate for Robin, powered by Rune (`anomalyco/rune`).
//! Uses Rune's native GPU `backdrop_blur`, `border_gradient`, Gaussian-blurred ambient
//! liquid orbs, and analytic springs — completely decoupled from network/audio I/O.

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
    ToggleMute(bool),
}

/// Complete reactive state rendered by `robin_view`.
#[derive(Debug, Clone)]
pub struct RobinUiState {
    pub platform: UiPlatform,
    pub local_device_name: String,
    pub status: StreamStatus,
    pub codec: CodecConfig,
    pub buffer_profile: BufferProfile,
    pub muted: bool,
    pub auto_reconnect: bool,
    pub auto_resume: bool,
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_percent: f32,
    /// Normalized 0.0..=1.0 audio level driving the Liquid Glass meter.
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
            status: StreamStatus::Idle,
            codec: CodecConfig::default(),
            buffer_profile: BufferProfile::Balanced,
            muted: false,
            auto_reconnect: true,
            auto_resume: true,
            rtt_ms: 0.0,
            jitter_ms: 0.0,
            loss_percent: 0.0,
            audio_level: 0.0,
            spectrum: [0.12; 12],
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
            0.55, 0.72, 0.90, 1.0, 0.94, 0.85, 0.78, 0.88, 0.95, 0.80, 0.65, 0.48,
        ];
        for (slot, w) in self.spectrum.iter_mut().zip(WEIGHTS) {
            *slot = (clamped * w).clamp(0.10, 1.0);
        }
    }
}

/// Liquid Glass color palette and specular refraction border tokens (Display-P3).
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
    pub fn dark_liquid() -> Self {
        Self {
            canvas_bg: Color::p3a(0.035, 0.055, 0.105, 1.0),
            orb_cyan: Color::p3a(0.10, 0.76, 1.0, 0.34),
            orb_indigo: Color::p3a(0.46, 0.30, 1.0, 0.30),
            orb_teal: Color::p3a(0.12, 0.88, 0.72, 0.22),
            glass_surface: Color::p3a(1.0, 1.0, 1.0, 0.075),
            glass_surface_elevated: Color::p3a(1.0, 1.0, 1.0, 0.145),
            specular_top: Color::p3a(1.0, 1.0, 1.0, 0.34),
            specular_bottom: Color::p3a(1.0, 1.0, 1.0, 0.07),
            glass_hover: Color::p3a(1.0, 1.0, 1.0, 0.16),
            glass_press: Color::p3a(1.0, 1.0, 1.0, 0.24),
            accent_cyan: Color::p3a(0.22, 0.82, 1.0, 1.0),
            accent_emerald: Color::p3a(0.20, 0.92, 0.66, 1.0),
            accent_amber: Color::p3a(1.0, 0.76, 0.28, 1.0),
            accent_rose: Color::p3a(1.0, 0.36, 0.44, 1.0),
            text_primary: Color::p3a(0.97, 0.99, 1.0, 0.96),
            text_secondary: Color::p3a(0.76, 0.84, 0.94, 0.74),
            shadow_deep: Color::p3a(0.0, 0.02, 0.06, 0.48),
            shadow_soft: Color::p3a(0.0, 0.03, 0.09, 0.26),
        }
    }
}

/// Reusable Liquid Glass container card with GPU backdrop frost blur and specular top refraction.
fn glass_card(p: GlassPalette, key: &str, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .padding(16.0)
        .radius(22.0)
        .fill(p.glass_surface)
        .backdrop_blur(24.0)
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .shadow(2.0, 8.0, p.shadow_soft)
        .shadow(14.0, 36.0, p.shadow_deep)
        .child(content)
}

fn status_badge(p: GlassPalette, status: StreamStatus) -> El {
    let (label, dot_color) = match status {
        StreamStatus::Idle => ("Ready", p.text_secondary),
        StreamStatus::Discovering => ("Listening", p.accent_cyan),
        StreamStatus::Connecting => ("Connecting…", p.accent_amber),
        StreamStatus::Streaming => ("Live", p.accent_emerald),
        StreamStatus::Reconnecting { .. } => ("Reconnecting…", p.accent_amber),
    };

    row()
        .key("status-badge")
        .px(12.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(999.0)
        .fill(p.glass_surface_elevated)
        .backdrop_blur(16.0)
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .child(
            el().key("status-dot")
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(dot_color),
        )
        .child(text(label).font(type_::SECTION).color(p.text_primary))
}

fn codec_segmented_pill(p: GlassPalette, current: CodecConfig) -> El {
    let is_lossless = current.is_lossless();

    let opus_btn = el()
        .key("codec-opus")
        .role("button")
        .label("Opus Low Latency")
        .focusable(true)
        .px(13.0)
        .py(7.0)
        .radius(13.0)
        .fill(if !is_lossless {
            p.glass_surface_elevated
        } else {
            Color::p3a(0.0, 0.0, 0.0, 0.0)
        })
        .border_gradient(
            1.0,
            if !is_lossless {
                p.specular_top
            } else {
                Color::p3a(0.0, 0.0, 0.0, 0.0)
            },
            if !is_lossless {
                p.specular_bottom
            } else {
                Color::p3a(0.0, 0.0, 0.0, 0.0)
            },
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

    let pcm_btn = el()
        .key("codec-pcm")
        .role("button")
        .label("Lossless PCM")
        .focusable(true)
        .px(13.0)
        .py(7.0)
        .radius(13.0)
        .fill(if is_lossless {
            p.glass_surface_elevated
        } else {
            Color::p3a(0.0, 0.0, 0.0, 0.0)
        })
        .border_gradient(
            1.0,
            if is_lossless {
                p.specular_top
            } else {
                Color::p3a(0.0, 0.0, 0.0, 0.0)
            },
            if is_lossless {
                p.specular_bottom
            } else {
                Color::p3a(0.0, 0.0, 0.0, 0.0)
            },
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
        .padding(4.0)
        .gap(5.0)
        .radius(17.0)
        .fill(Color::p3a(0.0, 0.0, 0.0, 0.24))
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .child(opus_btn)
        .child(pcm_btn)
}

fn buffer_profile_row(p: GlassPalette, current: BufferProfile) -> El {
    let mk_btn = |key: &'static str, label: &'static str, profile: BufferProfile| {
        let active = current == profile;
        el().key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .px(10.0)
            .py(6.0)
            .radius(12.0)
            .fill(if active {
                p.glass_surface_elevated
            } else {
                Color::p3a(1.0, 1.0, 1.0, 0.03)
            })
            .border_gradient(
                1.0,
                if active {
                    p.specular_top
                } else {
                    Color::p3a(1.0, 1.0, 1.0, 0.08)
                },
                p.specular_bottom,
            )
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
        .child(text("Jitter Buffer").font(type_::SECTION).color(p.text_secondary))
        .child(
            row()
                .key("buffer-pills")
                .gap(6.0)
                .child(mk_btn("buf-ultra", "Ultra 20ms", BufferProfile::UltraLow))
                .child(mk_btn("buf-bal", "Balanced", BufferProfile::Balanced))
                .child(mk_btn("buf-stable", "Stable", BufferProfile::Stable)),
        )
}

fn spectrum_visualizer(p: GlassPalette, s: &RobinUiState) -> El {
    let active = matches!(s.status, StreamStatus::Streaming) && !s.muted;
    let mut bars = row()
        .key("spectrum-bars")
        .w_full()
        .h(46.0)
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .radius(14.0)
        .fill(Color::p3a(0.0, 0.0, 0.0, 0.22))
        .border_gradient(1.0, Color::p3a(1.0, 1.0, 1.0, 0.14), p.specular_bottom);

    for (idx, level) in s.spectrum.iter().enumerate() {
        let bar_h = if active {
            (level.clamp(0.10, 1.0) * 30.0).max(6.0)
        } else {
            4.0
        };
        let color = if !active {
            Color::p3a(1.0, 1.0, 1.0, 0.18)
        } else if idx % 3 == 0 {
            p.accent_cyan
        } else if idx % 3 == 1 {
            p.accent_emerald
        } else {
            Color::p3a(0.56, 0.74, 1.0, 0.92)
        };
        bars = bars.child(
            el().key(format!("bar-{idx}"))
                .size(8.0, bar_h)
                .radius(4.0)
                .fill(color)
                .motion(motion::SNAPPY),
        );
    }
    bars
}

fn glass_toggle(
    p: GlassPalette,
    key: &str,
    label: &str,
    on: bool,
    on_toggle: fn(&mut RobinUiState),
) -> El {
    let knob = el()
        .key(format!("{key}-knob"))
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(p.text_primary)
        .absolute(if on { 18.0 } else { 2.0 }, 2.0);

    let switch = el()
        .key(format!("{key}-switch"))
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(38.0, 22.0)
        .radius(11.0)
        .fill(if on {
            p.accent_cyan
        } else {
            p.glass_surface_elevated
        })
        .border_gradient(1.0, p.specular_top, p.specular_bottom)
        .motion(motion::SNAPPY)
        .on_press(on_toggle)
        .child(knob);

    row()
        .key(key)
        .w_full()
        .py(5.0)
        .center_y()
        .justify_between()
        .child(text(label).font(type_::BODY).color(p.text_primary))
        .child(switch)
}

fn telemetry_chip(p: GlassPalette, key: &str, label: &str, value: String) -> El {
    col()
        .key(key)
        .grow(1.0)
        .px(12.0)
        .py(8.0)
        .gap(2.0)
        .radius(14.0)
        .fill(Color::p3a(1.0, 1.0, 1.0, 0.055))
        .border_gradient(1.0, Color::p3a(1.0, 1.0, 1.0, 0.18), p.specular_bottom)
        .child(text(label).font(type_::SECTION).color(p.text_secondary))
        .child(text(value).font(type_::BODY).color(p.text_primary))
}

/// Root Rune view function shared by both Windows Desktop and Android Mobile.
pub fn robin_view(s: &RobinUiState, _cx: &mut Cx<RobinUiState>) -> El {
    let p = GlassPalette::dark_liquid();
    let is_streaming = matches!(s.status, StreamStatus::Streaming);
    let pad = match s.platform {
        UiPlatform::Desktop => 22.0,
        UiPlatform::Mobile => 16.0,
    };

    // Multi-layer Gaussian-blurred ambient liquid orbs refracting through the frosted cards.
    let orb_top = el()
        .key("orb-top")
        .size(220.0, 220.0)
        .radius(110.0)
        .fill(p.orb_cyan)
        .blur(64.0)
        .absolute(-30.0, -40.0)
        .a11y_hidden();

    let orb_mid = el()
        .key("orb-mid")
        .size(190.0, 190.0)
        .radius(95.0)
        .fill(p.orb_teal)
        .blur(58.0)
        .absolute(220.0, 160.0)
        .a11y_hidden();

    let orb_bottom = el()
        .key("orb-bottom")
        .size(260.0, 260.0)
        .radius(130.0)
        .fill(p.orb_indigo)
        .blur(72.0)
        .absolute(40.0, 440.0)
        .a11y_hidden();

    // Header
    let header = row()
        .key("header")
        .w_full()
        .center_y()
        .justify_between()
        .child(
            col()
                .key("brand")
                .gap(2.0)
                .child(text("Robin").font(type_::TITLE).color(p.text_primary))
                .child(
                    text(s.local_device_name.clone())
                        .font(type_::SECTION)
                        .color(p.text_secondary),
                ),
        )
        .child(status_badge(p, s.status));

    // Action row: Mute pill + Primary Start/Stop CTA
    let mute_btn = el()
        .key("mute-btn")
        .role("button")
        .label(if s.muted { "Unmute" } else { "Mute" })
        .focusable(true)
        .px(16.0)
        .py(12.0)
        .center()
        .radius(16.0)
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

    let primary_cta = el()
        .key("primary-cta")
        .role("button")
        .label(if is_streaming {
            "Stop Streaming"
        } else {
            "Start Streaming"
        })
        .focusable(true)
        .grow(1.0)
        .py(12.0)
        .center()
        .radius(16.0)
        .fill(if is_streaming {
            Color::p3a(0.95, 0.30, 0.36, 0.32)
        } else {
            Color::p3a(0.22, 0.82, 1.0, 0.28)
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

    let hero_card = glass_card(
        p,
        "hero-card",
        col()
            .key("hero-inner")
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .key("hero-top")
                    .w_full()
                    .center_y()
                    .justify_between()
                    .child(text("Audio Mode").font(type_::SECTION).color(p.text_secondary))
                    .child(codec_segmented_pill(p, s.codec)),
            )
            .child(buffer_profile_row(p, s.buffer_profile))
            .child(spectrum_visualizer(p, s))
            .child(
                row()
                    .key("telemetry-row")
                    .w_full()
                    .gap(8.0)
                    .child(telemetry_chip(
                        p,
                        "rtt",
                        "Latency",
                        format!("{:.1} ms", s.rtt_ms),
                    ))
                    .child(telemetry_chip(
                        p,
                        "jitter",
                        "Jitter",
                        format!("{:.1} ms", s.jitter_ms),
                    ))
                    .child(telemetry_chip(
                        p,
                        "loss",
                        "Loss",
                        format!("{:.2}%", s.loss_percent),
                    )),
            )
            .child(
                row()
                    .key("cta-row")
                    .w_full()
                    .gap(10.0)
                    .child(mute_btn)
                    .child(primary_cta),
            ),
    );

    // Reliability & Recovery Glass Card
    let recovery_card = glass_card(
        p,
        "recovery-card",
        col()
            .key("recovery-inner")
            .w_full()
            .gap(4.0)
            .child(
                text("Continuity")
                    .font(type_::SECTION)
                    .color(p.text_secondary),
            )
            .child(glass_toggle(
                p,
                "auto-reconnect",
                "Auto Reconnect",
                s.auto_reconnect,
                |s| {
                    s.auto_reconnect = !s.auto_reconnect;
                    let v = s.auto_reconnect;
                    s.push_action(RobinUiAction::ToggleAutoReconnect(v));
                },
            ))
            .child(glass_toggle(
                p,
                "auto-resume",
                "Resume on Restart",
                s.auto_resume,
                |s| {
                    s.auto_resume = !s.auto_resume;
                    let v = s.auto_resume;
                    s.push_action(RobinUiAction::ToggleAutoResume(v));
                },
            )),
    );

    // Discovered Devices Glass Card
    let mut devices_col = col()
        .key("devices-inner")
        .w_full()
        .gap(8.0)
        .child(
            text("Nearby Devices")
                .font(type_::SECTION)
                .color(p.text_secondary),
        );

    if s.devices.is_empty() {
        devices_col = devices_col.child(
            text("Scanning local network via mDNS & UDP…")
                .font(type_::SECTION)
                .color(p.text_secondary),
        );
    } else {
        for dev in &s.devices {
            let dev_id = dev.device_id;
            let row_el = row()
                .key(format!("dev-{dev_id}"))
                .w_full()
                .px(12.0)
                .py(10.0)
                .center_y()
                .justify_between()
                .radius(14.0)
                .fill(if dev.connected {
                    p.glass_surface_elevated
                } else {
                    Color::p3a(1.0, 1.0, 1.0, 0.04)
                })
                .border_gradient(1.0, p.specular_top, p.specular_bottom)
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
                );
            devices_col = devices_col.child(row_el);
        }
    }

    let devices_card = glass_card(p, "devices-card", devices_col);

    let foreground = col()
        .key("foreground")
        .w_full()
        .h_full()
        .padding(pad)
        .gap(14.0)
        .child(header)
        .child(hero_card)
        .child(devices_card)
        .child(recovery_card);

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
        let mut rt = Runtime::new(RobinUiState::default(), robin_view, (420.0, 740.0), env);
        rt.frame(0.0);

        // 1. Switch codec to Lossless PCM
        let (x, y) = rt.find("codec-pcm").expect("PCM pill button should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.codec.is_lossless());

        // 2. Switch buffer profile to UltraLow
        let (x, y) = rt.find("buf-ultra").expect("Ultra buffer pill should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.buffer_profile, BufferProfile::UltraLow);

        // 3. Toggle mute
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
