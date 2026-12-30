//! Desktop cursor motion, sampled by the native overlay and the settings preview.
//! Flight position is a function of elapsed time, so a missed frame cannot launch
//! the pointer past its target. Only real actions travel across the desktop.

use eh_core::{CursorSettings, CursorSpeed};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCursorMood {
    Hidden,
    Thinking,
    Acting,
    Listening,
    Done,
    Abort,
}

#[derive(Debug, Clone)]
pub struct ClickRipple {
    pub x: f32,
    pub y: f32,
    pub started_at: Instant,
    pub duration_ms: f32,
    pub mood: AgentCursorMood,
}

#[derive(Debug, Clone)]
pub struct TrailSample {
    pub x: f32,
    pub y: f32,
    pub age_frac: f32,   // 0.0 = newest, 1.0 = oldest
    pub speed_norm: f32, // 0.0..=1.0 instantaneous motion intensity
}

#[derive(Debug, Clone)]
pub struct RippleSnapshot {
    pub x: f32,
    pub y: f32,
    pub progress: f32, // 0.0..=1.0
    pub mood: AgentCursorMood,
}

/// Neutral resting heading (radians) pointing cleanly upper-left (~10:40 o'clock).
pub const REST_ANGLE_RAD: f32 = -2.22;

/// Immutable per-frame snapshot handed to `HudCanvas` for anti-aliased SDF rasterization.
#[derive(Debug, Clone)]
pub struct CursorRenderFrame {
    pub x: f32,
    pub y: f32,
    /// Instantaneous nose heading in radians (`0` = +X right, `+PI/2` = +Y down).
    pub angle_rad: f32,
    /// Dynamic scale multiplier (`~0.85` brief press squish on click, `1.0` resting).
    pub scale: f32,
    /// Aerodynamic flight lift (`0.0` resting on glass .. `1.0` fast glide across screen).
    pub lift: f32,
    pub mood: AgentCursorMood,
    pub opacity: f32,     // 0.0..=1.0
    pub pulse_phase: f32, // radians for ambient glow breathing
    pub label: Option<String>,
    pub trail: Vec<TrailSample>,
    pub ripples: Vec<RippleSnapshot>,
}

#[derive(Debug, Clone)]
struct FlightArc {
    start: (f32, f32),
    ctrl1: (f32, f32),
    ctrl2: (f32, f32),
    end: (f32, f32),
    started_at: Instant,
    duration: Duration,
    ripple_on_arrive: bool,
}

#[derive(Debug, Clone)]
struct DemoStop {
    target: (f32, f32),
    label: String,
    fire_at: Instant,
}

pub struct AgentCursorState {
    pub active: bool,
    /// When true, the floaty cursor stays continuously present on screen while Event Horizon is open,
    /// relaxing gracefully into calm ambient hover after flights instead of fading away.
    pub persistent: bool,
    pub mood: AgentCursorMood,
    pub anchor: (f32, f32),
    pub pos: (f32, f32),
    vel: (f32, f32),
    pub heading_rad: f32,
    lift: f32,
    squish_started_at: Option<Instant>,
    pub label: Option<String>,
    pub keep_alive: bool,
    monitor_bounds: Option<(f32, f32, f32, f32)>,
    work_region: Option<(f32, f32, f32, f32)>,
    settings: CursorSettings,
    speaking_until: Option<Instant>,
    born_at: Instant,
    last_tick: Instant,
    arrived_at: Option<Instant>,
    fade_start_at: Option<Instant>,
    flight: Option<FlightArc>,
    flight_count: u32,
    after_flight: Option<(AgentCursorMood, Option<String>)>,
    trail: Vec<(f32, f32, Instant, f32)>,
    ripples: Vec<ClickRipple>,
    demo_queue: Vec<DemoStop>,
}

impl Default for AgentCursorState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            active: false,
            persistent: false,
            mood: AgentCursorMood::Hidden,
            anchor: (640.0, 360.0),
            pos: (640.0, 360.0),
            vel: (0.0, 0.0),
            heading_rad: REST_ANGLE_RAD,
            lift: 0.0,
            squish_started_at: None,
            label: None,
            keep_alive: false,
            monitor_bounds: None,
            work_region: None,
            settings: CursorSettings::default(),
            speaking_until: None,
            born_at: now,
            last_tick: now,
            arrived_at: None,
            fade_start_at: None,
            flight: None,
            flight_count: 0,
            after_flight: None,
            trail: Vec::with_capacity(64),
            ripples: Vec::with_capacity(6),
            demo_queue: Vec::new(),
        }
    }
}

