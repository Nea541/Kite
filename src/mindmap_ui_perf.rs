//! UI-level Mindmap performance instrumentation.
//!
//! The renderer records the time from an input-driven invalidation until GPUI
//! finishes submitting the rendered frame. Samples stay bounded so a long
//! pan/zoom session cannot grow memory without limit.

use std::collections::VecDeque;

use serde_json::json;

pub const MINDMAP_UI_SAMPLE_LIMIT: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MindmapFrameInteraction {
    Pan,
    Zoom,
}

impl MindmapFrameInteraction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pan => "pan",
            Self::Zoom => "zoom",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MindmapRenderCounts {
    pub total_nodes: usize,
    pub unfolded_nodes: usize,
    pub rendered_nodes: usize,
    pub rendered_edges: usize,
    pub canvas_width: f32,
    pub canvas_height: f32,
    pub layout_width: f32,
    pub layout_height: f32,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MindmapFrameSample {
    pub interaction: MindmapFrameInteraction,
    pub total_ms: f64,
    pub input_to_render_start_ms: f64,
    pub render_build_ms: f64,
    pub render_cycle_ms: f64,
    pub counts: MindmapRenderCounts,
}

#[derive(Clone, Debug)]
pub struct MindmapUiMetrics {
    ready_ms: Option<f64>,
    ready_nodes: usize,
    ready_probe_scheduled: bool,
    last_counts: MindmapRenderCounts,
    samples: VecDeque<MindmapFrameSample>,
    trace_enabled: bool,
}

impl Default for MindmapUiMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl MindmapUiMetrics {
    pub fn new() -> Self {
        Self {
            ready_ms: None,
            ready_nodes: 0,
            ready_probe_scheduled: false,
            last_counts: MindmapRenderCounts::default(),
            samples: VecDeque::with_capacity(MINDMAP_UI_SAMPLE_LIMIT),
            trace_enabled: std::env::var_os("KITE_MINDMAP_PERF_TRACE").is_some(),
        }
    }

    pub fn ready_ms(&self) -> Option<f64> {
        self.ready_ms
    }

    pub fn last_counts(&self) -> MindmapRenderCounts {
        self.last_counts
    }

    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// Reserve the single next-frame probe used to measure open-to-interactive.
    pub fn schedule_ready_probe(&mut self) -> bool {
        if self.ready_ms.is_some() || self.ready_probe_scheduled {
            return false;
        }
        self.ready_probe_scheduled = true;
        true
    }

    pub fn mark_ready(&mut self, elapsed_ms: f64, total_nodes: usize) {
        if self.ready_ms.is_some() {
            return;
        }
        self.ready_ms = Some(elapsed_ms.max(0.0));
        self.ready_nodes = total_nodes;
        if self.trace_enabled {
            eprintln!(
                "{}",
                json!({
                    "event": "mindmap_ready",
                    "open_to_interactive_ms": self.ready_ms,
                    "total_nodes": self.ready_nodes,
                })
            );
        }
    }

    /// Record one completed interaction frame after GPUI has rendered it.
    pub fn record_frame(
        &mut self,
        interaction: MindmapFrameInteraction,
        total_ms: f64,
        input_to_render_start_ms: f64,
        render_build_ms: f64,
        render_cycle_ms: f64,
        counts: MindmapRenderCounts,
    ) {
        self.last_counts = counts;
        let sample = MindmapFrameSample {
            interaction,
            total_ms: total_ms.max(0.0),
            input_to_render_start_ms: input_to_render_start_ms.max(0.0),
            render_build_ms: render_build_ms.max(0.0),
            render_cycle_ms: render_cycle_ms.max(0.0),
            counts,
        };
        if self.samples.len() == MINDMAP_UI_SAMPLE_LIMIT {
            self.samples.pop_front();
        }
        if self.trace_enabled {
            eprintln!(
                "{}",
                json!({
                    "event": "mindmap_frame",
                    "interaction": sample.interaction.as_str(),
                    "total_ms": sample.total_ms,
                    "input_to_render_start_ms": sample.input_to_render_start_ms,
                    "render_build_ms": sample.render_build_ms,
                    "render_cycle_ms": sample.render_cycle_ms,
                    "rendered_nodes": sample.counts.rendered_nodes,
                    "rendered_edges": sample.counts.rendered_edges,
                    "unfolded_nodes": sample.counts.unfolded_nodes,
                    "total_nodes": sample.counts.total_nodes,
                    "canvas_width": sample.counts.canvas_width,
                    "canvas_height": sample.counts.canvas_height,
                    "layout_width": sample.counts.layout_width,
                    "layout_height": sample.counts.layout_height,
                    "zoom": sample.counts.zoom,
                    "pan_x": sample.counts.pan_x,
                    "pan_y": sample.counts.pan_y,
                })
            );
        }
        self.samples.push_back(sample);
    }

    pub fn observe_static_frame(&mut self, counts: MindmapRenderCounts) {
        self.last_counts = counts;
    }

    pub fn p95_ms(&self) -> Option<f64> {
        percentile(self.samples.iter().map(|sample| sample.total_ms), 0.95)
    }

    pub fn p95_ms_for(&self, interaction: MindmapFrameInteraction) -> Option<f64> {
        percentile(
            self.samples
                .iter()
                .filter(|sample| sample.interaction == interaction)
                .map(|sample| sample.total_ms),
            0.95,
        )
    }

    pub fn status_text(&self) -> String {
        let counts = self.last_counts;
        let ready = self
            .ready_ms
            .map(|value| format!("首帧 {value:.1}ms"))
            .unwrap_or_else(|| "首帧 …".to_string());
        let frame = self
            .p95_ms()
            .map(|value| format!("交互 p95 {value:.1}ms / {} 帧", self.samples.len()))
            .unwrap_or_else(|| "交互 p95 …".to_string());
        format!(
            "{ready} · 渲染 {}/{} 节点 · {} 连线 · {frame}",
            counts.rendered_nodes, counts.unfolded_nodes, counts.rendered_edges
        )
    }
}

pub fn percentile(values: impl IntoIterator<Item = f64>, quantile: f64) -> Option<f64> {
    let mut values = values
        .into_iter()
        .filter(|value| value.is_finite())
        .collect::<Vec<_>>();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let quantile = quantile.clamp(0.0, 1.0);
    let index = ((values.len() as f64 * quantile).ceil() as usize)
        .saturating_sub(1)
        .min(values.len() - 1);
    Some(values[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_uses_nearest_rank_and_ignores_non_finite_values() {
        assert_eq!(percentile([1.0, 2.0, 3.0, 4.0], 0.95), Some(4.0));
        assert_eq!(percentile([f64::NAN, 2.0, 1.0], 0.5), Some(1.0));
        assert_eq!(percentile([], 0.95), None);
    }

    #[test]
    fn samples_are_bounded_and_percentiles_are_stable() {
        let mut metrics = MindmapUiMetrics::new();
        for index in 0..(MINDMAP_UI_SAMPLE_LIMIT + 10) {
            metrics.record_frame(
                MindmapFrameInteraction::Pan,
                3.0,
                1.0,
                0.5,
                2.0,
                MindmapRenderCounts {
                    rendered_nodes: index,
                    ..MindmapRenderCounts::default()
                },
            );
        }
        assert_eq!(metrics.sample_count(), MINDMAP_UI_SAMPLE_LIMIT);
        assert_eq!(metrics.p95_ms(), Some(3.0));
    }
}
