use crate::privacy::Privacy;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use wallora_render::{Assets, Layers, gpu::Report};
use wallora_scene::Scene;

#[derive(Default)]
pub(crate) struct Engine {
    script_errors: BTreeMap<String, u64>,
    script_overflow: u64,
    refusals: BTreeSet<(String, String)>,
    skipped_effects: BTreeSet<(i64, String, usize, &'static str)>,
    ignored: BTreeSet<(usize, i64, String, &'static str)>,
    effect_passes: u64,
    effect_passes_skipped: u64,
    timing: Timing,
}

impl Engine {
    pub fn scripts(&mut self, privacy: &Privacy, errors: &[String]) {
        for error in errors {
            let text: String = privacy.scrub(error).chars().take(160).collect();
            if let Some(count) = self.script_errors.get_mut(&text) {
                *count += 1;
            } else if self.script_errors.len() < 512 {
                self.script_errors.insert(text, 1);
            } else {
                self.script_overflow += 1;
            }
        }
    }

    pub fn rendered(&mut self, privacy: &Privacy, report: &Report) {
        self.refusals.extend(
            report
                .shader_refusals
                .iter()
                .map(|(name, error)| (privacy.scrub(name), privacy.scrub(error))),
        );
        self.skipped_effects
            .extend(report.skipped_effects.iter().cloned());
        self.effect_passes += report.effect_passes as u64;
        self.effect_passes_skipped += report.effect_passes_skipped as u64;
    }

    pub fn layers(&mut self, scene: &Scene, layers: &Layers) {
        for &(index, reason) in &layers.ignored {
            let object = &scene.objects[index];
            self.ignored
                .insert((index, object.id, object.name.clone(), reason));
        }
    }

    pub fn frame(&mut self, now: Instant, cpu_ms: f64, gpu_ms: Option<f64>, live: bool) {
        self.timing.add(now, cpu_ms, gpu_ms, live);
    }

    pub fn value(&self, assets: &Assets, now: Instant, live: bool) -> Value {
        let resources = assets.resources();
        let shaders: Vec<_> = self
            .refusals
            .iter()
            .map(|(shader, error)| json!({"shader": shader, "error": error}))
            .collect();
        let resources: Vec<_> = resources
            .issues
            .iter()
            .map(|issue| json!({"kind": issue.kind, "name": issue.path, "reason": issue.reason}))
            .collect();
        let scripts: Vec<_> = self
            .script_errors
            .iter()
            .map(|(error, count)| json!({"error": error, "count": count}))
            .collect();
        let objects: Vec<_> = self.ignored.iter().map(|(index, id, name, reason)| json!({"index": index, "id": id, "name": name, "reason": reason})).collect();
        let passes: Vec<_> = self.skipped_effects.iter().map(|(id, effect, pass, reason)|
            json!({"id": id, "effect": effect, "pass": pass, "reason": reason})).collect();
        json!({
            "shader_refusals": shaders,
            "resource_issues": resources,
            "script_errors": scripts,
            "script_errors_over_limit": self.script_overflow,
            "ignored_objects": objects,
            "skipped_effect_passes": passes,
            "effect_passes": self.effect_passes,
            "effect_passes_skipped": self.effect_passes_skipped,
            "performance": self.timing.value(now, live),
        })
    }

    pub fn published(&mut self, now: Instant) {
        self.timing.published(now);
    }
}

#[derive(Default)]
struct Timing {
    from: Option<Instant>,
    frames: u64,
    cpu_ms: f64,
    gpu_frames: u64,
    gpu_ms: f64,
    previous: Option<Value>,
}

impl Timing {
    fn add(&mut self, now: Instant, cpu_ms: f64, gpu_ms: Option<f64>, live: bool) {
        let cpu = Duration::try_from_secs_f64(cpu_ms / 1000.0).unwrap_or_default();
        self.from.get_or_insert(if live {
            now
        } else {
            now.checked_sub(cpu).unwrap_or(now)
        });
        self.frames += 1;
        self.cpu_ms += cpu_ms;
        if let Some(gpu_ms) = gpu_ms {
            self.gpu_frames += 1;
            self.gpu_ms += gpu_ms;
        }
    }

    fn value(&self, now: Instant, live: bool) -> Value {
        if self.frames == 0
            && let Some(previous) = &self.previous
        {
            return previous.clone();
        }
        let seconds = self
            .from
            .map(|from| now.saturating_duration_since(from).as_secs_f64());
        let fps = if live && self.frames >= 2 {
            seconds
                .filter(|seconds| *seconds > 0.0)
                .map(|seconds| self.frames as f64 / seconds)
        } else {
            None
        };
        json!({
            "period_seconds": if live { seconds } else { None },
            "frames": self.frames,
            "gpu_samples": self.gpu_frames,
            "cpu_ms_per_frame": (self.frames > 0).then(|| self.cpu_ms / self.frames as f64),
            "gpu_ms_per_sample": (self.gpu_frames > 0).then(|| self.gpu_ms / self.gpu_frames as f64),
            "fps": fps,
        })
    }

    fn published(&mut self, now: Instant) {
        let previous = self.value(now, true);
        *self = Self {
            from: Some(now),
            previous: Some(previous),
            ..Self::default()
        };
    }
}
