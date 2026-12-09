//! Findings: the known causes of a wallpaper showing badly, spotted in the report itself.
//!
//! Each line names what was seen and what it usually means, so a report reader (or an agent) starts
//! from the likely cause instead of the raw data. Built from the report values only (already
//! scrubbed), so a saved report gets them too.

use serde_json::Value;

/// Lines shown at most per kind of finding (the rest are counted).
const PER_KIND: usize = 8;

pub(crate) fn findings(report: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let wallpaper = &report["wallpaper"];
    let engine = &report["engine"];
    let anchors = &report["anchors"];

    // Pictures the user must choose (day/night switchers…): a placeholder until then.
    if let Some(names) = wallpaper["pictures_to_choose"].as_array().filter(|a| !a.is_empty()) {
        let names: Vec<_> = names.iter().filter_map(Value::as_str).collect();
        out.push(format!(
            "Wants pictures chosen by the user ({}): until then it shows a plain background. Not a bug: wallpaper settings → « Image » → « Choisir… ».",
            names.join(", ")
        ));
    }

    // Textures.
    let mut videos = Vec::new();
    let mut still = Vec::new();
    if let Some(textures) = wallpaper["textures"].as_object() {
        for (path, t) in textures {
            let flags: Vec<_> = t["flags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let size = |key: &str| t[key].as_array().map(|s| format!("{}×{}", s[0], s[1])).unwrap_or_default();
            if flags.contains(&"video") {
                videos.push(format!("{path} ({})", size("image")));
            }
            // Particle sprite sheets normally have 0 s frames (the particle picks its frame).
            if flags.contains(&"animated") && t["seconds"].as_f64() == Some(0.0) && !path.contains("particle") {
                still.push(path.as_str());
            }
        }
    }
    let performance = &engine["performance"];
    let (fps, cpu, gpu) = (performance["fps"].as_f64(), performance["cpu_ms_per_frame"].as_f64(), performance["gpu_ms_per_sample"].as_f64());
    let measured = || match (fps, cpu) {
        (Some(fps), Some(cpu)) => format!(" Measured: {fps:.0} fps, {cpu:.1} ms of CPU per frame."),
        _ => String::new(),
    };
    if !videos.is_empty() {
        out.push(format!(
            "Video textures, decoded live (heavy above 2560 px or 60 fps): {}.{}",
            list(&videos),
            measured()
        ));
    }
    if !still.is_empty() {
        out.push(format!("Flagged animated but every frame lasts 0 s (shown as one whole picture): {}.", list(&still)));
    }

    // Speed (the players' own measure; offscreen reports have one frame only).
    let stale = report["measured_on_screens"].as_str().is_some_and(|m| m.contains("older build"));
    // Judged on 30 frames at least: the first ones carry the loading.
    let frames = performance["frames"].as_u64().unwrap_or(0);
    if performance["period_seconds"].is_number() && frames < 30 {
        out.push(format!("Speed not measured yet ({frames} frame(s), the loading included): apply the wallpaper for a minute, then make the report again."));
    } else if performance["period_seconds"].is_number() {
        let slow_fps = fps.is_some_and(|f| f < 30.0);
        let slow_cpu = cpu.is_some_and(|c| c > 16.0);
        let slow_gpu = gpu.is_some_and(|g| g > 16.0);
        if slow_fps || slow_cpu || slow_gpu {
            let side = match (slow_cpu, slow_gpu) {
                (true, false) => " CPU-bound (videos, scripts, particles).",
                (false, true) => " GPU-bound (effects, resolution, MSAA).",
                (true, true) => " Both CPU and GPU are busy.",
                _ => "",
            };
            out.push(format!(
                "Slow{}: {} fps, {} ms CPU per frame, {} ms GPU.{side}",
                if stale { " (measured with an older build)" } else { "" },
                fps.map_or("?".into(), |f| format!("{f:.0}")),
                cpu.map_or("?".into(), |c| format!("{c:.1}")),
                gpu.map_or("?".into(), |g| format!("{g:.1}"))
            ));
        }
    }

    // Layers: strong parallax, off-screen while visible.
    let parallax = anchors["camera_parallax"].as_f64();
    let mut deep = Vec::new();
    let mut off = Vec::new();
    for object in anchors["objects"].as_array().into_iter().flatten() {
        if object["visible"] != Value::Bool(true) {
            continue;
        }
        let name = label(object);
        let depth = object["parallax_depth"].as_array().into_iter().flatten().filter_map(Value::as_f64).fold(0.0_f64, |a, d| a.max(d.abs()));
        // Pointer offset × amount × depth: at 1 and above, a layer moves as far as the pointer does.
        if parallax.is_some_and(|amount| amount * depth >= 1.0) {
            deep.push(format!("{name} depth {depth}"));
        }
        let outputs = object["outputs"].as_array().map(Vec::as_slice).unwrap_or_default();
        let gone: Vec<_> = outputs
            .iter()
            .enumerate()
            .filter(|(_, o)| o["rect_px"].is_array() && o["clipped_rect_px"].is_null())
            .map(|(i, _)| (i + 1).to_string())
            .collect();
        if !gone.is_empty() {
            off.push(if gone.len() == outputs.len() { name } else { format!("{name} (screen {})", gone.join(", ")) });
        }
    }
    if !deep.is_empty() {
        out.push(format!(
            "Strong camera parallax (amount {:.2}): {}. Such layers move far with the pointer and can leave the screen; Wallora's formula is not confirmed for depths above 1.",
            parallax.unwrap_or_default(),
            list(&deep)
        ));
    }
    if !off.is_empty() {
        out.push(format!("Visible layers drawn entirely off screen: {}.", list(&off)));
    }

    // What the scene holds that Wallora does not play yet.
    let counts = &wallpaper["object_counts"];
    for (kind, what) in [("sound", "scene sounds are not played yet"), ("unknown", "objects of an unknown kind are skipped")] {
        if let Some(n) = counts[kind].as_u64().filter(|n| *n > 0) {
            out.push(format!("{n} {kind} object(s): {what}."));
        }
    }
    // Models are drawn in 3D scenes (perspective camera); flat scenes still leave them out.
    let undrawn_models = engine["ignored_objects"].as_array().into_iter().flatten().filter(|o| o["reason"] == "3D model not rendered").count();
    if undrawn_models > 0 {
        out.push(format!("{undrawn_models} model object(s): 3D models in flat (orthographic) scenes are not drawn yet."));
    } else if counts["model"].as_u64().is_some_and(|n| n > 0) {
        out.push("3D scene: support is partial (models, lights, shadows, particles in 3D) and was written without a real 3D wallpaper to check it, so the camera, lights or materials may be off. This report is exactly what helps make it work.".into());
    }

    // Engine problems.
    let count = |key: &str| engine[key].as_array().map_or(0, Vec::len);
    let scripts = engine["script_errors"].as_array().map(Vec::as_slice).unwrap_or_default();
    if !scripts.is_empty() {
        let syntax = scripts.iter().any(|e| e["error"].as_str().is_some_and(|e| e.contains("Unexpected") || e.contains("SyntaxError")));
        out.push(format!(
            "{} script error(s){}.",
            scripts.len(),
            if syntax { "; a syntax error is often a typo in the author's script, which Wallpaper Engine refuses too: compare with how the wallpaper looks there" } else { ": see ENGINE" }
        ));
    }
    for (key, what) in [
        ("resource_issues", "missing or unreadable file(s)"),
        ("shader_refusals", "shader(s) not translated: their layers fall back to plain drawing"),
        ("skipped_effect_passes", "effect pass(es) skipped"),
        ("ignored_objects", "object(s) ignored"),
    ] {
        let n = count(key);
        if n > 0 {
            out.push(format!("{n} {what}: see ENGINE."));
        }
    }
    if out.is_empty() {
        out.push("No known cause spotted: the screenshot and the description are the main clues.".into());
    }
    out
}

fn label(object: &Value) -> String {
    let name = object["name"].as_str().unwrap_or("");
    let kind = object["type"].as_str().unwrap_or("");
    if name.is_empty() { format!("#{} {kind}", object["id"]) } else { format!("#{} \"{name}\" {kind}", object["id"]) }
}

fn list(items: &[impl AsRef<str>]) -> String {
    let shown: Vec<_> = items.iter().take(PER_KIND).map(AsRef::as_ref).collect();
    let rest = items.len().saturating_sub(PER_KIND);
    if rest > 0 { format!("{} and {rest} more", shown.join("; ")) } else { shown.join("; ") }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn known_causes_are_spotted_from_the_report() {
        let report = json!({
            "wallpaper": {
                "pictures_to_choose": ["Day picture"],
                "textures": {
                    "materials/clip.tex": {"flags": ["video"], "image": [3000, 1800]},
                    "materials/bark.tex": {"flags": ["animated"], "seconds": 0.0},
                    "materials/particle/fire.tex": {"flags": ["animated"], "seconds": 0.0},
                },
                "object_counts": {"sound": 2},
            },
            "anchors": {"camera_parallax": 0.5, "objects": [
                {"id": 7, "name": "clock", "type": "text", "visible": true, "parallax_depth": [4.0, 4.0, 0.0],
                 "outputs": [{"rect_px": [3000.0, 10.0, 50.0, 20.0], "clipped_rect_px": null}]},
                {"id": 8, "name": "hidden", "type": "image", "visible": false, "parallax_depth": [9.0, 9.0, 0.0], "outputs": []},
            ]},
            "engine": {"performance": {"period_seconds": 60.0, "frames": 700, "fps": 12.0, "cpu_ms_per_frame": 70.0, "gpu_ms_per_sample": 5.0},
                       "script_errors": [{"error": "SyntaxError: Unexpected token '}'", "count": 1}]},
        });
        let all = super::findings(&report).join("\n");
        for expected in ["Day picture", "materials/clip.tex (3000×1800)", "materials/bark.tex", "CPU-bound", "#7 \"clock\" text depth 4", "off screen: #7", "2 sound object(s)", "author's script"] {
            assert!(all.contains(expected), "{expected} missing in:\n{all}");
        }
        assert!(!all.contains("hidden") && !all.contains("fire.tex"));
        let first = super::findings(&json!({"engine": {"performance": {"period_seconds": 0.0, "frames": 1, "cpu_ms_per_frame": 656.0}}})).join("\n");
        assert!(first.contains("not measured yet") && !first.contains("Slow"), "{first}");
        assert_eq!(super::findings(&json!({})), ["No known cause spotted: the screenshot and the description are the main clues."]);
    }
}
