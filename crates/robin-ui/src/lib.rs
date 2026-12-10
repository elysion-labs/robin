//! Standalone Robin UI crate powered by Rune (`anomalyco/rune`).
//! Unified design across Windows Desktop and Android Mobile:
//! - Pure OLED black canvas (`#000000`) + `28pt` super-rounded matte cards (`#131418`)
//! - Floating bottom **Liquid Glass** tab dock (`backdrop_blur(32)` + crisp specular rim)
//!   that visibly refracts content underneath
//! - 120Hz analytic spring animations for press squash/pop (`press_scale` + `PLAYFUL`),
//!   hover lift, active pill transitions, and toggle switches.

#![forbid(unsafe_code)]

use robin_protocol::{BufferProfile, CodecConfig};
use rune::tok::{motion, type_};
use rune::{Color, Cx, El, col, el, row, text};
use uuid::Uuid;

/// Platform layout hint (both Windows and Android share the exact same Liquid Glass tab architecture).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPlatform {
    #[default]
    Desktop,
    Mobile,
}

/// Four primary bottom tabs shared across desktop and mobile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RobinTab {
    #[default]
    Dashboard,
    Devices,
    Audio,
    Settings,
}

impl RobinTab {
    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "仪表盘",
            Self::Devices => "设备",
            Self::Audio => "音频",
            Self::Settings => "设置",
        }
    }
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
    pub active_tab: RobinTab,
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
    pub uptime_label: String,
    /// Normalized 0.0..=1.0 audio level driving the visualizer.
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
            active_tab: RobinTab::Dashboard,
            local_device_name: "Robin Studio".into(),
            active_output_device: "System Loopback".into(),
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
            uptime_label: "00:00:00".into(),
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

    fn bitrate_display(&self) -> String {
        match self.codec {
            CodecConfig::Opus { bitrate_kbps, .. } => format!("{bitrate_kbps} kbps"),
            CodecConfig::Pcm16 { .. } => "1.54 Mbps".into(),
            CodecConfig::Pcm24 { .. } => "2.30 Mbps".into(),
        }
    }
}

/// OLED Black + Super-Rounded Matte Cards + True Liquid Glass Floating Dock palette.
#[derive(Clone, Copy)]
struct Palette {
    oled_black: Color,
    card_bg: Color,
    sub_surface: Color,
    sub_surface_hover: Color,
    pill_bg: Color,
    glass_dock_fill: Color,
    glass_btn_fill: Color,
    glass_active_tab: Color,
    glass_rim_top: Color,
    glass_rim_bottom: Color,
    hairline: Color,
    accent_blue: Color,
    accent_blue_glow: Color,
    accent_green: Color,
    accent_green_bg: Color,
    accent_amber: Color,
    accent_rose: Color,
    text_primary: Color,
    text_secondary: Color,
    shadow_dock: Color,
}

impl Palette {
    fn dark() -> Self {
        Self {
            oled_black: Color::p3a(0.0, 0.0, 0.0, 1.0),
            card_bg: Color::p3a(0.085, 0.090, 0.105, 1.0),
            sub_surface: Color::p3a(0.125, 0.132, 0.152, 1.0),
            sub_surface_hover: Color::p3a(0.165, 0.175, 0.200, 1.0),
            pill_bg: Color::p3a(0.155, 0.162, 0.185, 1.0),
            glass_dock_fill: Color::p3a(0.10, 0.115, 0.15, 0.64),
            glass_btn_fill: Color::p3a(0.14, 0.155, 0.19, 0.60),
            glass_active_tab: Color::p3a(0.08, 0.23, 0.48, 0.68),
            glass_rim_top: Color::p3a(1.0, 1.0, 1.0, 0.42),
            glass_rim_bottom: Color::p3a(1.0, 1.0, 1.0, 0.11),
            hairline: Color::p3a(1.0, 1.0, 1.0, 0.08),
            accent_blue: Color::p3a(0.18, 0.50, 0.98, 1.0),
            accent_blue_glow: Color::p3a(0.14, 0.42, 0.96, 0.24),
            accent_green: Color::p3a(0.32, 0.88, 0.54, 1.0),
            accent_green_bg: Color::p3a(0.14, 0.36, 0.20, 0.62),
            accent_amber: Color::p3a(1.0, 0.76, 0.28, 1.0),
            accent_rose: Color::p3a(1.0, 0.36, 0.44, 1.0),
            text_primary: Color::p3a(0.97, 0.98, 1.0, 0.97),
            text_secondary: Color::p3a(0.64, 0.68, 0.76, 0.88),
            shadow_dock: Color::p3a(0.0, 0.0, 0.0, 0.65),
        }
    }
}

