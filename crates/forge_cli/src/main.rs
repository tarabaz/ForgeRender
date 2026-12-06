//! `forgerender-cli`: rendering headless e benchmark riproducibili.
//!
//! ```text
//! forgerender-cli info
//! forgerender-cli render [--project F | --mesh F | --test-scene] [--out F.png]
//!                        [--spp N] [--width W] [--height H] [--threads T] [--bounces B]
//! forgerender-cli bench  [--spp N] [--width W] [--height H] [--threads 1,2,4,...] [--json F]
//! ```

use anyhow::{bail, Context};
use forge_import::ImportOptions;
use forge_render_core::{RenderBackend, RenderScene, RenderSession, RenderSettings, SessionState};
use forge_render_cpu::CpuBackend;
use forge_scene::{OrbitController, Scene};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Args(Vec<String>);

impl Args {
    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .position(|a| a == name)
            .and_then(|i| self.0.get(i + 1))
            .map(|s| s.as_str())
    }
    fn parse<T: std::str::FromStr>(&self, name: &str) -> anyhow::Result<Option<T>> {
        match self.value(name) {
            None => Ok(None),
            Some(v) => v
                .parse()
                .map(Some)
                .map_err(|_| anyhow::anyhow!("valore non valido per {name}: {v}")),
        }
    }
}

fn main() -> anyhow::Result<()> {
    forge_telemetry::init_logging();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = argv.first().cloned() else {
        print_help();
        return Ok(());
    };
    let args = Args(argv[1..].to_vec());
    match cmd.as_str() {
        "info" => {
            println!("{}", forge_telemetry::SystemInfo::detect().summary());
            Ok(())
        }
        "render" => render(&args),
        "bench" => bench(&args),
        "libreria" => library(&args),
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        other => bail!("comando sconosciuto: {other} (usa --help)"),
    }
}

fn print_help() {
    println!(
        "ForgeRender CLI {}\n\n\
         Comandi:\n  \
         info                       informazioni hardware rilevate\n  \
         render [opzioni]           rendering headless verso PNG\n    \
             --project F.frproject | --mesh F.obj/.stl/.step/.glb/.blend | --test-scene (default)\n    \
             --out F.png  --spp N  --width W  --height H  --threads T  --bounces B  --backend cpu|gpu\n    \
             --unit mm|cm|m|in  (per --mesh, default mm)  --quiet  --seed N\n    \
             --noise-threshold T (campionamento adattivo, es. 0.01; --spp resta il massimo)  --adaptive-min N\n    \
             --adaptive-map F.png (mappa dei campioni per pixel, PNG a 16 bit con i conteggi esatti)\n    \
             --hdri F.hdr|F.exr  --hdri-strength S  --hdri-rotation GRADI\n    \
             --denoise off|finale  --denoise-quality veloce|bilanciata|alta  --cuda  --denoise-strength 0..1\n    \
             --style fotorealistico|fumetto|tecnico  --mono  --outlines  --outline-clean PX  --background R,G,B\n    \
             --tilt CENTRO,LARGHEZZA,TRANSIZIONE  --tilt-angle GRADI  --tilt-blur PERCENTUALE\n    \
             --dust  --dust-shadows  --dust-box\n    \
             --haze nebbia-bassa|gas|fumo|strati|riccioli  --haze-density D  --haze-quality 1..4\n    \
             --haze-clumping 0..2  --haze-top METRI  --haze-bottom METRI\n    \
             --smoke 0..5|NOME (preset del fumo volumetrico)  --smoke-y Y  --smoke-scale F\n    \
             --smoke-quality 1..4  --smoke-density D\n  \
         bench [opzioni]            benchmark della scena di test con diversi numeri di thread\n    \
             --spp N (default 16)  --width W  --height H  --threads 1,2,4  --json F\n  \
         libreria elenco            materiali e HDRI della libreria\n  \
         libreria importa P [P…]    importa cartelle di mappe o zip come materiali  [--dimensione METRI]\n  \
         libreria scarica-tutto     scarica i cataloghi completi di ambientCG e Poly Haven nella libreria\n    \
             --fonte ambientcg|polyhaven|tutte (default tutte)  --tipo materiali|hdri|tutto (default materiali)\n    \
             --risoluzione 1K|2K|4K|8K (default 1K)  --filtro TESTO  --max N  --aggiorna-catalogo\n    \
             --solo-elenco (conta e stima lo spazio senza scaricare). Già scaricati: saltati, tranne quelli\n    \
             con mappe nello slot sbagliato (riscaricati e sostituiti); si può interrompere e riprendere\n  \
         libreria importa-polyhaven CARTELLA   importa i materiali scaricati con lo script\n    \
             tools/material-library-polyhaven (solo le cartelle con material.json, cioè complete)\n    \
             --max N  --sposta (sposta i file invece di copiarli; stesso disco)  --solo-elenco\n    \
             Nella libreria vanno solo le mappe usate, il .mtlx e polyhaven_manifest.json; il resto resta\n    \
             nei download (non si cancella niente). Già in libreria: saltati.\n  \
         libreria aggiorna-categorie   aggiunge categorie e tag dei cataloghi ai materiali scaricati che\n    \
             non li hanno  [--aggiorna-catalogo]\n  \
         libreria importa-blenderkit CARTELLA   importa i materiali BlenderKit scaricati (cartelle con il\n    \
             .blend, es. blenderkit_data\\materials): mappe impacchettate e valori dei nodi, senza Blender.\n    \
             Solo uso personale (licenza Royalty Free). Già importati: saltati.  --solo-elenco\n  \
         libreria importa-artcraft CARTELLA   importa i materiali esportati da MaterialCraft e TextureCraft\n    \
             (ArtCraft): mappe dei preset, mappe impacchettate, .mtlx OpenPBR; un materiale per set di\n    \
             texture.  --dimensione METRI  --normal auto|gl|dx (default auto)  --solo-elenco\n  \
         Per tutti i comandi libreria: --libreria CARTELLA (radice della libreria; FORGE_LIBRARY_DIR ha la precedenza)",
        env!("CARGO_PKG_VERSION")
    );
}