impl AgentCursorState {
    /// Apply appearance changes without dropping an in-progress action.
    pub fn configure(&mut self, settings: CursorSettings) {
        self.settings = settings;
        if !settings.trail || settings.reduced_motion {
            self.trail.clear();
        }
        if !settings.ripples || settings.reduced_motion {
            self.ripples.clear();
        }
        if settings.reduced_motion {
            self.heading_rad = REST_ANGLE_RAD;
            self.squish_started_at = None;
            self.lift = 0.0;
            self.vel = (0.0, 0.0);
            self.pos = self.anchor;
        }
        self.persistent = settings.show_idle;
        if !self.persistent && self.mood == AgentCursorMood::Listening && !self.keep_alive {
            if self.is_idle() {
                self.hide();
            } else if self.fade_start_at.is_none() {
                self.fade_start_at = self.speaking_until;
            }
        }
    }

    fn is_idle(&self) -> bool {
        self.mood == AgentCursorMood::Listening
            && self.flight.is_none()
            && !self.keep_alive
            && self.fade_start_at.is_none()
            && self.speaking_until.is_none()
    }

    pub fn needs_animation(&self) -> bool {
        self.active && !(self.settings.reduced_motion && self.is_idle())
    }

    /// Keep the rounded-arrowhead cursor continuously floating on screen while Event Horizon is open.
    pub fn enable_persistent(&mut self, start_anchor: (f32, f32)) {
        let now = Instant::now();
        self.persistent = true;
        if !self.active || self.mood == AgentCursorMood::Hidden {
            self.active = true;
            self.mood = AgentCursorMood::Listening;
            self.anchor = start_anchor;
            self.pos = start_anchor;
            self.vel = (0.0, 0.0);
            self.heading_rad = REST_ANGLE_RAD;
            self.fade_start_at = None;
            self.last_tick = now;
        }
    }

    pub fn set_monitor_bounds(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if w >= 320.0 && h >= 240.0 {
            self.monitor_bounds = Some((x, y, w, h));
        }
    }

    pub fn set_work_region(&mut self, region: Option<(f32, f32, f32, f32)>) {
        self.work_region = region.filter(|(_, _, w, h)| *w >= 120.0 && *h >= 90.0);
    }

    /// Subtle in-place wake reaction when the user begins speaking — livens the orbital hover
    /// right where the cursor rests without darting randomly across the screen!
    pub fn wake_speaking(&mut self) {
        let now = Instant::now();
        self.speaking_until = Some(now + Duration::from_millis(2400));
        if self.mood == AgentCursorMood::Hidden || self.mood == AgentCursorMood::Listening {
            self.fade_start_at = if self.persistent {
                None
            } else {
                self.speaking_until
            };
        }
        self.active = true;
        if self.mood == AgentCursorMood::Hidden {
            self.mood = AgentCursorMood::Listening;
        }
        self.last_tick = now;
    }

    /// Stay close to the last target while planning. Repeated progress messages
    /// must not interrupt a click in flight or move the anchor.
    pub fn start_thinking_scan(&mut self, label: Option<String>) {
        self.set_hover(None, AgentCursorMood::Thinking, label, true, None);
    }

    /// Perform a snappy directional flick glide with comet wake on scroll commands.
    pub fn flick_scroll(&mut self, dx: i32, dy: i32, at: Option<(i32, i32)>, hold_ms: u64) {
        let now = Instant::now();
        self.demo_queue.clear();
        self.active = true;
        self.mood = AgentCursorMood::Acting;
        self.keep_alive = false;
        self.after_flight = None;
        let base = at.map(|(x, y)| (x as f32, y as f32)).unwrap_or(self.pos);
        let step_y = if dy > 0 {
            115.0
        } else if dy < 0 {
            -115.0
        } else {
            0.0
        };
        let step_x = if dx > 0 {
            115.0
        } else if dx < 0 {
            -115.0
        } else {
            0.0
        };
        let (tx, ty) = self.clamp_to_monitor(base.0 + step_x, base.1 + step_y);
        self.launch_flight_paced((tx, ty), false, now, false, 0.85);
        let flight = self.flight.as_ref().map(|f| f.duration).unwrap_or_default();
        self.fade_start_at = Some(now + flight + Duration::from_millis(hold_ms.max(220)));
        self.last_tick = now;
    }

    /// Relax back to calm ambient hover when persistent, or hide completely when non-persistent.
    pub fn relax_or_hide(&mut self) {
        if self.persistent {
            self.flight = None;
            self.after_flight = None;
            self.demo_queue.clear();
            self.label = None;
            self.keep_alive = false;
            self.fade_start_at = None;
            self.active = true;
            self.mood = AgentCursorMood::Listening;
            self.anchor = self.pos;
            self.vel = (0.0, 0.0);
        } else {
            self.hide();
        }
    }