/// Super-rounded `28pt` matte surface card (`#131418`).
fn surface_card(p: Palette, key: &str, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .padding(18.0)
        .radius(28.0)
        .fill(p.card_bg)
        .border(1.0, Color::p3a(1.0, 1.0, 1.0, 0.055))
        .motion(motion::SMOOTH)
        .child(content)
}

/// Tactile interactive wrapper with elastic hover lift + press squash & bouncy pop-back.
fn interactive(el: El) -> El {
    el.focusable(true)
        .hover_scale(1.025)
        .press_scale(0.93)
        .press_brightness(1.10)
        .press_motion(motion::SNAPPY, motion::PLAYFUL)
        .motion(motion::SNAPPY)
}

fn header_bar(p: Palette, s: &RobinUiState) -> El {
    let mute_circle = interactive(
        el().key("mute-btn")
            .role("button")
            .label(if s.muted { "取消静音" } else { "静音" })
            .size(42.0, 42.0)
            .center()
            .radius(999.0)
            .fill(if s.muted {
                Color::p3a(0.95, 0.28, 0.36, 0.34)
            } else {
                p.glass_btn_fill
            })
            .backdrop_blur(22.0)
            .border_gradient(1.0, p.glass_rim_top, p.glass_rim_bottom)
            .on_press(|state: &mut RobinUiState| {
                state.muted = !state.muted;
                let v = state.muted;
                state.push_action(RobinUiAction::ToggleMute(v));
            })
            .child(
                text(if s.muted { "静" } else { "音" })
                    .font(type_::SECTION)
                    .color(if s.muted {
                        p.accent_rose
                    } else {
                        p.text_primary
                    }),
            ),
    );

    row()
        .key("top-header")
        .w_full()
        .px(6.0)
        .py(4.0)
        .center_y()
        .justify_between()
        .child(
            text(s.active_tab.title())
                .font(type_::TITLE)
                .color(p.text_primary),
        )
        .child(mute_circle)
}

