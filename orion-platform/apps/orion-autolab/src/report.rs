//! What a run looks like on paper: CSV, a summary a person can read, the
//! notes drawn from the measurements, and the comparison of two runs.

use std::fmt::Write as _;

use orion_hw::{HardwareReport, feature_level_name, shader_model_name};
use orion_lab::{Outcome, Status};
use orion_profile::Verdict;

use crate::{Metric, Run};

fn number(value: f64) -> String {
    let magnitude = value.abs();
    if magnitude >= 1000.0 {
        format!("{value:.0}")
    } else if magnitude >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.3}")
    }
}

pub fn csv(summary: &[Metric]) -> String {
    let mut out = String::from("test,metric,unit,higher_is_better,runs,median,min,max,spread_percent\n");
    for m in summary {
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{:.2}",
            m.test, m.metric, m.unit, m.higher_is_better, m.runs, m.median, m.min, m.max, m.spread_percent
        );
    }
    out
}

pub fn verdict_text(verdict: &Verdict) -> String {
    let mut out = format!("profile {} on {}: {:?}\n", verdict.profile, verdict.adapter, verdict.status);
    for f in &verdict.findings {
        let _ = writeln!(out, "  {:<8} {:<24} {:<16} found {}", format!("{:?}", f.status), f.requirement, f.required, f.found);
    }
    if let Some(mb) = verdict.card_budget_mb {
        let _ = writeln!(out, "  card budget for this profile: {mb} MB");
    }
    out
}

fn metric<'a>(summary: &'a [Metric], test: &str, name: &str) -> Option<&'a Metric> {
    summary.iter().find(|m| m.test == test && m.metric == name)
}

/// Observations the measurements support. Each names its numbers.
pub fn notes(hardware: &HardwareReport, outcomes: &[Vec<Outcome>], summary: &[Metric]) -> Vec<String> {
    let mut notes = Vec::new();
    let mut failures: Vec<(&str, &str, usize)> = Vec::new();
    for outcome in outcomes.iter().flatten().filter(|o| o.status == Status::Failed) {
        match failures.iter_mut().find(|(id, detail, _)| *id == outcome.id && *detail == outcome.detail) {
            Some(entry) => entry.2 += 1,
            None => failures.push((&outcome.id, &outcome.detail, 1)),
        }
    }
    for (id, detail, times) in failures {
        notes.push(format!("FALLO en {id} ({times} de {} repeticiones): {detail}", outcomes.len()));
    }
    if let Some(m) = metric(summary, "cpu.scaling", "scaling_efficiency")
        && m.median < 60.0
    {
        notes.push(format!(
            "CPU: la eficiencia al usar todos los hilos es del {:.0} %. Con SMT es esperable quedar por debajo del 100 %; por debajo del 60 % conviene mirar temperatura, plan de energía o carga de fondo.",
            m.median
        ));
    }
    if let (Some(budget), Some(used)) = (metric(summary, "gpu.memory", "budget"), metric(summary, "gpu.memory", "in_use_before")) {
        let dedicated = hardware.primary_adapter().map_or(0, |a| a.dedicated_video_mb) as f64;
        if dedicated > 0.0 && budget.median < dedicated * 0.85 {
            notes.push(format!(
                "VRAM: el sistema ofrece {:.0} MiB de presupuesto sobre {:.0} MB dedicados. La diferencia no está disponible para una aplicación.",
                budget.median, dedicated
            ));
        }
        if used.median > 1024.0 {
            notes.push(format!(
                "VRAM: antes de empezar ya había {:.0} MiB en uso por esta aplicación o el escritorio; cerrar otras ventanas libera presupuesto.",
                used.median
            ));
        }
    }
    if let (Some(median), Some(max)) = (metric(summary, "shader.pso", "pipeline_cold_median"), metric(summary, "shader.pso", "pipeline_cold_max"))
        && max.median > median.median * 5.0
    {
        notes.push(format!(
            "Shaders: la creación en frío más lenta ({} ms) supera 5 veces la mediana ({} ms): hay picos de compilación en el driver.",
            number(max.median),
            number(median.median)
        ));
    }
    if let Some(m) = metric(summary, "shader.pso", "blob_speedup") {
        notes.push(format!(
            "Shaders: crear un pipeline desde su blob guardado es {} veces más rápido que en frío en esta máquina y driver.",
            number(m.median)
        ));
    }
    if let (Some(median), Some(p99)) = (metric(summary, "gpu.queue", "round_trip_median"), metric(summary, "gpu.queue", "round_trip_p99"))
        && p99.median > median.median * 10.0
    {
        notes.push(format!(
            "GPU: el p99 del ida y vuelta de la cola ({} us) supera 10 veces la mediana ({} us): la sincronización tiene cola larga.",
            number(p99.median),
            number(median.median)
        ));
    }
    for m in summary.iter().filter(|m| m.runs >= 3 && m.spread_percent > 25.0 && m.unit != "count") {
        notes.push(format!(
            "Ruido: {}/{} varía un {:.0} % entre repeticiones; una diferencia menor que eso no es atribuible a un cambio.",
            m.test, m.metric, m.spread_percent
        ));
    }
    notes
}