    fn clamp_to_monitor(&self, x: f32, y: f32) -> (f32, f32) {
        if let Some((mx, my, mw, mh)) = self.monitor_bounds {
            let pad_x = (mw * 0.08).clamp(48.0, 120.0);
            let pad_y = (mh * 0.10).clamp(48.0, 130.0);
            (
                x.clamp(mx + pad_x, mx + mw - pad_x),
                y.clamp(my + pad_y, my + mh - pad_y),
            )
        } else {
            (x.clamp(80.0, 1840.0), y.clamp(80.0, 1080.0))
        }
    }

    fn active_box(&self) -> (f32, f32, f32, f32) {
        if let Some((wx, wy, ww, wh)) = self.work_region {
            if ww >= 260.0 && wh >= 180.0 {
                return (wx, wy, ww, wh);
            }
        }
        self.monitor_bounds.unwrap_or((0.0, 0.0, 1920.0, 1080.0))
    }

    /// Start floating gently around `anchor` (e.g., while AI is thinking or listening).
    pub fn set_hover(
        &mut self,
        anchor: Option<(i32, i32)>,
        mood: AgentCursorMood,
        label: Option<String>,
        keep_alive: bool,
        ttl_ms: Option<u64>,
    ) {
        let now = Instant::now();
        self.demo_queue.clear();
        if let Some((ax, ay)) = anchor {
            let target = (ax as f32, ay as f32);
            if !self.active {
                self.pos = target;
                self.anchor = target;
                self.vel = (0.0, 0.0);
                self.heading_rad = REST_ANGLE_RAD;
                self.flight = None;
                self.trail.clear();
            } else {
                let dist = hypot(target.0 - self.pos.0, target.1 - self.pos.1);
                if dist > 48.0 {
                    self.launch_flight(target, false, now, false);
                } else {
                    self.anchor = target;
                }
            }
        }
        // Let an active target swoop finish its arrival ripple before morphing seamlessly into hover
        if self.flight.is_some() && anchor.is_none() && mood == AgentCursorMood::Thinking {
            self.keep_alive = keep_alive;
            self.fade_start_at = if keep_alive {
                None
            } else {
                Some(now + Duration::from_millis(ttl_ms.unwrap_or(520).max(200)))
            };
            self.after_flight = Some((mood, label));
            self.last_tick = now;
            return;
        }

        self.after_flight = None;
        self.active = mood != AgentCursorMood::Hidden;
        self.mood = mood;
        self.label = label;
        self.keep_alive = keep_alive;
        self.fade_start_at = if keep_alive {
            None
        } else {
            let hold = ttl_ms.unwrap_or(520).max(200);
            Some(now + Duration::from_millis(hold))
        };
        self.last_tick = now;
    }

    /// Travel along a curved path to an exact desktop target.
    pub fn fly_to(
        &mut self,
        target: (i32, i32),
        mood: AgentCursorMood,
        label: Option<String>,
        click_ripple: bool,
        keep_alive: bool,
        hold_ms: u64,
    ) {
        let now = Instant::now();
        self.demo_queue.clear();
        let end = (target.0 as f32, target.1 as f32);
        let fresh_spawn = !self.active;
        if fresh_spawn {
            // Spawn softly offset so even the very first action glides smoothly in with a trail
            self.pos = (end.0 - 110.0, end.1 - 56.0);
            self.anchor = self.pos;
            self.vel = (0.0, 0.0);
            self.trail.clear();
        }
        self.after_flight = None;
        self.arrived_at = None;
        self.active = true;
        self.mood = mood;
        self.label = label;
        self.keep_alive = keep_alive;
        self.launch_flight(end, click_ripple, now, fresh_spawn);
        self.fade_start_at = if keep_alive {
            None
        } else {
            let flight_ms = self
                .flight
                .as_ref()
                .map(|f| f.duration.as_millis() as u64)
                .unwrap_or(0);
            Some(now + Duration::from_millis(flight_ms + hold_ms.max(260)))
        };
        self.last_tick = now;
    }

    /// Flash a crimson abort pulse at the cursor's current location and fade out quickly.
    pub fn trigger_abort(&mut self, label: Option<String>) {
        let now = Instant::now();
        self.demo_queue.clear();
        self.flight = None;
        self.after_flight = None;
        self.anchor = self.pos;
        self.trail.clear();
        self.ripples.clear();
        self.vel = (0.0, 0.0);
        self.active = true;
        self.mood = AgentCursorMood::Abort;
        self.label = label.or_else(|| Some("Stopped".into()));
        self.keep_alive = false;
        self.impact(self.pos, now);
        self.fade_start_at = Some(now + Duration::from_millis(440));
        self.last_tick = now;
    }