/// Dashboard Tab (`仪表盘`)
fn dashboard_tab(p: Palette, s: &RobinUiState) -> El {
    let is_live = matches!(s.status, StreamStatus::Streaming);
    let (status_text, dot_color, badge_bg) = match s.status {
        StreamStatus::Streaming => ("运行中", p.accent_green, p.accent_green_bg),
        StreamStatus::Discovering => ("监听中", p.accent_blue, Color::p3a(0.10, 0.24, 0.48, 0.55)),
        StreamStatus::Connecting | StreamStatus::Reconnecting { .. } => {
            ("重连中", p.accent_amber, Color::p3a(0.42, 0.30, 0.08, 0.55))
        }
        StreamStatus::Idle => ("已暂停", p.text_secondary, p.pill_bg),
    };

    let primary_host = s
        .devices
        .iter()
        .find(|d| d.connected)
        .map(|d| d.address.clone())
        .unwrap_or_else(|| s.local_device_name.clone());

    let peer_label = s
        .devices
        .iter()
        .find(|d| d.connected)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "等待连接".into());

    // Soft blue aura behind the right-side primary play/pause button
    let right_aura = el()
        .key("hero-blue-aura")
        .size(180.0, 180.0)
        .radius(90.0)
        .fill(p.accent_blue_glow)
        .blur(46.0)
        .absolute(215.0, -10.0)
        .a11y_hidden();

    let status_badge = row()
        .key("status-pill")
        .px(10.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
        .radius(999.0)
        .fill(badge_bg)
        .child(
            el().key("status-dot")
                .size(7.0, 7.0)
                .radius(4.0)
                .fill(dot_color),
        )
        .child(text(status_text).font(type_::SECTION).color(dot_color));

    let tag = |key: &str, label: &str| {
        el().key(key)
            .px(10.0)
            .py(4.0)
            .radius(999.0)
            .fill(p.pill_bg)
            .child(text(label).font(type_::SECTION).color(p.text_secondary))
    };

    // Expressive vibrant blue Play/Pause button with elastic press-and-pop spring
    let play_btn = interactive(
        el().key("primary-cta")
            .role("button")
            .label(if is_live { "暂停串流" } else { "开始串流" })
            .size(66.0, 66.0)
            .center()
            .radius(24.0)
            .fill(p.accent_blue)
            .border_gradient(
                1.0,
                Color::p3a(0.60, 0.82, 1.0, 0.55),
                Color::p3a(0.10, 0.32, 0.80, 0.20),
            )
            .shadow(6.0, 22.0, Color::p3a(0.14, 0.44, 0.98, 0.45))
            .on_press(|state: &mut RobinUiState| {
                state.status = match state.status {
                    StreamStatus::Streaming => StreamStatus::Idle,
                    _ => StreamStatus::Streaming,
                };
                state.push_action(RobinUiAction::ToggleStream);
            })
            .child(
                text(if is_live { "II" } else { "▶" })
                    .font(type_::TITLE)
                    .color(p.text_primary),
            ),
    );

    let hero_content = col()
        .key("hero-content")
        .w_full()
        .gap(14.0)
        .child(
            row()
                .key("hero-row-top")
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    col()
                        .key("hero-left")
                        .gap(10.0)
                        .child(
                            row()
                                .key("status-row")
                                .gap(10.0)
                                .center_y()
                                .child(text("状态").font(type_::BODY).color(p.text_primary))
                                .child(status_badge),
                        )
                        .child(text(primary_host).font(type_::TITLE).color(p.text_primary))
                        .child(
                            row()
                                .key("tag-row")
                                .gap(8.0)
                                .child(tag("tag-codec", s.codec.label()))
                                .child(tag("tag-rate", "48kHz 立体声")),
                        ),
                )
                .child(play_btn),
        )
        .child(
            row()
                .key("hero-meta")
                .w_full()
                .gap(28.0)
                .child(
                    col()
                        .key("meta-uptime")
                        .gap(2.0)
                        .child(text("运行时长").font(type_::SECTION).color(p.text_secondary))
                        .child(
                            text(s.uptime_label.clone())
                                .font(type_::BODY)
                                .color(p.text_primary),
                        ),
                )
                .child(
                    col()
                        .key("meta-peer")
                        .gap(2.0)
                        .child(text("已连接设备").font(type_::SECTION).color(p.text_secondary))
                        .child(text(peer_label).font(type_::BODY).color(p.text_primary)),
                ),
        );

    let hero_card = el()
        .key("hero-card")
        .w_full()
        .radius(28.0)
        .clip_rounded(28.0)
        .fill(p.card_bg)
        .border(1.0, Color::p3a(1.0, 1.0, 1.0, 0.06))
        .child(right_aura)
        .child(col().key("hero-pad").w_full().padding(18.0).child(hero_content));

    // Card 2: 实时链路速率与延迟 (2-column dark metric tiles, matching reference screenshot)
    let metric_tile = |key: &str, title: &str, big_val: String, sub_val: String, accent: Color| {
        col()
            .key(key)
            .grow(1.0)
            .padding(14.0)
            .gap(6.0)
            .radius(20.0)
            .fill(p.sub_surface)
            .child(text(title).font(type_::SECTION).color(accent))
            .child(text(big_val).font(type_::TITLE).color(p.text_primary))
            .child(text(sub_val).font(type_::SECTION).color(p.text_secondary))
    };

    let speed_card = surface_card(
        p,
        "speed-card",
        col()
            .key("speed-inner")
            .w_full()
            .gap(12.0)
            .child(text("串流质量").font(type_::BODY).color(p.text_primary))
            .child(
                row()
                    .key("speed-grid")
                    .w_full()
                    .gap(10.0)
                    .child(metric_tile(
                        "tile-rtt",
                        "↑ 端到端延迟",
                        format!("{:.1} ms", s.rtt_ms),
                        format!("抖动 {:.1} ms", s.jitter_ms),
                        p.accent_green,
                    ))
                    .child(metric_tile(
                        "tile-rate",
                        "↓ 实时码率",
                        s.bitrate_display(),
                        format!("丢包 {:.2}%", s.loss_percent),
                        p.accent_blue,
                    )),
            ),
    );

    // Card 3: 编码模式 (3-way expressive blue pill selector, matching reference screenshot's 规则/全局/直连)
    let codec_btn = |key: &'static str, label: &'static str, active: bool, target: CodecConfig| {
        interactive(
            el().key(key)
                .role("button")
                .label(label)
                .grow(1.0)
                .py(14.0)
                .center()
                .radius(999.0)
                .fill(if active { p.accent_blue } else { p.sub_surface })
                .hover_fill(if active {
                    p.accent_blue
                } else {
                    p.sub_surface_hover
                })
                .on_press(move |state: &mut RobinUiState| {
                    state.codec = target;
                    state.push_action(RobinUiAction::SwitchCodec(target));
                })
                .child(text(label).font(type_::BODY).color(if active {
                    p.text_primary
                } else {
                    p.text_secondary
                })),
        )
    };

    let codec_card = surface_card(
        p,
        "codec-card",
        col()
            .key("codec-inner")
            .w_full()
            .gap(12.0)
            .child(text("音频模式").font(type_::BODY).color(p.text_primary))
            .child(
                row()
                    .key("codec-row")
                    .w_full()
                    .gap(8.0)
                    .child(codec_btn(
                        "codec-opus",
                        "Opus",
                        matches!(s.codec, CodecConfig::Opus { .. }),
                        CodecConfig::Opus {
                            bitrate_kbps: 192,
                            frame_ms: 10,
                            fec: true,
                        },
                    ))
                    .child(codec_btn(
                        "codec-pcm",
                        "PCM 16",
                        matches!(s.codec, CodecConfig::Pcm16 { .. }),
                        CodecConfig::Pcm16 { frame_ms: 5 },
                    ))
                    .child(codec_btn(
                        "codec-pcm24",
                        "PCM 24",
                        matches!(s.codec, CodecConfig::Pcm24 { .. }),
                        CodecConfig::Pcm24 { frame_ms: 5 },
                    )),
            ),
    );

    // Card 4: Overview summary card that sits right behind the floating Liquid Glass dock
    let overview_card = surface_card(
        p,
        "overview-card",
        col()
            .key("overview-inner")
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .key("ov-head")
                    .w_full()
                    .center_y()
                    .justify_between()
                    .child(text("传输概况").font(type_::BODY).color(p.text_primary))
                    .child(
                        text(s.active_output_device.clone())
                            .font(type_::SECTION)
                            .color(p.text_secondary),
                    ),
            )
            .child(
                row()
                    .key("ov-nums")
                    .w_full()
                    .justify_between()
                    .child(
                        col()
                            .key("ov-buf")
                            .gap(2.0)
                            .child(
                                text(format!("{} ms", s.buffer_profile.target_ms()))
                                    .font(type_::TITLE)
                                    .color(p.text_primary),
                            )
                            .child(text("目标缓冲").font(type_::SECTION).color(p.text_secondary)),
                    )
                    .child(
                        col()
                            .key("ov-dev")
                            .gap(2.0)
                            .child(
                                text(format!("{}", s.devices.len()))
                                    .font(type_::TITLE)
                                    .color(p.text_primary),
                            )
                            .child(text("局域网设备").font(type_::SECTION).color(p.text_secondary)),
                    )
                    .child(
                        col()
                            .key("ov-proto")
                            .gap(2.0)
                            .child(text("UDP").font(type_::TITLE).color(p.text_primary))
                            .child(text("自定义帧").font(type_::SECTION).color(p.text_secondary)),
                    ),
            ),
    );

    col()
        .key("tab-dashboard")
        .w_full()
        .gap(14.0)
        .child(hero_card)
        .child(speed_card)
        .child(codec_card)
        .child(overview_card)
}

