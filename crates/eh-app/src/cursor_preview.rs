//! Local, input-free copy of the desktop renderer for the settings canvas.
//! No daemon calls. The WebView requests one frame at a time during a preview.
use std::time::Instant;

use base64::{engine::general_purpose::STANDARD, Engine};
use eh_core::{CursorSettings, Rect};
use eh_overlay::{
    canvas::{cursor_scene_bounds, HudCanvas},
    AgentCursorMood, AgentCursorState,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct PreviewRequest {
    width: i32,
    height: i32,
    settings: CursorSettings,
    target: Option<(i32, i32)>,
}

#[derive(Default)]
pub struct CursorPreview {
    cursor: AgentCursorState,
    size: (i32, i32),
}

impl CursorPreview {
    pub fn render(&mut self, req: PreviewRequest) -> String {
        let w = req.width.clamp(1, 1200);
        let h = req.height.clamp(1, 300);
        if self.size != (w, h) {
            self.size = (w, h);
            self.cursor.hide();
            self.cursor
                .enable_persistent((w as f32 * 0.48, h as f32 * 0.42));
        }
        self.cursor.configure(CursorSettings {
            show_idle: true,
            ..req.settings
        });
        if let Some((x, y)) = req.target {
            self.cursor.fly_to(
                (x.clamp(0, w - 1), y.clamp(0, h - 1)),
                AgentCursorMood::Acting,
                None,
                true,
                false,
                380,
            );
        }
        let frame = self
            .cursor
            .tick(Instant::now())
            .expect("persistent preview");
        let bounds = cursor_scene_bounds(&frame, Rect { x: 0, y: 0, w, h });
        let Rect { x, y, w, h } = bounds;
        let mut surface = HudCanvas::new(x, y, w, h);
        surface.render_agent_cursor(&frame);
        // Convert the overlay's premultiplied BGRA to straight RGBA for ImageData.
        for px in surface.bgra.chunks_exact_mut(4) {
            let alpha = px[3] as u16;
            if alpha != 0 {
                px.swap(0, 2);
                for c in &mut px[..3] {
                    *c = ((*c as u16 * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        let data = STANDARD.encode(surface.bgra);
        format!("window.__ehCursorFrame({x},{y},{w},{h},'{data}');")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_draws_even_when_idle_visibility_is_disabled() {
        let mut preview = CursorPreview::default();
        let req = serde_json::from_str::<PreviewRequest>(
            r#"{"width":600,"height":180,"settings":{"show_idle":false,"reduced_motion":true},"target":[240,70]}"#,
        ).unwrap();
        let result = preview.render(req);
        assert_eq!(preview.cursor.pos, (240.0, 70.0));
        let rgba = STANDARD.decode(result.split('\'').nth(1).unwrap()).unwrap();
        assert!(rgba.chunks_exact(4).any(|pixel| pixel[3] == 255));
    }

    #[test]
    fn old_configs_keep_the_default_cursor_and_new_settings_round_trip() {
        let cfg: eh_core::OverlayConfig = toml::from_str("enabled = true").unwrap();
        assert_eq!(cfg.cursor, CursorSettings::default());
        let example = include_str!("../../../event-horizon.example.toml");
        let mut cfg: eh_core::EventHorizonConfig = toml::from_str(example).unwrap();
        cfg.overlay.cursor.speed = eh_core::CursorSpeed::Deliberate;
        cfg.overlay.cursor.show_idle = false;
        let saved = toml::to_string_pretty(&cfg).unwrap();
        let loaded: eh_core::EventHorizonConfig = toml::from_str(&saved).unwrap();
        assert_eq!(loaded.overlay.cursor, cfg.overlay.cursor);
    }
}