/// Unisce `patch` in `base`: gli oggetti campo per campo, il resto (numeri, testi, elenchi)
/// sostituito.
fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) => merge_json(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// `value` con i campi di `patch` sopra.
fn patched<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T, patch: &serde_json::Value) -> anyhow::Result<T> {
    let mut v = serde_json::to_value(value)?;
    merge_json(&mut v, patch);
    Ok(serde_json::from_value(v)?)
}

/// `--patch F.json`: prove senza ricompilare. Chiavi ammesse: `camera`, `environment`,
/// `settings` (uniti ai valori attuali), `lights` (elenco che sostituisce le luci; ogni luce
/// sopra una luce puntiforme di serie), `smokes` (elenco di nubi che si aggiungono; ognuna sopra
/// il preset `preset`, nome o parte del nome, o sopra la nube di serie).
fn apply_patch(scene: &mut Scene, settings: &mut RenderSettings, path: &std::path::Path) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(path).with_context(|| format!("lettura di {}", path.display()))?;
    let j: serde_json::Value = serde_json::from_str(&text).with_context(|| format!("JSON non valido: {}", path.display()))?;
    if let Some(c) = j.get("camera") {
        scene.camera = patched(&scene.camera, c)?;
    }
    if let Some(e) = j.get("environment") {
        // Un tipo d'ambiente diverso non si unisce a quello di prima: si sostituisce.
        scene.environment = serde_json::from_value(e.clone())?;
    }
    if let Some(s) = j.get("settings") {
        *settings = patched(settings, s)?;
    }
    // "materials": { "id del materiale": { campi } }: unisce i campi al materiale con quell'id.
    if let Some(serde_json::Value::Object(ms)) = j.get("materials") {
        for (id, m) in ms {
            let cur = scene
                .materials
                .get(&forge_scene::MaterialId::new(id.clone()))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("--patch: materiale sconosciuto «{id}»"))?;
            scene.materials.upsert(patched(&cur, m)?);
        }
    }
    // "timeline": animazione; si applica all'istante `time` (come il cursore nel programma).
    if let Some(t) = j.get("timeline") {
        let mut tl = patched(&scene.timeline, t)?;
        tl.adopt_effects(scene);
        tl.apply(scene);
        scene.timeline = tl;
    }
    if let Some(d) = j.get("dust") {
        scene.haze_dust = patched(&scene.haze_dust, d)?;
        scene.sync_effects();
    }
    if let Some(serde_json::Value::Array(ls)) = j.get("lights") {
        scene.lights = ls
            .iter()
            .map(|l| patched(&forge_scene::Light::point("Luce", forge_math::Vec3::ZERO, 1.0), l))
            .collect::<anyhow::Result<_>>()?;
    }
    if let Some(serde_json::Value::Array(ss)) = j.get("smokes") {
        for s in ss {
            let base = match s.get("preset").and_then(|p| p.as_str()) {
                Some(k) => {
                    let k = k.to_lowercase();
                    let p = forge_scene::SMOKE_PRESETS
                        .iter()
                        .find(|p| p.name.to_lowercase().contains(&k))
                        .ok_or_else(|| anyhow::anyhow!("--patch: preset del fumo sconosciuto «{k}»"))?;
                    (p.make)()
                }
                None => forge_scene::SmokeCloud::default(),
            };
            let mut s = s.clone();
            if let Some(o) = s.as_object_mut() {
                o.remove("preset");
            }
            let mut cloud: forge_scene::SmokeCloud = patched(&base, &s)?;
            cloud.n = scene.smokes.iter().map(|c| c.n).max().unwrap_or(0) + 1;
            scene.smokes.push(cloud);
        }
    }
    Ok(())
}

fn load_scene(args: &Args) -> anyhow::Result<(Scene, RenderSettings)> {
    if let Some(p) = args.value("--project") {
        let l = forge_project::load(&PathBuf::from(p))?;
        for m in &l.report.missing_sources {
            tracing::warn!("file non trovato: modello {}", m.display());
        }
        for w in &l.report.warnings {
            tracing::warn!("{w}");
        }
        return Ok((l.scene, l.settings));
    }
    if let Some(p) = args.value("--mesh") {
        let mut scene = Scene::default();
        let mut opts = ImportOptions::default();
        if let Some(u) = args.value("--unit") {
            opts.unit = match u {
                "mm" => forge_scene::LengthUnit::Millimeter,
                "cm" => forge_scene::LengthUnit::Centimeter,
                "m" => forge_scene::LengthUnit::Meter,
                "in" => forge_scene::LengthUnit::Inch,
                _ => bail!("unità non valida: {u}"),
            };
        }
        let r = forge_import::import_file(&mut scene, &PathBuf::from(p), &opts)?;
        let b = scene.bounds_of(r.root);
        match r.camera {
            Some(cam) => scene.camera = cam,
            None => {
                let mut orbit = OrbitController::from_camera(&scene.camera);
                orbit.yaw = 0.6;
                orbit.pitch = 0.35;
                orbit.frame(&b);
                scene.camera = orbit.camera();
            }
        }
        scene.lights = if r.lights.is_empty() {
            forge_scene::light::preset("studio", b.center(), b.radius()).unwrap_or_default()
        } else {
            r.lights
        };
        return Ok((scene, RenderSettings::default()));
    }
    Ok((Scene::test_scene(), RenderSettings::default()))
}