/// Devices Tab (`设备`)
fn devices_tab(p: Palette, s: &RobinUiState) -> El {
    let mut rows = col().key("dev-list").w_full().gap(10.0);
    if s.devices.is_empty() {
        rows = rows.child(
            text("正在通过 mDNS 与局域网 UDP 广播扫描设备…")
                .font(type_::SECTION)
                .color(p.text_secondary),
        );
    } else {
        for dev in &s.devices {
            let dev_id = dev.device_id;
            let connected = dev.connected;
            rows = rows.child(interactive(
                row()
                    .key(format!("dev-{dev_id}"))
                    .w_full()
                    .padding(14.0)
                    .center_y()
                    .justify_between()
                    .radius(20.0)
                    .fill(p.sub_surface)
                    .hover_fill(p.sub_surface_hover)
                    .on_press(move |state: &mut RobinUiState| {
                        state.push_action(RobinUiAction::SelectDevice(dev_id));
                    })
                    .child(
                        col()
                            .key(format!("dev-meta-{dev_id}"))
                            .gap(2.0)
                            .child(text(dev.name.clone()).font(type_::BODY).color(p.text_primary))
                            .child(
                                text(dev.address.clone())
                                    .font(type_::SECTION)
                                    .color(p.text_secondary),
                            ),
                    )
                    .child(
                        el().key(format!("dev-pill-{dev_id}"))
                            .px(12.0)
                            .py(6.0)
                            .radius(999.0)
                            .fill(if connected {
                                p.accent_green_bg
                            } else {
                                p.accent_blue
                            })
                            .child(
                                text(if connected { "已连接" } else { "连接" })
                                    .font(type_::SECTION)
                                    .color(if connected {
                                        p.accent_green
                                    } else {
                                        p.text_primary
                                    }),
                            ),
                    ),
            ));
        }
    }

    surface_card(
        p,
        "devices-panel",
        col()
            .key("devices-panel-inner")
            .w_full()
            .gap(12.0)
            .child(text("局域网发现").font(type_::BODY).color(p.text_primary))
            .child(rows),
    )
}