pub fn summary(run: &Run) -> String {
    let hw = &run.hardware;
    let mut out = String::from("# Orion Auto-Lab\n\n");
    let _ = writeln!(out, "Ejecución {} · {} repeticiones · orion-lab {}\n", run.started_unix, run.repeats, run.version);

    out.push_str("## Máquina\n\n");
    let _ = writeln!(out, "- Sistema: {} {}.{} build {}", hw.os.family, hw.os.major, hw.os.minor, hw.os.build);
    let _ = writeln!(out, "- CPU: {} ({} hilos; AVX2 {})", hw.cpu.brand, hw.cpu.logical_cores, if hw.cpu.avx2 { "sí" } else { "no" });
    let _ = writeln!(out, "- RAM: {} MB ({} MB libres al detectar)", hw.memory.physical_mb, hw.memory.physical_free_mb);
    for a in &hw.adapters {
        let _ = writeln!(
            out,
            "- Adaptador {}: {} [{:04x}:{:04x}] {} MB dedicados, driver {}{}",
            a.index,
            a.name,
            a.vendor_id,
            a.device_id,
            a.dedicated_video_mb,
            a.driver.as_deref().unwrap_or("no informado"),
            if a.software { " (software)" } else { "" }
        );
        if let Some(c) = &a.caps {
            let show = |v: Option<u32>, f: fn(u32) -> String| v.map_or_else(|| "sin respuesta".to_owned(), f);
            let yes = |v: Option<bool>| v.map_or("sin respuesta", |b| if b { "sí" } else { "no" });
            let plain = |v: u32| v.to_string();
            let _ = writeln!(
                out,
                "  - Feature level {}, shader model {}, binding tier {}, tiled tier {}",
                show(c.feature_level, feature_level_name),
                show(c.shader_model, shader_model_name),
                show(c.resource_binding_tier, plain),
                show(c.tiled_resources_tier, plain)
            );
            let _ = writeln!(
                out,
                "  - Wave ops {} (lanes {}–{}), mesh shaders tier {}, ray tracing tier {}, enhanced barriers {}",
                yes(c.wave_ops),
                show(c.wave_lane_min, plain),
                show(c.wave_lane_max, plain),
                show(c.mesh_shader_tier, plain),
                show(c.raytracing_tier, plain),
                yes(c.enhanced_barriers)
            );
        }
        if let Some(m) = a.local_memory {
            let _ = writeln!(out, "  - Presupuesto local {} MB, en uso {} MB", m.budget_mb, m.usage_mb);
        }
    }

    if let Some(verdict) = &run.profile {
        out.push_str("\n## Perfil\n\n```\n");
        out.push_str(&verdict_text(verdict));
        out.push_str("```\n");
    }

    out.push_str("\n## Pruebas\n\n| Prueba | Pasadas | Fallidas | Omitidas | Detalle |\n|---|---:|---:|---:|---|\n");
    let mut ids: Vec<&str> = Vec::new();
    for o in run.outcomes.iter().flatten() {
        if !ids.contains(&o.id.as_str()) {
            ids.push(&o.id);
        }
    }
    for id in ids {
        let of = |status| run.outcomes.iter().flatten().filter(|o| o.id == id && o.status == status).count();
        let detail = run.outcomes.iter().flatten().find(|o| o.id == id && !o.detail.is_empty()).map_or("", |o| o.detail.as_str());
        let _ = writeln!(out, "| {id} | {} | {} | {} | {detail} |", of(Status::Passed), of(Status::Failed), of(Status::Skipped));
    }

    out.push_str("\n## Mediciones\n\n| Prueba | Métrica | Mediana | Mínimo | Máximo | Unidad | Variación |\n|---|---|---:|---:|---:|---|---:|\n");
    for m in &run.summary {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {:.1} % |",
            m.test,
            m.metric,
            number(m.median),
            number(m.min),
            number(m.max),
            m.unit,
            m.spread_percent
        );
    }

    out.push_str("\n## Observaciones\n\n");
    if run.notes.is_empty() {
        out.push_str("Ninguna.\n");
    }
    for note in &run.notes {
        let _ = writeln!(out, "- {note}");
    }
    out.push_str("\n## Sin prueba todavía\n\n");
    for (area, why) in &run.pending {
        let _ = writeln!(out, "- {area:?}: {why}");
    }
    out
}