    /// Queue a multi-directional curved flight demo showcasing the floaty rounded arrowhead & silky trail.
    pub fn start_demo(&mut self, origin_x: i32, origin_y: i32) {
        let now = Instant::now();
        self.active = true;
        self.mood = AgentCursorMood::Acting;
        self.keep_alive = false;
        self.vel = (0.0, 0.0);
        self.trail.clear();
        self.ripples.clear();
        self.arrived_at = None;
        self.squish_started_at = None;

        self.after_flight = None;
        let (x, y, w, h) = self.active_box();
        let (x, y) = if self.work_region.is_some() || self.monitor_bounds.is_some() {
            (x, y)
        } else {
            (origin_x as f32, origin_y as f32)
        };
        let point = |fx: f32, fy: f32| (x + w * fx, y + h * fy);
        let p0 = point(0.30, 0.43);
        let p1 = point(0.62, 0.32);
        let p2 = point(0.41, 0.62);
        let p3 = point(0.69, 0.52);
        let p4 = point(0.52, 0.40);
        let beat = Duration::from_millis(match self.settings.speed {
            CursorSpeed::Deliberate => 870,
            CursorSpeed::Balanced => 640,
            CursorSpeed::Swift => 460,
        });

        self.pos = p0;
        self.anchor = p0;
        self.label = Some("Settings".into());
        self.launch_flight(p1, true, now, true);

        self.demo_queue = vec![
            DemoStop {
                target: p2,
                label: "Search".into(),
                fire_at: now + beat,
            },
            DemoStop {
                target: p3,
                label: "Dark theme".into(),
                fire_at: now + beat * 2,
            },
            DemoStop {
                target: p4,
                label: "Done".into(),
                fire_at: now + beat * 3,
            },
        ];
        self.fade_start_at = Some(now + beat * 4 + Duration::from_millis(280));
        self.last_tick = now;
    }

    /// Immediately hide & reset the cursor (`0% CPU`).
    pub fn hide(&mut self) {
        self.active = false;
        self.speaking_until = None;
        self.mood = AgentCursorMood::Hidden;
        self.keep_alive = false;
        self.label = None;
        self.flight = None;
        self.after_flight = None;
        self.arrived_at = None;
        self.squish_started_at = None;
        self.vel = (0.0, 0.0);
        self.lift = 0.0;
        self.heading_rad = REST_ANGLE_RAD;
        self.trail.clear();
        self.ripples.clear();
        self.demo_queue.clear();
        self.fade_start_at = None;
    }

    fn impact(&mut self, point: (f32, f32), now: Instant) {
        if self.settings.reduced_motion {
            return;
        }
        self.squish_started_at = Some(now);
        if self.settings.ripples {
            self.ripples.push(ClickRipple {
                x: point.0,
                y: point.1,
                started_at: now,
                duration_ms: 380.0,
                mood: self.mood,
            });
        }
    }

    fn launch_flight(
        &mut self,
        end: (f32, f32),
        ripple_on_arrive: bool,
        now: Instant,
        align_immediately: bool,
    ) {
        self.launch_flight_paced(end, ripple_on_arrive, now, align_immediately, 1.0);
    }

    fn launch_flight_paced(
        &mut self,
        end: (f32, f32),
        ripple_on_arrive: bool,
        now: Instant,
        align_immediately: bool,
        pace_scale: f32,
    ) {
        let start = self.pos;
        let dx = end.0 - start.0;
        let dy = end.1 - start.1;
        let dist = hypot(dx, dy);

        if dist < 4.0 || self.settings.reduced_motion {
            self.pos = end;
            self.anchor = end;
            self.vel = (0.0, 0.0);
            self.flight = None;
            self.arrived_at = Some(now);
            if ripple_on_arrive {
                self.impact(end, now);
            }
            return;
        }

        let pace = match self.settings.speed {
            CursorSpeed::Deliberate => 1.55,
            CursorSpeed::Balanced => 1.0,
            CursorSpeed::Swift => 0.66,
        };
        let seconds = (0.135 + dist.sqrt() * 0.007).min(0.42) * pace * pace_scale;
        let sign = if self.flight_count % 2 == 0 {
            1.0
        } else {
            -1.0
        };
        self.flight_count = self.flight_count.wrapping_add(1);
        let bow = (dist * 0.14).min(92.0) * sign;
        let nx = -dy / dist;
        let ny = dx / dist;
        // Carry the direction of a chained flight into the first tangent, with
        // a distance limit so a short correction cannot produce a wide loop.
        let speed = hypot(self.vel.0, self.vel.1);
        let ctrl1 = if speed > 90.0 {
            let carry = (seconds / 3.0).min(dist * 0.20 / speed);
            (start.0 + self.vel.0 * carry, start.1 + self.vel.1 * carry)
        } else {
            (
                start.0 + dx * 0.12 + nx * bow * 0.4,
                start.1 + dy * 0.12 + ny * bow * 0.4,
            )
        };
        let ctrl2 = (
            start.0 + dx * 0.68 + nx * bow,
            start.1 + dy * 0.68 + ny * bow,
        );

        if align_immediately {
            self.heading_rad = (ctrl1.1 - start.1).atan2(ctrl1.0 - start.0);
        }

        self.anchor = end;
        self.flight = Some(FlightArc {
            start,
            ctrl1,
            ctrl2,
            end,
            started_at: now,
            duration: Duration::from_secs_f32(seconds),
            ripple_on_arrive,
        });
    }