/// Audio Tab (`音频`)
fn audio_tab(p: Palette, s: &RobinUiState) -> El {
    let active = matches!(s.status, StreamStatus::Streaming) && !s.muted;
    let mut bars = row()
        .key("spectrum-bars")
        .w_full()
        .h(56.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .radius(20.0)
        .fill(p.sub_surface);

    for (idx, level) in s.spectrum.iter().enumerate() {
        let bar_h = if active {
            (level.clamp(0.12, 1.0) * 38.0).max(6.0)
        } else {
            6.0
        };
        let color = if !active {
            Color::p3a(1.0, 1.0, 1.0, 0.16)
        } else if idx % 2 == 0 {
            p.accent_blue
        } else {
            p.accent_green
        };
        bars = bars.child(
            el().key(format!("bar-{idx}"))
                .size(8.0, bar_h)
                .radius(999.0)
                .fill(color)
                .motion(motion::SNAPPY),
        );
    }

    let buf_btn = |key: &'static str, label: &'static str, profile: BufferProfile| {
        let selected = s.buffer_profile == profile;
        interactive(
            el().key(key)
                .role("button")
                .label(label)
                .grow(1.0)
                .py(12.0)
                .center()
                .radius(999.0)
                .fill(if selected { p.accent_blue } else { p.sub_surface })
                .hover_fill(if selected {
                    p.accent_blue
                } else {
                    p.sub_surface_hover
                })
                .on_press(move |state: &mut RobinUiState| {
                    state.buffer_profile = profile;
                    state.push_action(RobinUiAction::SetBufferProfile(profile));
                })
                .child(text(label).font(type_::BODY).color(if selected {
                    p.text_primary
                } else {
                    p.text_secondary
                })),
        )
    };

    col()
        .key("tab-audio")
        .w_full()
        .gap(14.0)
        .child(surface_card(
            p,
            "audio-viz-card",
            col()
                .key("viz-inner")
                .w_full()
                .gap(12.0)
                .child(text("实时音频电平").font(type_::BODY).color(p.text_primary))
                .child(bars),
        ))
        .child(surface_card(
            p,
            "audio-buf-card",
            col()
                .key("buf-inner")
                .w_full()
                .gap(12.0)
                .child(text("抖动缓冲档位").font(type_::BODY).color(p.text_primary))
                .child(
                    row()
                        .key("buf-row")
                        .w_full()
                        .gap(8.0)
                        .child(buf_btn("buf-ultra", "极速 20ms", BufferProfile::UltraLow))
                        .child(buf_btn("buf-bal", "均衡 35ms", BufferProfile::Balanced))
                        .child(buf_btn("buf-stable", "稳定 70ms", BufferProfile::Stable)),
                ),
        ))
}

/// Settings Tab (`设置`)
fn settings_tab(p: Palette, s: &RobinUiState) -> El {
    let toggle_row = |key: &str, label: &str, on: bool, flip: fn(&mut RobinUiState)| {
        let knob = el()
            .key(format!("{key}-knob"))
            .size(22.0, 22.0)
            .radius(11.0)
            .fill(p.text_primary)
            .absolute(if on { 22.0 } else { 2.0 }, 2.0)
            .motion(motion::PLAYFUL);

        let switch = interactive(
            el().key(format!("{key}-switch"))
                .role("switch")
                .label(label)
                .checked(on)
                .size(46.0, 26.0)
                .radius(999.0)
                .fill(if on { p.accent_blue } else { p.pill_bg })
                .on_press(flip)
                .child(knob),
        );

        row()
            .key(key)
            .w_full()
            .py(10.0)
            .center_y()
            .justify_between()
            .child(text(label).font(type_::BODY).color(p.text_primary))
            .child(switch)
    };

    let sep = |key: &str| {
        el().key(key)
            .w_full()
            .h(1.0)
            .fill(p.hairline)
            .a11y_hidden()
    };

    let mut items = col()
        .key("settings-list")
        .w_full()
        .gap(4.0)
        .child(text("连续性与恢复").font(type_::BODY).color(p.text_primary))
        .child(toggle_row(
            "auto-reconnect",
            "断线自动重连",
            s.auto_reconnect,
            |state| {
                state.auto_reconnect = !state.auto_reconnect;
                let v = state.auto_reconnect;
                state.push_action(RobinUiAction::ToggleAutoReconnect(v));
            },
        ))
        .child(sep("set-sep-1"))
        .child(toggle_row(
            "auto-resume",
            "重启自动恢复",
            s.auto_resume,
            |state| {
                state.auto_resume = !state.auto_resume;
                let v = state.auto_resume;
                state.push_action(RobinUiAction::ToggleAutoResume(v));
            },
        ));

    if s.platform == UiPlatform::Desktop {
        items = items.child(sep("set-sep-2")).child(toggle_row(
            "launch-startup",
            "开机自动启动",
            s.launch_on_startup,
            |state| {
                state.launch_on_startup = !state.launch_on_startup;
                let v = state.launch_on_startup;
                state.push_action(RobinUiAction::ToggleLaunchOnStartup(v));
            },
        ));
    }

    surface_card(p, "settings-card", items)
}

/// Floating iOS 26 Liquid Glass Bottom Tab Dock (`backdrop_blur(32)` + specular rim + bouncy active pill).
fn liquid_glass_dock(p: Palette, active: RobinTab) -> El {
    let tab_item = |key: &'static str, icon: &'static str, tab: RobinTab| {
        let is_active = active == tab;
        interactive(
            col()
                .key(key)
                .role("button")
                .label(tab.title())
                .grow(1.0)
                .py(8.0)
                .gap(2.0)
                .center()
                .radius(999.0)
                .fill(if is_active {
                    p.glass_active_tab
                } else {
                    Color::p3a(0.0, 0.0, 0.0, 0.0)
                })
                .border_gradient(
                    if is_active { 1.0 } else { 0.0 },
                    Color::p3a(0.55, 0.80, 1.0, 0.40),
                    Color::p3a(0.18, 0.48, 0.96, 0.12),
                )
                .on_press(move |state: &mut RobinUiState| {
                    state.active_tab = tab;
                })
                .child(text(icon).font(type_::BODY).color(if is_active {
                    p.accent_blue
                } else {
                    p.text_secondary
                }))
                .child(text(tab.title()).font(type_::SECTION).color(if is_active {
                    p.accent_blue
                } else {
                    p.text_secondary
                })),
        )
    };

    let dock = row()
        .key("liquid-dock")
        .w_full()
        .padding(6.0)
        .gap(4.0)
        .center_y()
        .radius(999.0)
        .fill(p.glass_dock_fill)
        .backdrop_blur(32.0)
        .border_gradient(1.2, p.glass_rim_top, p.glass_rim_bottom)
        .shadow(10.0, 32.0, p.shadow_dock)
        .child(tab_item("tab-btn-dashboard", "⊞", RobinTab::Dashboard))
        .child(tab_item("tab-btn-devices", "◎", RobinTab::Devices))
        .child(tab_item("tab-btn-audio", "ılı", RobinTab::Audio))
        .child(tab_item("tab-btn-settings", "⚙", RobinTab::Settings));

    // Anchor dock floating above the bottom edge so cards scroll/peek underneath the glass.
    el().key("dock-anchor")
        .w_full()
        .px(18.0)
        .absolute(0.0, 692.0)
        .child(dock)
}

/// Root Rune view function shared identically by Windows Desktop and Android Mobile.
pub fn robin_view(s: &RobinUiState, _cx: &mut Cx<RobinUiState>) -> El {
    let p = Palette::dark();

    let page_body = match s.active_tab {
        RobinTab::Dashboard => dashboard_tab(p, s),
        RobinTab::Devices => devices_tab(p, s),
        RobinTab::Audio => audio_tab(p, s),
        RobinTab::Settings => settings_tab(p, s),
    };

    let main_col = col()
        .key("main-col")
        .w_full()
        .h_full()
        .px(16.0)
        .py(18.0)
        .gap(14.0)
        .child(header_bar(p, s))
        .child(page_body);

    el().key("robin-root")
        .w_full()
        .h_full()
        .fill(p.oled_black)
        .child(main_col)
        .child(liquid_glass_dock(p, s.active_tab))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn bottom_tabs_and_liquid_controls_work_with_springs() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(RobinUiState::default(), robin_view, (420.0, 780.0), env);
        rt.frame(0.0);

        // 1. On Dashboard: switch codec to PCM 16
        let (x, y) = rt.find("codec-pcm").expect("PCM pill should exist on Dashboard");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.codec.is_lossless());

        // 2. Switch to Audio tab via floating Liquid Glass dock
        let (x, y) = rt.find("tab-btn-audio").expect("Audio tab button should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.active_tab, RobinTab::Audio);

        // 3. On Audio tab: select UltraLow 20ms buffer
        let (x, y) = rt.find("buf-ultra").expect("Ultra buffer pill should exist on Audio tab");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.buffer_profile, BufferProfile::UltraLow);

        // 4. Switch to Settings tab and toggle mute from header
        let (x, y) = rt.find("tab-btn-settings").expect("Settings tab button should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.active_tab, RobinTab::Settings);

        let (x, y) = rt.find("mute-btn").expect("Header mute button should exist");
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