/// B against A. A change smaller than either run's own spread is noise.
pub fn comparison(a: &Run, b: &Run) -> String {
    let mut out = String::from("# Comparación de dos ejecuciones\n\n");
    let _ = writeln!(out, "A: ejecución {} ({} repeticiones) · B: ejecución {} ({} repeticiones)\n", a.started_unix, a.repeats, b.started_unix, b.repeats);
    let same_machine = a.hardware.cpu == b.hardware.cpu
        && a.hardware.adapters.iter().map(|x| (&x.name, &x.driver)).eq(b.hardware.adapters.iter().map(|x| (&x.name, &x.driver)));
    if !same_machine {
        out.push_str("**Aviso:** la CPU, los adaptadores o el driver no coinciden entre A y B; las diferencias no son atribuibles a un cambio de software.\n\n");
    }
    out.push_str("| Prueba | Métrica | A | B | Cambio | Lectura |\n|---|---|---:|---:|---:|---|\n");
    for ma in &a.summary {
        let Some(mb) = b.summary.iter().find(|m| m.test == ma.test && m.metric == ma.metric) else {
            let _ = writeln!(out, "| {} | {} | {} | — | — | no medida en B |", ma.test, ma.metric, number(ma.median));
            continue;
        };
        if ma.median.abs() <= f64::EPSILON {
            let _ = writeln!(out, "| {} | {} | {} | {} | — | sin base |", ma.test, ma.metric, number(ma.median), number(mb.median));
            continue;
        }
        let change = (mb.median - ma.median) / ma.median.abs() * 100.0;
        let noise = ma.spread_percent.max(mb.spread_percent);
        let reading = if ma.unit == "count" && change == 0.0 {
            "igual"
        } else if change.abs() <= noise || change.abs() < 1.0 {
            "dentro del ruido"
        } else if (change > 0.0) == ma.higher_is_better {
            "mejor"
        } else {
            "peor"
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {change:+.1} % | {reading} (ruido {noise:.1} %) |",
            ma.test,
            ma.metric,
            number(ma.median),
            number(mb.median)
        );
    }
    for mb in b.summary.iter().filter(|mb| !a.summary.iter().any(|ma| ma.test == mb.test && ma.metric == mb.metric)) {
        let _ = writeln!(out, "| {} | {} | — | {} | — | no medida en A |", mb.test, mb.metric, number(mb.median));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(values: &[(&str, &str, f64, f64, bool)]) -> Run {
        Run {
            schema: crate::SCHEMA,
            version: "t".into(),
            started_unix: 1,
            repeats: 3,
            hardware: HardwareReport::default(),
            profile: None,
            outcomes: Vec::new(),
            summary: values
                .iter()
                .map(|&(test, metric, median, spread, up)| Metric {
                    test: test.into(),
                    metric: metric.into(),
                    unit: "ms".into(),
                    higher_is_better: up,
                    runs: 3,
                    median,
                    min: median,
                    max: median,
                    spread_percent: spread,
                })
                .collect(),
            notes: Vec::new(),
            pending: Vec::new(),
        }
    }

    #[test]
    fn a_change_inside_the_spread_is_called_noise() {
        let a = run(&[("t", "fast", 100.0, 10.0, true), ("t", "slow", 100.0, 2.0, false), ("t", "gone", 1.0, 0.0, true)]);
        let b = run(&[("t", "fast", 105.0, 3.0, true), ("t", "slow", 80.0, 2.0, false), ("t", "new", 1.0, 0.0, true)]);
        let text = comparison(&a, &b);
        let line = |name: &str| text.lines().find(|l| l.contains(&format!("| {name} |"))).unwrap().to_owned();
        assert!(line("fast").contains("dentro del ruido"));
        assert!(line("slow").contains("-20.0 %") && line("slow").contains("mejor"));
        assert!(line("gone").contains("no medida en B"));
        assert!(line("new").contains("no medida en A"));
    }

    #[test]
    fn worse_is_said_plainly_in_both_directions() {
        let a = run(&[("t", "up", 100.0, 1.0, true), ("t", "down", 100.0, 1.0, false)]);
        let b = run(&[("t", "up", 50.0, 1.0, true), ("t", "down", 150.0, 1.0, false)]);
        let text = comparison(&a, &b);
        assert_eq!(text.matches("peor").count(), 2);
    }

    #[test]
    fn csv_has_one_line_per_metric_and_a_header() {
        let text = csv(&run(&[("t", "a", 1.5, 0.0, true), ("t", "b", 2.0, 0.0, false)]).summary);
        assert_eq!(text.lines().count(), 3);
        assert!(text.starts_with("test,metric,unit"));
        assert!(text.contains("t,a,ms,true,3,1.5,1.5,1.5,0.00"));
    }

    #[test]
    fn a_failure_becomes_a_note_with_its_count() {
        let failed = |detail: &str| Outcome {
            id: "memory.host".into(),
            area: orion_lab::Area::Memory,
            status: Status::Failed,
            detail: detail.into(),
            seconds: 1.0,
            measurements: Vec::new(),
        };
        let outcomes = vec![vec![failed("bad words")], vec![failed("bad words")]];
        let notes = notes(&HardwareReport::default(), &outcomes, &[]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("memory.host") && notes[0].contains("2 de 2") && notes[0].contains("bad words"));
    }
}