    /// Advance animation physics to `now` and return the current frame snapshot (or `None` if hidden).
    pub fn tick(&mut self, now: Instant) -> Option<CursorRenderFrame> {
        if !self.active || self.mood == AgentCursorMood::Hidden {
            return None;
        }

        // Fire queued demo waypoints if due
        if let Some(first) = self.demo_queue.first() {
            if now >= first.fire_at {
                let stop = self.demo_queue.remove(0);
                self.mood = if stop.label == "Done" {
                    AgentCursorMood::Done
                } else {
                    AgentCursorMood::Acting
                };
                self.label = Some(stop.label);
                self.launch_flight(stop.target, true, now, false);
            }
        }

        if self.speaking_until.is_some_and(|until| now >= until) {
            self.speaking_until = None;
        }

        // Smooth ease-out opacity fade when cooldown elapses (or relax to calm hover when persistent)
        let opacity = if let Some(fade_start) = self.fade_start_at {
            if now >= fade_start {
                if self.persistent {
                    // If the app was suspended during a flight, settle directly
                    // at the destination without replaying a stale click.
                    if self.flight.is_some() {
                        self.pos = self.anchor;
                    }
                    self.relax_or_hide();
                    0.94
                } else {
                    let fade_ms = now.duration_since(fade_start).as_secs_f32() * 1000.0;
                    const FADE_DUR_MS: f32 = 240.0;
                    if fade_ms >= FADE_DUR_MS {
                        self.hide();
                        return None;
                    }
                    let lin = (1.0 - fade_ms / FADE_DUR_MS).clamp(0.0, 1.0);
                    lin * lin
                }
            } else {
                1.0
            }
        } else if self.persistent
            && self.mood == AgentCursorMood::Listening
            && self.flight.is_none()
        {
            0.92
        } else {
            1.0
        };

        let dt = now
            .duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_tick = now;
        let t_total = now.duration_since(self.born_at).as_secs_f32();
        let prev_pos = self.pos;

        let mut arrived_ripple: Option<(f32, f32)> = None;
        let mut flight_done = false;
        let mut in_flight = false;

        if let Some(ref fl) = self.flight {
            in_flight = true;
            let elapsed = now.duration_since(fl.started_at).as_secs_f32();
            let dur = fl.duration.as_secs_f32().max(0.01);
            let u = (elapsed / dur).clamp(0.0, 1.0);

            // A bounded ease with a soft launch and zero terminal velocity.
            let e = u + u * u * (1.0 - u);
            self.pos = cubic_bezier(fl.start, fl.ctrl1, fl.ctrl2, fl.end, e);
            let tangent = cubic_bezier_tangent(fl.start, fl.ctrl1, fl.ctrl2, fl.end, e);
            let rate = (1.0 + 2.0 * u - 3.0 * u * u) / dur;
            self.vel = (tangent.0 * rate, tangent.1 * rate);
            if u >= 1.0 || self.settings.reduced_motion {
                self.pos = fl.end;
                self.vel = (0.0, 0.0);
                flight_done = true;
                if fl.ripple_on_arrive {
                    arrived_ripple = Some(fl.end);
                }
            }

            let (dir_x, dir_y) = tangent;
            if hypot(dir_x, dir_y) > 0.5 {
                let target_angle = dir_y.atan2(dir_x);
                let rot_alpha = 1.0 - (-dt * 26.0).exp();
                self.heading_rad = lerp_angle(self.heading_rad, target_angle, rot_alpha);
            }
        } else {
            // Keep the tip fixed on click and confirmation targets. A small
            // local drift distinguishes planning from a real targeting action.
            let (dx, dy) = match self.mood {
                AgentCursorMood::Thinking => {
                    (4.0 * (t_total * 2.1).sin(), 3.0 * (t_total * 2.1).cos())
                }
                AgentCursorMood::Listening if self.speaking_until.is_some() => {
                    (1.5 * (t_total * 1.9).sin(), 2.8 * (t_total * 2.4).cos())
                }
                AgentCursorMood::Listening => (0.0, 1.25 * (t_total * 1.6).sin()),
                _ => (0.0, 0.0),
            };
            let target_x = self.anchor.0 + dx;
            let target_y = self.anchor.1 + dy;

            // Exponential convergence stays stable across irregular frame times.
            let settle = 1.0 - (-dt * 16.0).exp();
            self.pos.0 += (target_x - self.pos.0) * settle;
            self.pos.1 += (target_y - self.pos.1) * settle;
            self.vel = (0.0, 0.0);

            match self.mood {
                AgentCursorMood::Thinking | AgentCursorMood::Listening => {
                    let sway = (t_total * 1.45).sin() * 0.04;
                    let target_angle = REST_ANGLE_RAD + sway;
                    let rot_alpha = 1.0 - (-dt * 7.5).exp();
                    self.heading_rad = lerp_angle(self.heading_rad, target_angle, rot_alpha);
                }
                AgentCursorMood::Acting | AgentCursorMood::Done => {
                    let held_enough = self
                        .arrived_at
                        .map(|t| now.duration_since(t) >= Duration::from_millis(140))
                        .unwrap_or(true);
                    if held_enough {
                        let sway = (t_total * 1.35).sin() * 0.05;
                        let rot_alpha = 1.0 - (-dt * 5.8).exp();
                        self.heading_rad =
                            lerp_angle(self.heading_rad, REST_ANGLE_RAD + sway, rot_alpha);
                    }
                }
                AgentCursorMood::Abort | AgentCursorMood::Hidden => {}
            }
        }

        if self.settings.reduced_motion {
            self.pos = self.anchor;
            self.heading_rad = REST_ANGLE_RAD;
        }

        // Speed-coupled aerodynamic lift (shadow deepens & separates slightly during swoops)
        let inst_speed = hypot(self.pos.0 - prev_pos.0, self.pos.1 - prev_pos.1) / dt;
        let speed_norm = (inst_speed / 1600.0).clamp(0.0, 1.0);
        let target_lift = if in_flight && !self.settings.reduced_motion {
            (0.28 + speed_norm * 0.72).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let lift_alpha = 1.0 - (-dt * 12.0).exp();
        self.lift += (target_lift - self.lift) * lift_alpha;

        let size = self.settings.size_percent.clamp(75, 150) as f32 / 100.0;
        let tail_x = self.pos.0 - self.heading_rad.cos() * 17.0 * size;
        let tail_y = self.pos.1 - self.heading_rad.sin() * 17.0 * size;
        if in_flight && self.settings.trail && !self.settings.reduced_motion {
            // Bound the length as well as the lifetime. A fast cross-monitor
            // movement must not allocate a full-desktop trail texture.
            self.trail
                .retain(|&(x, y, _, _)| hypot(x - tail_x, y - tail_y) < 280.0);
            if self.trail.is_empty() {
                let dx = prev_pos.0 - self.pos.0;
                let dy = prev_pos.1 - self.pos.1;
                let k = (240.0 / hypot(dx, dy).max(1.0)).min(1.0);
                self.trail
                    .push((tail_x + dx * k, tail_y + dy * k, now, speed_norm));
            }
            if let Some(&(x, y, _, _)) = self.trail.last() {
                let d = hypot(x - tail_x, y - tail_y);
                if d >= 1.5 {
                    let steps = (d / 12.0).ceil() as usize;
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        self.trail.push((
                            x + (tail_x - x) * t,
                            y + (tail_y - y) * t,
                            now,
                            speed_norm,
                        ));
                    }
                }
            }
        }

        if flight_done {
            self.flight = None;
            self.arrived_at = Some(now);
            if let Some((rx, ry)) = arrived_ripple {
                self.impact((rx, ry), now);
            }
            if let Some((next_mood, next_label)) = self.after_flight.take() {
                self.mood = next_mood;
                self.label = next_label;
            }
        }

        // Tactile micro press-down squish (`1.0 -> 0.85 -> 1.04 -> 1.0` over 210 ms) on click impact
        let scale = if let Some(sq_t0) = self.squish_started_at {
            let sq_ms = now.duration_since(sq_t0).as_secs_f32() * 1000.0;
            if sq_ms >= 210.0 {
                self.squish_started_at = None;
                1.0
            } else {
                let p = sq_ms / 210.0;
                // Damped sine pulse: dips to 0.85 at p~0.25, rebounds softly to 1.03 at p~0.68
                1.0 - 0.20 * (p * std::f32::consts::PI * 1.5).sin() * (-p * 3.0).exp()
            }
        } else {
            1.0
        };

        const TRAIL_LIFE_MS: f32 = 195.0;
        self.trail
            .retain(|&(_, _, ts, _)| now.duration_since(ts).as_secs_f32() * 1000.0 < TRAIL_LIFE_MS);
        let trail_out: Vec<TrailSample> = self
            .trail
            .iter()
            .map(|&(tx, ty, ts, sn)| {
                let age =
                    (now.duration_since(ts).as_secs_f32() * 1000.0 / TRAIL_LIFE_MS).clamp(0.0, 1.0);
                TrailSample {
                    x: tx,
                    y: ty,
                    age_frac: age,
                    speed_norm: sn,
                }
            })
            .collect();
        // Prune completed ripples
        self.ripples
            .retain(|r| now.duration_since(r.started_at).as_secs_f32() * 1000.0 < r.duration_ms);
        let ripples_out: Vec<RippleSnapshot> = self
            .ripples
            .iter()
            .map(|r| RippleSnapshot {
                x: r.x,
                y: r.y,
                progress: (now.duration_since(r.started_at).as_secs_f32() * 1000.0 / r.duration_ms)
                    .clamp(0.0, 1.0),
                mood: r.mood,
            })
            .collect();

        Some(CursorRenderFrame {
            x: self.pos.0,
            y: self.pos.1,
            angle_rad: self.heading_rad,
            scale: scale * size,
            lift: self.lift,
            mood: self.mood,
            opacity,
            pulse_phase: if self.settings.reduced_motion {
                0.0
            } else {
                t_total * 2.4
            },
            label: self.label.clone(),
            trail: trail_out,
            ripples: ripples_out,
        })
    }
}