fn render(args: &Args) -> anyhow::Result<()> {
    let (mut scene, mut settings) = load_scene(args)?;
    if let Some(p) = args.value("--hdri") {
        scene.environment = forge_scene::Environment::Hdri {
            path: PathBuf::from(p),
            strength: args.parse("--hdri-strength")?.unwrap_or(1.0),
            rotation_deg: args.parse("--hdri-rotation")?.unwrap_or(0.0),
        };
    }
    if let Some(v) = args.parse("--spp")? {
        settings.target_samples = v;
    }
    if let Some(v) = args.parse("--width")? {
        settings.width = v;
    }
    if let Some(v) = args.parse("--height")? {
        settings.height = v;
    }
    if let Some(v) = args.parse("--threads")? {
        settings.threads = v;
    }
    if let Some(v) = args.parse("--bounces")? {
        settings.max_bounces = v;
    }
    if let Some(v) = args.parse("--seed")? {
        settings.seed = v;
    }
    if let Some(v) = args.parse("--noise-threshold")? {
        settings.noise_threshold = v;
    }
    if let Some(v) = args.parse("--adaptive-min")? {
        settings.adaptive_min_samples = v;
    }
    if settings.target_samples == 0 {
        bail!("--spp deve essere > 0 per il rendering da riga di comando");
    }
    if let Some(m) = args.value("--denoise") {
        settings.denoise.mode = match m {
            "off" | "no" => forge_render_core::DenoiseMode::Off,
            "finale" | "final" => forge_render_core::DenoiseMode::Final,
            _ => bail!("--denoise: valori ammessi off|finale"),
        };
    }
    if let Some(q) = args.value("--denoise-quality") {
        settings.denoise.quality = parse_quality(q)?;
    }
    // Sulla CLI CUDA si attiva solo se richiesto esplicitamente (la creazione del dispositivo richiede tempo).
    settings.denoise.use_cuda = args.flag("--cuda");
    if let Some(v) = args.parse("--denoise-strength")? {
        settings.denoise.strength = v;
    }
    if let Some(s) = args.value("--style") {
        settings.style = match s {
            "fotorealistico" | "photoreal" => forge_render_core::RenderStyle::Photoreal,
            "fumetto" | "toon" => forge_render_core::RenderStyle::Toon,
            "tecnico" | "technical" => forge_render_core::RenderStyle::Technical,
            _ => bail!("--style: valori ammessi fotorealistico|fumetto|tecnico"),
        };
    }
    if args.flag("--outlines") {
        settings.outlines.enabled = true;
    }
    settings.style_mono = args.flag("--mono");
    // Tilt-shift: --tilt CENTRO,LARGHEZZA,TRANSIZIONE (frazioni dell'altezza), --tilt-angle GRADI,
    // --tilt-blur PERCENTUALE.
    if let Some(v) = args.value("--tilt") {
        let p: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        anyhow::ensure!(p.len() == 3, "--tilt: serve CENTRO,LARGHEZZA,TRANSIZIONE");
        settings.tilt_shift.enabled = true;
        settings.tilt_shift.center = p[0];
        settings.tilt_shift.width = p[1];
        settings.tilt_shift.transition_a = p[2];
        settings.tilt_shift.transition_b = p[2];
    }
    if let Some(v) = args.parse("--tilt-angle")? {
        settings.tilt_shift.angle_deg = v;
    }
    if let Some(v) = args.parse::<f32>("--tilt-blur")? {
        settings.tilt_shift.blur = v / 100.0;
    }
    if let Some(v) = args.parse("--outline-clean")? {
        settings.outlines.min_length_px = v;
    }
    if let Some(v) = args.value("--background") {
        let c: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        anyhow::ensure!(c.len() == 3, "--background: serve R,G,B (0–1)");
        settings.background = Some([c[0], c[1], c[2]]);
    }
    if let Some(k) = args.value("--haze") {
        use forge_scene::HazeKind;
        let kind = match k {
            "nebbia-bassa" | "low-fog" => HazeKind::Ambient,
            "gas" => HazeKind::GasClouds,
            "fumo" | "smoke" => HazeKind::ToxicFloor,
            "strati" | "layers" => HazeKind::Layers,
            "riccioli" | "curls" => HazeKind::Billows,
            _ => bail!("--haze: valori ammessi nebbia-bassa|gas|fumo|strati|riccioli"),
        };
        let seed = scene.haze.seed;
        scene.haze = forge_scene::Haze::of_kind(kind);
        scene.haze.seed = seed;
    }
    if let Some(v) = args.parse("--haze-density")? {
        scene.haze.density = v;
    }
    if let Some(v) = args.parse("--haze-quality")? {
        scene.haze.quality = v;
    }
    if let Some(v) = args.parse("--haze-clumping")? {
        scene.haze.clumping = v;
    }
    if let Some(v) = args.parse("--haze-top")? {
        scene.haze.top_height = v;
    }
    // Prove della foschia: ambiente quasi spento e una spot dall'alto a sinistra sul centro.
    if args.flag("--dark") {
        match &mut scene.environment {
            forge_scene::Environment::Uniform { strength, .. }
            | forge_scene::Environment::Gradient { strength, .. }
            | forge_scene::Environment::Hdri { strength, .. } => *strength *= 0.03,
        }
        for l in &mut scene.lights {
            l.intensity *= 0.05;
        }
    }
    if args.flag("--spot") {
        let target = scene.bounds().center();
        scene.lights.push(forge_scene::Light {
            kind: forge_scene::LightKind::Spot {
                inner_angle_deg: 8.0,
                outer_angle_deg: 14.0,
            },
            target,
            ..forge_scene::Light::point("Spot di prova", target + forge_math::Vec3::new(-1.2, 2.2, 0.6), 40.0)
        });
    }
    if let Some(v) = args.parse("--haze-bottom")? {
        scene.haze.bottom_height = v;
    }
    // Prove del fumo volumetrico: preset (numero o parte del nome) con il fondo del riquadro al
    // centro della scena, o all'altezza `--smoke-y`; `--smoke-scale` ridimensiona il riquadro.
    if let Some(k) = args.value("--smoke") {
        let preset = k
            .parse::<usize>()
            .ok()
            .and_then(|i| forge_scene::SMOKE_PRESETS.get(i))
            .or_else(|| {
                let k = k.to_lowercase();
                forge_scene::SMOKE_PRESETS.iter().find(|p| p.name.to_lowercase().contains(&k))
            })
            .ok_or_else(|| anyhow::anyhow!("--smoke: preset sconosciuto «{k}»"))?;
        let mut s = (preset.make)();
        if let Some(f) = args.parse::<f32>("--smoke-scale")? {
            s.size *= f;
            s.detail_scale *= f;
        }
        let c = scene.bounds().center();
        let y = args.parse::<f32>("--smoke-y")?.unwrap_or(c.y);
        // `--smoke-at X,Z`: posizione in pianta del fondo del riquadro (di serie il centro della scena).
        let (x, z) = match args.value("--smoke-at") {
            Some(v) => {
                let p: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
                anyhow::ensure!(p.len() == 2, "--smoke-at: serve X,Z");
                (p[0], p[1])
            }
            None => (c.x, c.z),
        };
        s.center = forge_math::Vec3::new(x, y + s.size.y * 0.5, z);
        if let Some(v) = args.parse("--smoke-quality")? {
            s.quality = v;
        }
        if let Some(v) = args.parse("--smoke-density")? {
            s.density = v;
        }
        scene.smokes.push(s);
    }
    if args.flag("--dust") {
        scene.haze_dust.enabled = true;
        if let Some(v) = args.parse("--dust-size")? {
            scene.haze_dust.size_mm = v;
        }
        if let Some(v) = args.parse("--dust-amount")? {
            scene.haze_dust.per_m3 = v;
        }
        scene.haze_dust.shadows = args.flag("--dust-shadows");
        if args.flag("--dust-box") {
            scene.haze_dust.region = Some(scene.default_dust_region());
        }
        scene.sync_effects();
    }
    if let Some(p) = args.value("--patch") {
        apply_patch(&mut scene, &mut settings, &PathBuf::from(p))?;
    }
    let out = PathBuf::from(args.value("--out").unwrap_or("render.png"));
    let t_compile = Instant::now();
    let rs = Arc::new(RenderScene::compile(&scene));
    let compile = t_compile.elapsed();
    if let Some(b) = args.value("--backend") {
        settings.backend = match b {
            "gpu" => forge_render_core::BackendKind::Gpu,
            "cpu" => forge_render_core::BackendKind::Cpu,
            _ => bail!("backend non valido: {b} (cpu|gpu)"),
        };
    }
    // GPU di base; se non c'è (o non parte) si prosegue sulla CPU invece di fermarsi.
    let backend: Box<dyn RenderBackend> = match settings.backend {
        forge_render_core::BackendKind::Gpu => match forge_render_gpu::GpuBackend::new() {
            Ok(g) => Box::new(g),
            Err(e) => {
                eprintln!("GPU non disponibile, il rendering prosegue sulla CPU: {e:#}");
                settings.backend = forge_render_core::BackendKind::Cpu;
                Box::new(CpuBackend::from_settings(&settings)?)
            }
        },
        forge_render_core::BackendKind::Cpu => Box::new(CpuBackend::from_settings(&settings)?),
    };
    let session = RenderSession::new();
    if settings.denoise.mode != forge_render_core::DenoiseMode::Off {
        match forge_denoise::OidnDenoiser::load() {
            Ok(d) => session.set_denoiser(Some(Box::new(d))),
            Err(e) => eprintln!("riduzione del rumore non disponibile: {e:#}"),
        }
    }
    let job = session.start(rs.clone(), settings.clone(), backend);
    let mut last_print = Instant::now();
    let p = loop {
        let p = session.progress();
        if p.job_id == job && !matches!(p.state, SessionState::Rendering | SessionState::Idle) {
            break p;
        }
        if !args.flag("--quiet") && last_print.elapsed() > Duration::from_secs(1) {
            eprintln!("  {}/{} campioni, {:.1} s", p.samples, p.target, p.elapsed.as_secs_f64());
            last_print = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if let SessionState::Failed(e) = &p.state {
        bail!("rendering fallito: {e}");
    }
    let frame = session.latest_frame().context("nessun frame prodotto")?;
    forge_image_io::save_frame_png(&out, &frame, settings.tone_mapping, settings.exposure_ev, settings.denoise.strength)?;
    if !p.denoiser.is_empty() {
        println!("riduzione del rumore: {}", p.denoiser);
    }
    println!(
        "{}x{} | {} campioni | {} triangoli | compilazione scena {:.0} ms | rendering {:.2} s | {:.1} ms/passata | {:.2} Mcampioni/s | {} | -> {}",
        p.width,
        p.height,
        p.samples,
        rs.triangle_count(),
        compile.as_secs_f64() * 1e3,
        p.elapsed.as_secs_f64(),
        p.avg_pass().as_secs_f64() * 1e3,
        p.msamples_per_sec(),
        p.device,
        out.display()
    );
    if settings.noise_threshold > 0.0 && p.width > 0 && p.height > 0 {
        let px = p.width as f64 * p.height as f64;
        println!(
            "campionamento adattivo: soglia {} | campioni per pixel: media {:.1}, massimo {} | {} campioni in totale",
            settings.noise_threshold,
            p.pixel_samples as f64 / px,
            p.samples,
            p.pixel_samples
        );
        if let Some(d) = &frame.adaptive {
            if let Some(f) = d.b_fraction {
                println!(
                    "metà B (stima dell'errore): n_B/n media {:.3}, min {:.3}, max {:.3} su {} pixel",
                    f.mean, f.min, f.max, f.pixels
                );
            }
            if let Some(map) = args.value("--adaptive-map") {
                let px: Vec<u16> = d.counts.iter().map(|&c| c.min(u16::MAX as u32) as u16).collect();
                let img = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(frame.width, frame.height, px)
                    .context("mappa dei campioni di dimensione errata")?;
                img.save(map).with_context(|| format!("salvataggio di {map}"))?;
                println!("mappa dei campioni per pixel -> {map}");
            }
        }
    } else if args.value("--adaptive-map").is_some() {
        eprintln!("--adaptive-map ignorato: serve --noise-threshold > 0");
    }
    Ok(())
}

fn bench(args: &Args) -> anyhow::Result<()> {
    let spp: u32 = args.parse("--spp")?.unwrap_or(16);
    let width: u32 = args.parse("--width")?.unwrap_or(640);
    let height: u32 = args.parse("--height")?.unwrap_or(360);
    let max_threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let threads: Vec<usize> = match args.value("--threads") {
        Some(list) => list
            .split(',')
            .map(|t| t.trim().parse())
            .collect::<Result<_, _>>()
            .context("--threads")?,
        None => {
            let mut v = vec![1];
            while *v.last().unwrap() * 2 < max_threads {
                v.push(v.last().unwrap() * 2);
            }
            v.push(max_threads);
            v.dedup();
            v
        }
    };
    let sys = forge_telemetry::SystemInfo::detect();
    println!("{}", sys.summary());
    let scene = Scene::test_scene();
    let t = Instant::now();
    let rs = RenderScene::compile(&scene);
    let compile_ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "Scena di test: {} triangoli, compilazione+BVH {:.1} ms",
        rs.triangle_count(),
        compile_ms
    );
    println!("Risoluzione {width}x{height}, {spp} campioni/pixel\n");
    println!(
        "{:>8} {:>12} {:>14} {:>14} {:>10}",
        "thread", "tempo (s)", "ms/passata", "Mcampioni/s", "speedup"
    );
    let settings = RenderSettings {
        width,
        height,
        target_samples: spp,
        ..Default::default()
    };
    let mut results = Vec::new();
    let mut base = None;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for &t in &threads {
        let mut be = CpuBackend::new(t)?;
        let mut pass = vec![[0.0f32; 3]; (width * height) as usize];
        // Passata di riscaldamento (cache, pagine di memoria, avvio thread).
        be.render_pass(&rs, &settings, 0, 1, &mut pass, &cancel)?;
        let t0 = Instant::now();
        for s in 0..spp {
            be.render_pass(&rs, &settings, s, 1, &mut pass, &cancel)?;
        }
        let secs = t0.elapsed().as_secs_f64();
        let ms = secs * 1e3 / spp as f64;
        let msps = (width as f64 * height as f64 * spp as f64) / secs / 1e6;
        let speedup = base.map(|b: f64| b / secs).unwrap_or(1.0);
        if base.is_none() {
            base = Some(secs);
        }
        println!("{t:>8} {secs:>12.3} {ms:>14.2} {msps:>14.3} {speedup:>9.2}x");
        results.push(serde_json::json!({"threads": t, "seconds": secs, "ms_per_pass": ms, "msamples_per_sec": msps, "speedup": speedup}));
    }
    // GPU: passate adattive con più campioni per pixel.
    match forge_render_gpu::GpuBackend::new() {
        Ok(mut g) => {
            let name = g.info().name.clone();
            let mut pass = vec![[0.0f32; 3]; (width * height) as usize];
            g.render_pass(&rs, &settings, 0, 1, &mut pass, &cancel)?; // riscaldamento (caricamento scena)
            let t0 = Instant::now();
            let mut done = 0;
            while done < spp {
                done += g.render_pass(&rs, &settings, done, spp - done, &mut pass, &cancel)?;
            }
            let secs = t0.elapsed().as_secs_f64();
            let msps = (width as f64 * height as f64 * spp as f64) / secs / 1e6;
            let speedup = base.map(|b: f64| b / secs).unwrap_or(1.0);
            println!(
                "{:>8} {secs:>12.3} {:>14.2} {msps:>14.3} {speedup:>9.2}x   ({name})",
                "GPU",
                secs * 1e3 / spp as f64
            );
            results.push(serde_json::json!({"device": "gpu", "name": name, "seconds": secs, "msamples_per_sec": msps, "speedup": speedup}));
        }
        Err(e) => println!("GPU: non disponibile ({e})"),
    }
    // Riduzione del rumore: tempo del filtro alla risoluzione del benchmark.
    match forge_denoise::OidnDenoiser::load() {
        Ok(mut d) => {
            let img = vec![[0.5f32; 3]; (width * height) as usize];
            let guides = forge_render_cpu::render_guides(&rs, &settings, forge_render_cpu::GUIDE_SAMPLES, &cancel);
            for cuda in [false, true] {
                if cuda && !d.cuda_available() {
                    println!("Denoiser CUDA: non disponibile ({})", d.cuda_error().unwrap_or("?"));
                    continue;
                }
                let q = forge_render_core::DenoiseQuality::High;
                d.run(&img, guides.as_ref(), width, height, q, cuda)?; // riscaldamento
                let t0 = Instant::now();
                d.run(&img, guides.as_ref(), width, height, q, cuda)?;
                let ms = t0.elapsed().as_secs_f64() * 1e3;
                println!(
                    "Denoiser {}: {ms:.1} ms per immagine ({width}x{height}, qualità alta)",
                    forge_denoise::Denoiser::name(&d)
                );
                results.push(serde_json::json!({"denoiser": forge_denoise::Denoiser::name(&d), "ms": ms}));
            }
        }
        Err(e) => println!("Denoiser: non disponibile ({e})"),
    }
    if let Some(p) = args.value("--json") {
        let doc = serde_json::json!({
            "system": sys.summary(),
            "scene": "test_scene",
            "triangles": rs.triangle_count(),
            "bvh_build_ms": compile_ms,
            "width": width, "height": height, "spp": spp,
            "results": results,
        });
        std::fs::write(p, serde_json::to_string_pretty(&doc)?)?;
        println!("\nRisultati salvati in {p}");
    }
    Ok(())
}

fn parse_quality(q: &str) -> anyhow::Result<forge_render_core::DenoiseQuality> {
    Ok(match q {
        "veloce" | "fast" => forge_render_core::DenoiseQuality::Fast,
        "bilanciata" | "balanced" => forge_render_core::DenoiseQuality::Balanced,
        "alta" | "high" => forge_render_core::DenoiseQuality::High,
        _ => bail!("qualità del denoiser non valida: {q} (veloce|bilanciata|alta)"),
    })
}

/// Scarica tutto il catalogo dei siti nella libreria, saltando ciò che c'è già.
fn download_all(args: &Args) -> anyhow::Result<()> {
    use forge_library::online::{self, AssetKind, Provider};
    let providers = match args.value("--fonte").unwrap_or("tutte") {
        "ambientcg" => vec![Provider::AmbientCg],
        "polyhaven" => vec![Provider::PolyHaven],
        "tutte" => vec![Provider::AmbientCg, Provider::PolyHaven],
        f => bail!("fonte non valida: {f} (ambientcg|polyhaven|tutte)"),
    };
    let kinds = match args.value("--tipo").unwrap_or("materiali") {
        "materiali" => vec![AssetKind::Material],
        "hdri" => vec![AssetKind::Hdri],
        "tutto" => vec![AssetKind::Material, AssetKind::Hdri],
        t => bail!("tipo non valido: {t} (materiali|hdri|tutto)"),
    };
    let res = args.value("--risoluzione").unwrap_or("1K").to_uppercase();
    if !online::RESOLUTIONS.contains(&res.as_str()) {
        bail!("risoluzione non valida: {res} (1K|2K|4K|8K)");
    }
    let filter = args.value("--filtro").unwrap_or("");
    let max: Option<usize> = args.parse("--max")?;
    let dry = args.flag("--solo-elenco");
    // Stima indicativa dello spazio per elemento (MB), per risoluzione.
    let ri = online::RESOLUTIONS.iter().position(|r| *r == res).unwrap_or(0);
    let mb = |k: AssetKind| match k {
        AssetKind::Material => [8.0, 25.0, 90.0, 320.0][ri],
        AssetKind::Hdri => [1.5, 6.0, 24.0, 100.0][ri],
    };

    let mut local = online::local_source_keys();
    let hdris = forge_library::paths::list_hdri();
    let (mut done, mut skipped, mut failed) = (0usize, 0usize, 0usize);
    for &k in &kinds {
        for &p in &providers {
            let label = format!("{} · {}", p.label(), if k == AssetKind::Material { "materiali" } else { "HDRI" });
            println!("\n{label}: scarico il catalogo…");
            let all = online::filter(&online::catalog(p, k, args.flag("--aggiorna-catalogo"))?, filter);
            let todo: Vec<_> = all
                .iter()
                .filter(|a| match k {
                    AssetKind::Material => !online::already_downloaded(a, &local),
                    AssetKind::Hdri => !online::hdri_downloaded(a, &hdris),
                })
                .take(max.unwrap_or(usize::MAX))
                .cloned()
                .collect();
            skipped += all.len().min(max.unwrap_or(usize::MAX)) - todo.len();
            println!(
                "{label}: {} nel catalogo, {} già in libreria, {} da scaricare a {res} (circa {:.1} GB, stima indicativa)",
                all.len(),
                all.len() - todo.len(),
                todo.len(),
                todo.len() as f64 * mb(k) / 1024.0
            );
            if dry {
                continue;
            }
            for (i, a) in todo.iter().enumerate() {
                print!("[{}/{}] {} ({})… ", i + 1, todo.len(), a.name, a.id);
                use std::io::Write;
                let _ = std::io::stdout().flush();
                let r = match k {
                    AssetKind::Material => online::download_material(a, &res, &|_| {}).map(|m| {
                        local.insert(online::source_key(p, &a.id));
                        for n in &m.notes {
                            print!("[{n}] ");
                        }
                        m.dir
                    }),
                    AssetKind::Hdri => online::download_hdri(a, &res, &|_| {}),
                };
                match r {
                    Ok(_) => {
                        done += 1;
                        println!("ok");
                    }
                    Err(e) => {
                        failed += 1;
                        println!("ERRORE: {e:#}");
                    }
                }
            }
        }
    }
    if !dry {
        println!("\nFatto: {done} scaricati, {skipped} già presenti, {failed} non riusciti.");
        if failed > 0 {
            println!("Rilancia lo stesso comando per riprovare quelli non riusciti.");
        }
    }
    Ok(())
}

/// Importa nella libreria i materiali Poly Haven scaricati in locale con lo script.
fn import_polyhaven(args: &Args) -> anyhow::Result<()> {
    use forge_library::online::{self, AssetKind, Provider};
    use forge_library::polyhaven_local::{self, Options};
    use forge_library::store::Transfer;
    let Some(dir) = args.0.get(1).filter(|a| !a.starts_with("--")) else {
        bail!("indica la cartella dei download Poly Haven (es. Y:\\ForgeRender\\Assets\\PolyHaven)");
    };
    let dl = PathBuf::from(dir);
    let transfer = if args.flag("--sposta") { Transfer::Move } else { Transfer::Copy };
    let opts = Options {
        max: args.parse("--max")?,
        transfer,
        dry_run: args.flag("--solo-elenco"),
    };
    println!("Libreria: {}", forge_library::paths::root().display());
    println!(
        "Download: {}  ({})",
        dl.display(),
        if opts.dry_run {
            "solo elenco"
        } else if transfer == Transfer::Move {
            "i file vengono SPOSTATI"
        } else {
            "i file vengono copiati"
        }
    );
    // Lato reale (mm → m), categorie e tag dal catalogo Poly Haven, in cache nella libreria.
    let catalog: std::collections::HashMap<String, online::OnlineAsset> =
        match online::catalog(Provider::PolyHaven, AssetKind::Material, false) {
            Ok(c) => c.into_iter().map(|a| (a.id.clone(), a)).collect(),
            Err(e) => {
                println!("Catalogo Poly Haven non disponibile ({e:#}): scala 1 m e nessuna categoria, annotato nei materiali.");
                Default::default()
            }
        };
    let t0 = Instant::now();
    let s = polyhaven_local::import_all(&dl, &catalog, opts, &mut |l| println!("{l}"))?;
    let with_notes = s.imported.iter().filter(|(_, _, n)| !n.is_empty()).count();
    println!("\nRiepilogo ({:.1} s):", t0.elapsed().as_secs_f64());
    println!("  importati:                 {} (con avvisi: {with_notes})", s.imported.len());
    println!("  copie difettose sostituite: {}", s.replaced);
    println!("  già in libreria (saltati): {}", s.already_present.len());
    println!(
        "  {}: {}",
        if opts.dry_run {
            "da importare"
        } else {
            "non importati (limite --max)"
        },
        s.pending.len()
    );
    println!("  errori:                    {}", s.failed.len());
    for (id, e) in &s.failed {
        println!("      {id}: {e}");
    }
    println!("  incompleti (senza material.json, non toccati): {}", s.incomplete.len());
    for d in &s.incomplete {
        println!("      {}", d.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
    }
    if !s.invalid.is_empty() {
        println!("  manifest illeggibili:      {}", s.invalid.len());
        for (d, e) in &s.invalid {
            println!("      {}: {e}", d.display());
        }
    }
    if transfer == Transfer::Move && !s.imported_dirs.is_empty() {
        let left = polyhaven_local::leftovers(&s.imported_dirs);
        let total: u64 = left.iter().map(|(_, _, b)| b).sum();
        println!(
            "\nRimasti nei download dei materiali importati (non cancellati): {} file, {:.1} MB",
            left.iter().map(|(_, n, _)| n).sum::<usize>(),
            total as f64 / 1048576.0
        );
        for (kind, n, b) in &left {
            println!("  {kind:<28} {n:>5} file  {:>9.1} MB", *b as f64 / 1048576.0);
        }
    }
    Ok(())
}

/// Aggiunge categorie e tag dei cataloghi ai materiali scaricati che non li hanno.
fn import_artcraft(args: &Args) -> anyhow::Result<()> {
    use forge_library::artcraft::{self, NormalConvention};
    let Some(dir) = args.0.get(1).filter(|a| !a.starts_with("--")) else {
        bail!("indica la cartella con le mappe esportate da MaterialCraft o TextureCraft");
    };
    let size: Option<f32> = args.parse("--dimensione")?;
    let normal = match args.value("--normal").map(str::to_ascii_lowercase).as_deref() {
        None | Some("auto") => NormalConvention::Auto,
        Some("gl" | "opengl") => NormalConvention::OpenGl,
        Some("dx" | "directx") => NormalConvention::DirectX,
        Some(other) => bail!("--normal {other}: valori ammessi auto, gl, dx"),
    };
    let dir = PathBuf::from(dir);
    if args.flag("--solo-elenco") {
        for f in artcraft::scan(&dir, normal)? {
            let packed: Vec<String> = f
                .packed
                .iter()
                .filter_map(|p| p.file.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect();
            println!(
                "{} [{}]: {} mappe{}{}{}",
                f.name,
                f.tool.label(),
                f.maps.count(),
                if packed.is_empty() {
                    String::new()
                } else {
                    format!(" + impacchettate {}", packed.join(", "))
                },
                if f.maps.normal_directx { ", normal DirectX" } else { "" },
                if f.mtlx.is_some() { ", da MaterialX" } else { "" },
            );
            for n in &f.notes {
                println!("    nota: {n}");
            }
        }
        return Ok(());
    }
    let summary = artcraft::import_dir(&dir, size, normal)?;
    for m in &summary.imported {
        println!("importato «{}» in {}", m.material.name, m.dir.display());
        for n in &m.notes {
            println!("    nota: {n}");
        }
    }
    for (name, e) in &summary.failed {
        eprintln!("«{name}»: {e}");
    }
    if summary.imported.is_empty() {
        bail!("nessun materiale importato");
    }
    Ok(())
}

fn import_blenderkit(args: &Args) -> anyhow::Result<()> {
    use forge_library::blenderkit::{self, Outcome};
    let Some(dir) = args.0.get(1).filter(|a| !a.starts_with("--")) else {
        bail!("indica la cartella dei materiali BlenderKit (es. %USERPROFILE%\\blenderkit_data\\materials)");
    };
    let files = blenderkit::scan(&PathBuf::from(dir));
    let dry = args.flag("--solo-elenco");
    println!("Libreria: {}", forge_library::paths::root().display());
    println!("File .blend: {}{}", files.len(), if dry { "  (solo elenco)" } else { "" });
    let (mut imported, mut present, mut no_images, mut failed) = (0, 0, Vec::new(), Vec::new());
    for f in &files {
        let folder = f
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if dry {
            match blenderkit::read(f) {
                Ok(x) => {
                    let slots: Vec<String> = x.images.iter().map(|i| format!("{:?}={}", i.slot, i.name)).collect();
                    println!(
                        "{}: metallic {:.2} roughness {:.2}{} normal ×{:.2}{} {:.2} ripetizioni sull'oggetto | {}",
                        x.name,
                        x.material.metallic,
                        x.material.roughness,
                        if x.material.roughness_is_gloss { " (glossiness)" } else { "" },
                        x.material.normal_strength,
                        if x.material.normal_directx { " (DirectX)" } else { "" },
                        1.0 / x.scale_m.max(1e-6),
                        if slots.is_empty() {
                            "nessuna immagine".into()
                        } else {
                            slots.join(", ")
                        }
                    );
                    for n in &x.notes {
                        println!("    nota: {n}");
                    }
                    for p in x.params.iter().filter(|p| p.status != blenderkit::Status::Exact) {
                        println!("    {:?} {}: {} → {} ({})", p.status, p.name, p.blender, p.forge, p.note);
                    }
                    if !x.unused_images.is_empty() {
                        println!("    immagini non usate: {}", x.unused_images.join(", "));
                    }
                }
                Err(e) => failed.push(format!("{folder}: {e:#}")),
            }
            continue;
        }
        match blenderkit::import(f) {
            Ok(Outcome::Imported(m)) => {
                imported += 1;
                println!("{folder}: importato in {}", m.dir.display());
            }
            Ok(Outcome::AlreadyPresent(_)) => present += 1,
            Ok(Outcome::NoImages(name)) => no_images.push(name),
            Ok(Outcome::Procedural(name, nodes)) => no_images.push(format!("{name} ({})", nodes.join(", "))),
            Err(e) => failed.push(format!("{folder}: {e:#}")),
        }
    }
    if !dry {
        println!(
            "\nimportati: {imported}, già in libreria: {present}, senza immagini (procedurali): {}",
            no_images.len()
        );
        for n in &no_images {
            println!("    {n}");
        }
    }
    println!("errori: {}", failed.len());
    for e in &failed {
        println!("    {e}");
    }
    Ok(())
}

fn fill_categories(args: &Args) -> anyhow::Result<()> {
    use forge_library::online::{self, AssetKind, Provider};
    println!("Libreria: {}", forge_library::paths::root().display());
    let mut catalogs = Vec::new();
    for p in [Provider::AmbientCg, Provider::PolyHaven] {
        match online::catalog(p, AssetKind::Material, args.flag("--aggiorna-catalogo")) {
            Ok(c) => catalogs.push((p, c)),
            Err(e) => println!("Catalogo {} non disponibile: {e:#}", p.label()),
        }
    }
    let r = online::fill_catalog_info(&catalogs);
    println!(
        "Categorie aggiunte: {}; già presenti: {}; importati da cartella o zip (senza fonte): {}",
        r.updated, r.unchanged, r.local
    );
    if !r.not_found.is_empty() {
        println!("Non trovati nel catalogo ({}): {}", r.not_found.len(), r.not_found.join(", "));
    }
    Ok(())
}

fn library(args: &Args) -> anyhow::Result<()> {
    if let Some(d) = args.value("--libreria") {
        if std::env::var_os("FORGE_LIBRARY_DIR").is_some() {
            println!("Attenzione: FORGE_LIBRARY_DIR è impostata e ha la precedenza su --libreria.");
        }
        forge_library::paths::set_custom_root(Some(PathBuf::from(d)));
    }
    let root = forge_library::paths::ensure()?;
    match args.0.first().map(String::as_str) {
        Some("elenco") | None => {
            println!("Libreria: {}", root.display());
            let mats = forge_library::store::list();
            println!("\nMateriali ({}):", mats.len());
            for m in &mats {
                let maps = m.material.texture_slots().iter().filter(|s| s.is_some()).count();
                let bad = if m.misassigned.is_empty() {
                    String::new()
                } else {
                    format!("  ⚠ DA RISCARICARE ({})", m.misassigned.join("; "))
                };
                println!("  {:<40} {maps} mappe  [{}]{bad}", m.material.name, m.source);
                for n in &m.notes {
                    println!("      nota: {n}");
                }
            }
            let broken = mats.iter().filter(|m| !m.misassigned.is_empty()).count();
            if broken > 0 {
                println!(
                    "\n{broken} materiali hanno mappe nello slot sbagliato (import precedente al 29/10/2026). \
                     `forgerender-cli libreria scarica-tutto` li riscarica e sostituisce la copia difettosa."
                );
            }
            let hdri = forge_library::paths::list_hdri();
            println!("\nHDRI ({}):", hdri.len());
            for h in &hdri {
                println!("  {}", h.display());
            }
            Ok(())
        }
        Some("importa") => {
            let size: Option<f32> = args.parse("--dimensione")?;
            let paths: Vec<&String> = args.0[1..].iter().take_while(|a| !a.starts_with("--")).collect();
            if paths.is_empty() {
                bail!("indica almeno una cartella o uno zip da importare");
            }
            for p in paths {
                let p = PathBuf::from(p);
                let r = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
                    forge_library::store::import_zip(&p, None, size, "importato da riga di comando")
                } else {
                    forge_library::store::import_folder(&p, None, size, "importato da riga di comando")
                };
                match r {
                    Ok(m) => println!("importato «{}» in {}", m.material.name, m.dir.display()),
                    Err(e) => eprintln!("{}: {e:#}", p.display()),
                }
            }
            Ok(())
        }
        Some("scarica-tutto") => download_all(args),
        Some("importa-polyhaven") => import_polyhaven(args),
        Some("aggiorna-categorie") => fill_categories(args),
        Some("importa-blenderkit") => import_blenderkit(args),
        Some("importa-artcraft") => import_artcraft(args),
        Some(other) => {
            bail!("comando libreria sconosciuto: {other} (elenco | importa | scarica-tutto | importa-polyhaven | aggiorna-categorie | importa-blenderkit | importa-artcraft)")
        }
    }
}