#[inline]
fn cubic_bezier(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    let uuu = uu * u;
    let ttt = tt * t;
    let x = uuu * p0.0 + 3.0 * uu * t * p1.0 + 3.0 * u * tt * p2.0 + ttt * p3.0;
    let y = uuu * p0.1 + 3.0 * uu * t * p1.1 + 3.0 * u * tt * p2.1 + ttt * p3.1;
    (x, y)
}

#[inline]
fn cubic_bezier_tangent(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let x = 3.0 * u * u * (p1.0 - p0.0) + 6.0 * u * t * (p2.0 - p1.0) + 3.0 * t * t * (p3.0 - p2.0);
    let y = 3.0 * u * u * (p1.1 - p0.1) + 6.0 * u * t * (p2.1 - p1.1) + 3.0 * t * t * (p3.1 - p2.1);
    (x, y)
}

#[inline]
fn hypot(dx: f32, dy: f32) -> f32 {
    (dx * dx + dy * dy).sqrt()
}

/// Shortest-path angular interpolation in radians (handles `-PI/+PI` wraparound seamlessly).
#[inline]
fn lerp_angle(cur: f32, target: f32, alpha: f32) -> f32 {
    let mut delta = (target - cur) % std::f32::consts::TAU;
    if delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    } else if delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    cur + delta * alpha.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrowhead_rotates_along_flight_direction_and_fades_out_promptly() {
        let mut st = AgentCursorState::default();
        st.active = true;
        st.pos = (200.0, 300.0);
        st.anchor = (200.0, 300.0);
        st.fly_to(
            (700, 300),
            AgentCursorMood::Acting,
            Some("Play".into()),
            true,
            false,
            260,
        );

        // Simulate 60 FPS ticks so heading and trail accumulate smoothly.
        let base = Instant::now();
        let mut f_mid = None;
        for step in 1..=6 {
            f_mid = st.tick(base + Duration::from_millis(step * 16));
        }
        let f_mid = f_mid.expect("cursor visible mid-flight");
        assert!(
            f_mid.angle_rad.abs() < 0.85,
            "expected rightward heading near 0 rad, got {}",
            f_mid.angle_rad
        );
        assert!(f_mid.trail.len() >= 3, "expected silky comet trail samples");
        assert!(f_mid.opacity > 0.99);

        // Well after flight (~200ms) + hold (260ms) + fade (240ms) = ~700ms, cursor must be hidden!
        let done = base + Duration::from_millis(1000);
        assert!(
            st.tick(done).is_none(),
            "cursor should have faded out cleanly within <= 1s"
        );
        assert!(!st.active);
    }

    #[test]
    fn persistent_cursor_stays_visible_and_relaxes_to_hover_after_flight() {
        let mut st = AgentCursorState::default();
        st.enable_persistent((500.0, 500.0));
        st.fly_to(
            (820, 340),
            AgentCursorMood::Acting,
            Some("Click".into()),
            true,
            false,
            260,
        );

        let base = Instant::now();
        let after = base + Duration::from_millis(1200);
        let frame = st
            .tick(after)
            .expect("persistent cursor must remain continuously visible on screen");
        assert!(st.active);
        assert_eq!(frame.mood, AgentCursorMood::Listening);
        assert!(frame.opacity > 0.85);
    }

    #[test]
    fn planning_stays_local_and_scroll_follows_direction() {
        let mut st = AgentCursorState::default();
        st.set_monitor_bounds(0.0, 0.0, 1920.0, 1200.0);
        st.set_work_region(Some((100.0, 80.0, 1400.0, 900.0)));
        st.enable_persistent((900.0, 600.0));

        // Planning should never imply that an arbitrary object is targeted.
        st.start_thinking_scan(Some("Asking Gemini Helium...".into()));
        let base = Instant::now();
        let f1 = st
            .tick(base + Duration::from_millis(80))
            .expect("scanning frame");
        assert_eq!(f1.mood, AgentCursorMood::Thinking);
        assert!(hypot(f1.x - 900.0, f1.y - 600.0) < 6.0);
        assert!(f1.trail.is_empty());

        // Scroll flick should move visibly along the scroll direction
        let before_y = st.pos.1;
        st.flick_scroll(0, 5, Some((600, 500)), 320);
        let f2 = st
            .tick(base + Duration::from_millis(260))
            .expect("scroll flick frame");
        assert!(f2.y > before_y);
    }

    #[test]
    fn idle_persistent_cursor_stays_settled_without_random_jumps() {
        let mut st = AgentCursorState::default();
        st.set_monitor_bounds(0.0, 0.0, 1920.0, 1200.0);
        st.enable_persistent((1200.0, 820.0));

        let base = Instant::now();
        for step in 1..=300 {
            let f = st
                .tick(base + Duration::from_millis(step * 50))
                .expect("persistent idle cursor stays visible");
            let drift = hypot(f.x - 1200.0, f.y - 820.0);
            assert!(
                drift < 24.0,
                "idle cursor should stay calmly settled near anchor, drifted {drift}px at step {step}"
            );
        }
    }

    #[test]
    fn flight_stays_on_course_with_late_frames_and_lands_once() {
        for speed in [
            CursorSpeed::Deliberate,
            CursorSpeed::Balanced,
            CursorSpeed::Swift,
        ] {
            let mut st = AgentCursorState::default();
            st.configure(CursorSettings {
                speed,
                ..Default::default()
            });
            st.enable_persistent((-2300.0, 200.0));
            st.fly_to((1500, 200), AgentCursorMood::Acting, None, true, false, 500);
            let flight = st.flight.clone().unwrap();
            let mut last = st.pos.0;
            for pct in [4, 18, 43, 92, 100, 105] {
                let t = flight.started_at + flight.duration * pct / 100;
                let f = st.tick(t).unwrap();
                assert!((last..=1500.0).contains(&f.x));
                assert!((200.0..=293.0).contains(&f.y));
                assert!(f.trail.iter().all(|p| (p.x - f.x).abs() < 312.0));
                assert_eq!(f.ripples.len(), usize::from(pct >= 100));
                last = f.x;
            }
            assert_eq!(st.pos, (1500.0, 200.0));
        }
    }

    #[test]
    fn reduced_motion_cancels_existing_effects_and_keeps_exact_targets() {
        let mut st = AgentCursorState::default();
        st.enable_persistent((100.0, 100.0));
        st.fly_to((300, 400), AgentCursorMood::Acting, None, true, false, 500);
        let start = st.flight.as_ref().unwrap().started_at;
        assert!(!st
            .tick(start + Duration::from_millis(60))
            .unwrap()
            .trail
            .is_empty());
        st.configure(CursorSettings {
            reduced_motion: true,
            size_percent: 150,
            ..Default::default()
        });
        for ms in [80, 150, 330, 990] {
            let f = st.tick(start + Duration::from_millis(ms)).unwrap();
            assert_eq!((f.x, f.y), (300.0, 400.0));
            assert_eq!(f.angle_rad, REST_ANGLE_RAD);
            assert_eq!(f.scale, 1.5);
            assert!(f.trail.is_empty() && f.ripples.is_empty());
        }
        assert!(!st.needs_animation());
    }

    #[test]
    fn effects_can_be_disabled_without_losing_motion_or_idle_timeout() {
        let mut st = AgentCursorState::default();
        st.configure(CursorSettings {
            show_idle: false,
            trail: false,
            ripples: false,
            speed: CursorSpeed::Swift,
            ..Default::default()
        });
        st.fly_to((700, 300), AgentCursorMood::Acting, None, true, false, 300);
        let flight = st.flight.clone().unwrap();
        let mid = st.tick(flight.started_at + flight.duration / 2).unwrap();
        assert!(mid.x < 700.0 && mid.trail.is_empty());
        let arrival = st.tick(flight.started_at + flight.duration).unwrap();
        assert_eq!((arrival.x, arrival.y), (700.0, 300.0));
        assert!(arrival.ripples.is_empty());
        assert!(st
            .tick(flight.started_at + Duration::from_secs(1))
            .is_none());
        st.wake_speaking();
        assert!(st.tick(Instant::now() + Duration::from_secs(3)).is_none());
    }

    #[test]
    fn abort_stops_at_the_current_position_and_drops_the_old_destination() {
        let mut st = AgentCursorState::default();
        st.enable_persistent((40.0, 100.0));
        st.fly_to((1300, 500), AgentCursorMood::Acting, None, true, false, 400);
        st.tick(Instant::now() + Duration::from_millis(80));
        let stop = st.pos;
        st.trigger_abort(None);
        let f = st
            .tick(Instant::now() + Duration::from_millis(160))
            .unwrap();
        assert_eq!((f.x, f.y), stop);
        assert!(f.trail.is_empty());
        assert_eq!(f.mood, AgentCursorMood::Abort);
    }
}
