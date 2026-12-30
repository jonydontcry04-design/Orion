//! `larp`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

mod agility;
mod batch_contexts;
mod census;
mod copyback;
mod evidence;
mod first_person_fov;
mod heap_events;
mod hooks;
mod inspect;
mod mips;
mod mods;
mod pieces;
mod rain;
mod record_room;
mod run;
mod shader;
mod subrender;
mod shader_manifest;
mod traced_light;
mod translate;
mod weather;

use std::path::PathBuf;

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};

/// The process's allocator: mimalloc v3 (3.3.2), whose per-thread heaps
/// keep the translation workers and the recording threads from queueing on
/// the system heap's locks. Only Rust's global allocator goes through
/// mimalloc; the title's CRT `malloc`, `XMemVirtualAlloc`, D3D12 and the
/// driver keep the system's heaps and `VirtualAlloc`.
#[cfg(not(feature = "diagnostics"))]
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(feature = "diagnostics")]
#[global_allocator]
static HEAP: larp_gpu::Counting<mimalloc::MiMalloc> = larp_gpu::Counting(mimalloc::MiMalloc);

/// mimalloc commit tuning, from DarlingLucia `03ad2d8` (on the MiniXS
/// v2.1 base): purge freed pages after 200 ms instead of v3's 1000 ms and
/// commit page memory on demand, part of the lower commit charge of
/// DarlingLucia's v2.1.1 low-spec preset. Enum ids of `mi_option_e` in the mimalloc v3 the
/// `mimalloc` 0.1.52 / `libmimalloc-sys` 0.1.49 crates build (their default;
/// no `v2` feature here), checked against `c_src/mimalloc/v3/include/mimalloc.h`:
/// `mi_option_purge_delay` = 15, `mi_option_page_commit_on_demand` = 40.
/// Recheck both when bumping `libmimalloc-sys` (v2 has no
/// `page_commit_on_demand`; its option list ends at 38).
#[cfg(windows)]
const MI_OPTION_PURGE_DELAY: i32 = 15;
#[cfg(windows)]
const MI_OPTION_PAGE_COMMIT_ON_DEMAND: i32 = 40;

#[cfg(windows)]
unsafe extern "C" {
    // Exported by the mimalloc library the `mimalloc` crate links (without
    // its `extended` feature the binding is not re-exported).
    fn mi_option_set_default(option: i32, value: std::ffi::c_long);
}

/// Sets mimalloc's defaults (DarlingLucia / MiniXS tuning above). Defaults
/// only: a `MIMALLOC_PURGE_DELAY` / `MIMALLOC_PAGE_COMMIT_ON_DEMAND`
/// environment variable marks its option initialised and still wins.
#[cfg(windows)]
fn tune_allocator() {
    // SAFETY: writes mimalloc's option table for valid v3 option ids only.
    unsafe {
        mi_option_set_default(MI_OPTION_PURGE_DELAY, 200);
        mi_option_set_default(MI_OPTION_PAGE_COMMIT_ON_DEMAND, 1);
    }
}

/// The build's identity (`build.rs` `build_id`), kept in the executable as
/// `ORION-BUILD-ID:<id>;` for the release script to check and logged at start.
#[used]
static BUILD_ID: &str = concat!("ORION-BUILD-ID:", env!("ORION_BUILD_ID"), ";");

#[derive(Parser)]
#[command(
    name = "orion",
    version,
    about = "Orion - Ejecuta un juego de Xbox Series de forma nativa en Windows"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Repite en la CPU una traza privada de tablas de descriptores, con el juego cerrado.
    #[cfg(feature = "replay")]
    ReplayTables {
        /// Archivo .vkt completo capturado con LARP_TABLE_REPLAY_CAPTURE.
        capture: PathBuf,
        /// Carpeta nueva para el informe de verificación y las mediciones.
        #[arg(long)]
        out: PathBuf,
        /// Número par de bloques de control de cuatro ranuras, de 2 a 64.
        #[arg(long, default_value_t = 12)]
        iterations: u32,
        /// Hilos de trabajo repartidos entre los carriles grabados.
        #[arg(long, default_value_t = 1)]
        workers: usize,
    },
    /// Repite una captura privada de nitidez HDR sin iniciar el juego.
    #[cfg(feature = "replay")]
    Replay {
        /// Archivo .vkr completo capturado con LARP_REPLAY_CAPTURE.
        capture: PathBuf,
        /// Carpeta nueva para las muestras, los metadatos y el HLSL.
        #[arg(long)]
        out: PathBuf,
        /// DXIL de cálculo local de confianza. Si falta, la versión en mosaicos del mismo sombreador.
        #[arg(long)]
        candidate: Option<PathBuf>,
        /// Número par de bloques ABBA/BAAB en A/A y en A/B.
        #[arg(long, default_value_t = 24)]
        blocks: u32,
    },
    /// Resume una imagen PE: cabeceras, secciones, importaciones, TLS e identificador.
    Inspect {
        file: PathBuf,
        /// Muestra todas las funciones importadas.
        #[arg(long)]
        imports: bool,
        /// Muestra todas las funciones exportadas.
        #[arg(long)]
        exports: bool,
    },
    /// Reúne las importaciones de las imágenes PE de las rutas dadas y muestra
    /// cuáles cubre el núcleo. Sin rutas, usa la carpeta del juego (`LARP_GAME_DIR`).
    Census {
        paths: Vec<PathBuf>,
        /// No cuenta como cubiertas las que se pasan a Windows.
        #[arg(long)]
        strict: bool,
        /// Muestra cada `dll!función` que falta, primero las más usadas.
        #[arg(long)]
        missing: bool,
    },
    /// Muestra los pares `dll!exportación` de una biblioteca de importación.
    LibExports {
        lib: PathBuf,
        /// Muestra cada exportación, no solo el total por DLL.
        #[arg(long)]
        list: bool,
    },
    /// Busca sombreadores en archivos o carpetas (también dentro de los archivos
    /// del motor sin comprimir) y describe su formato.
    ShaderInfo {
        paths: Vec<PathBuf>,
        /// Muestra una línea por cada contenedor.
        #[arg(long)]
        verbose: bool,
        /// Muestra también las instrucciones nativas (incluye --verbose).
        #[arg(long)]
        disasm: bool,
    },
    /// Pasa por el traductor todos los sombreadores que encuentra (contenedores y
    /// archivos SGD5) e indica cuáles no admite todavía.
    Translate {
        paths: Vec<PathBuf>,
        /// Mide las traducciones originales sin cargar reemplazos ni un dispositivo.
        #[arg(long, requires = "profile", conflicts_with_all = ["pipelines", "list"])]
        digests: Option<PathBuf>,
        #[arg(long, requires = "digests", conflicts_with_all = ["pipelines", "list"])]
        profile: Option<String>,
        /// Compara de forma simbólica la ubicación de cada valor conservado e indica las dudosas.
        #[arg(long, requires = "digests")]
        check_placement: bool,
        #[arg(long, hide = true, requires = "digests")]
        promoted_only: bool,
        #[arg(long, hide = true, requires = "digests")]
        reverse: bool,
        /// Comprueba el DXIL generado con el validador de dxil.dll (`LARP_DXIL`
        /// o el del SDK de Windows más reciente).
        #[arg(long)]
        validate: bool,
        /// Crea también un pipeline de D3D12 por cada sombreador generado.
        #[arg(long)]
        pipelines: bool,
        /// Muestra una línea por programa y resultado.
        #[arg(long)]
        list: bool,
        /// Hilos de trabajo. Si falta, todos los núcleos lógicos; con --pipelines,
        /// 3/4 de ellos, de 2 a 24, o menos si queda poca memoria.
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Genera y comprueba en procesos aislados los perfiles de traducción de una versión.
    ShaderManifest {
        paths: Vec<PathBuf>,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        check: bool,
        #[arg(long)]
        jobs: Option<usize>,
        /// Reutiliza las comprobaciones de DXIL correctas en un archivo local de confianza
        /// (LARP_DXIL_VALIDATE_CACHE; sin ella, solo en esta ejecución).
        #[arg(long, value_name = "PATH", conflicts_with = "worker")]
        validation_cache: Option<PathBuf>,
        #[arg(long, hide = true)]
        worker: Option<String>,
        #[arg(long, hide = true, requires = "worker")]
        validated_cache: Option<PathBuf>,
    },
    /// Verifica el manifiesto de traducción incluido y, si se pide, lo compara con otro.
    ShaderKey {
        #[arg(long)]
        diff: Option<PathBuf>,
        #[arg(long, requires = "diff")]
        require_equal: bool,
    },
    /// Prepara antes de jugar la caché de sombreadores en disco (`LARP_CACHE_DIR/shaders`)
    /// con los mismos límites del dispositivo y la misma clave que `orion run`.
    PrepareShaders {
        paths: Vec<PathBuf>,
        /// La misma consola con la que vas a jugar: series-x (predeterminada) o series-s.
        #[arg(long, value_enum, default_value_t = Console::SeriesX, hide_default_value = true, hide_possible_values = true)]
        console: Console,
        /// Prepara también los pipelines de D3D12 de cada sombreador (equivale a full).
        #[arg(long, conflicts_with = "prepare_mode")]
        pipelines: bool,
        /// Tipo de preparación: fast (solo traduce, predeterminada), balanced (también los de
        /// cálculo y los gráficos ya usados) o full (todos los pipelines).
        #[arg(long, value_enum, hide_possible_values = true)]
        prepare_mode: Option<translate::PrepareMode>,
        /// Hilos de trabajo. Con pipelines, 3/4 de los núcleos lógicos, hasta 24
        /// (8 en AMD). Con poca memoria pueden ser menos.
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Prepara y enlaza el ejecutable del juego; con --execute, lo inicia.
    Run {
        exe: PathBuf,
        /// Qué hacen las importaciones sin implementar: trap (se detiene, predeterminada) o zero.
        #[arg(long, value_enum, default_value_t = Unimplemented::Trap, hide_default_value = true, hide_possible_values = true)]
        unimplemented: Unimplemented,
        /// No pasa nada a Windows: todo debe estar implementado en el núcleo.
        #[arg(long)]
        strict: bool,
        /// Inicia el juego. Sin esta opción, se detiene después de enlazar.
        #[arg(long)]
        execute: bool,
        /// La consola que ve el juego: series-x (predeterminada) o series-s.
        #[arg(long, value_enum, default_value_t = Console::SeriesX, hide_default_value = true, hide_possible_values = true)]
        console: Console,
        /// Objetivo en MB para reducir la memoria de texturas y geometría respecto a
        /// la de la consola. La memoria total sigue disponible para las cargas
        /// necesarias; el juego baja niveles de detalle para ajustarse.
        #[arg(long, value_name = "MB")]
        stream_budget: Option<u64>,
        /// Memoria de la tarjeta que se usa, en MB, si es menor que la que indica el
        /// sistema: para compartirla con otros programas o simular una tarjeta menor.
        #[arg(long, value_name = "MB")]
        card_budget: Option<u64>,
        /// Argumentos para el juego, después de `--`.
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    /// Muestra y comprueba las rutas que indica el entorno (`LARP_GAME_DIR`,
    /// `LARP_CACHE_DIR` y `LARP_DATA_DIR`).
    Config,
    /// Configura la memoria de sombreadores de NVIDIA para Orion.
    /// Devuelve 0 si funcionó, 1 si falló, 2 si hacen falta permisos de
    /// administrador o 3 si no hay ajustes del controlador de NVIDIA.
    // VILauncher reports the hyphenated spelling (#668).
    #[command(visible_alias = "nv-profile")]
    Nvprofile,
}

impl Cli {
    /// Reads the command line, with clap's own help words in Spanish. Its error
    /// lines stay as they are: the launcher recognises them.
    fn read<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let mut command = Self::command();
        command.build();
        Self::from_arg_matches(&in_spanish(command).try_get_matches_from(args)?)
    }
}

fn in_spanish(mut command: clap::Command) -> clap::Command {
    let usage = command.render_usage().to_string();
    let usage = usage.trim_start_matches("Usage: ").replace("[OPTIONS]", "[OPCIONES]").replace("COMMAND", "COMANDO");
    let about = (command.get_name() == "help").then_some("Muestra esta ayuda o la de un comando");
    command = command
        .override_usage(usage)
        .help_template("{before-help}{about-with-newline}\nUso: {usage}\n\n{all-args}{after-help}")
        .subcommand_help_heading("Comandos")
        .mut_args(|arg| {
            let arg = match arg.get_id().as_str() {
                "help" => arg.help("Muestra esta ayuda").long_help(None::<&str>),
                "version" => arg.help("Muestra la versión"),
                _ => arg,
            };
            let heading = if arg.is_positional() { "Argumentos" } else { "Opciones" };
            arg.help_heading(heading)
        })
        .mut_subcommands(in_spanish);
    match about {
        Some(about) => command.about(about),
        None => command,
    }
}

impl Command {
    /// Whether this starts the title: only `run` with `--execute` does.
    fn starts_title(&self) -> bool {
        matches!(self, Command::Run { execute: true, .. })
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

#[derive(Clone, Copy, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
}

/// Whether the processor and Windows together run AVX2 code, asked of the
/// processor itself: this build assumes it everywhere, so the usual feature
/// test is a constant here.
#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
#[inline(never)]
fn runs_avx2() -> bool {
    use std::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};
    // SAFETY: CPUID is on every x86-64 processor; XGETBV only where the
    // system has enabled it (OSXSAVE), which is tested first.
    unsafe {
        if __cpuid(0).eax < 7 {
            return false;
        }
        let basic = __cpuid(1);
        let (osxsave, avx) = (basic.ecx & (1 << 27) != 0, basic.ecx & (1 << 28) != 0);
        if !osxsave || !avx || _xgetbv(0) & 0b110 != 0b110 {
            return false;
        }
        __cpuid_count(7, 0).ebx & (1 << 5) != 0
    }
}

/// Ends with a sentence instead of an illegal-instruction fault (0xC000001D)
/// when this build is started directly on a processor without AVX2. The
/// launcher tests the same before it starts the build.
#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
#[inline(never)]
fn require_avx2() {
    if !runs_avx2() {
        use std::io::Write;
        let _ = std::io::stderr().write_all(
            "Error: esta versión de Orion necesita un procesador con AVX2 (x86-64-v3) y este no lo tiene.\n".as_bytes(),
        );
        std::process::exit(1);
    }
}

fn main() -> Result<()> {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    require_avx2();
    larp_gpu::startup::begin();
    #[cfg(windows)]
    tune_allocator();
    let cli = Cli::read(std::env::args_os());
    // The title's 32-bit graphics heap needs 185 MB in one piece below 4 GB.
    // Keep its place before the log's thread, the mods, the title's images
    // and the drivers can take it. Nothing but a run of the title needs it.
    let low_memory = cli
        .as_ref()
        .is_ok_and(|cli| cli.command.starts_title())
        .then(larp_hle::modules::xmem::reserve_low4g_cushion);
    larp_gpu::overlay::set_version(env!("CARGO_PKG_VERSION"));
    larp_gpu::overlay::set_language(std::env::var("LARP_LANG").ok().as_deref());
    larp_core::logging::init();
    larp_gpu::startup::phase("logging ready");
    struct LogFlushGuard;
    impl Drop for LogFlushGuard {
        fn drop(&mut self) {
            larp_core::logging::flush();
        }
    }
    let _log_flush = LogFlushGuard;
    // The baseline launcher inspects this marker before starting a v3 binary
    // on older CPUs. Leave custom builds targeting a lower baseline alone.
    #[cfg(all(
        target_arch = "x86_64",
        target_feature = "avx2",
        target_feature = "bmi1",
        target_feature = "bmi2",
        target_feature = "f16c",
        target_feature = "fma",
        target_feature = "lzcnt",
        target_feature = "movbe",
        target_feature = "popcnt",
        target_feature = "sse4.2",
        target_feature = "cmpxchg16b",
    ))]
    std::hint::black_box("ORION-CPU:x86-64-v3;");
    // Logs the whole marker so link-time optimisation cannot drop its text.
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        build = std::hint::black_box(BUILD_ID),
        "orion build"
    );
    if let Some(low_memory) = low_memory {
        low_memory.log("at the start");
    }
    larp_tracy::thread_name("larp-main");
    larp_tracy::wait_for_profiler();
    let cli = cli.unwrap_or_else(|error| {
        larp_core::logging::flush();
        error.exit()
    });
    match cli.command {
        #[cfg(feature = "replay")]
        Command::ReplayTables { capture, out, iterations, workers } => {
            larp_gpu::tablefill::replay::run(&capture, &out, iterations, workers)
                .map_err(anyhow::Error::msg)
        }
        #[cfg(feature = "replay")]
        Command::Replay { capture, out, candidate, blocks } => {
            larp_gpu::sharpen::replay::run(&capture, &out, candidate.as_deref(), blocks)
                .map_err(anyhow::Error::msg)
        }
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::Census {
            paths,
            strict,
            missing,
        } => census::run(paths, strict, missing),
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list),
        Command::ShaderInfo {
            paths,
            verbose,
            disasm,
        } => shader::run(paths, verbose || disasm, disasm),
        Command::Translate {
            paths,
            digests,
            profile,
            check_placement,
            promoted_only,
            reverse,
            validate,
            pipelines,
            list,
            jobs,
        } => {
            if let (Some(out), Some(profile)) = (digests, profile) {
                let options = translate::digests::CollectOptions {
                    validated_cache: None,
                    validate,
                    jobs: jobs.unwrap_or_else(|| {
                        std::thread::available_parallelism().map_or(4, usize::from)
                    }),
                    check_placement,
                    promoted_only,
                    reverse,
                };
                return translate::digests::run(paths, &out, &profile, options);
            }
            // `LARP_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            // there, with the end of the title's slots that follows from it.
            if let Some(n) = std::env::var("LARP_VIEW_LIMIT").ok().and_then(|v| v.parse().ok()) {
                larp_hle::translate_as_host(n);
            }
            if pipelines {
                larp_loader::report_unhandled_crashes();
            }
            translate::run(paths, validate, pipelines, list, jobs)
        }
        Command::ShaderManifest { paths, out, check, jobs, validation_cache, worker, validated_cache } => {
            if let Some(profile) = worker {
                anyhow::ensure!(check, "worker requires --check");
                return shader_manifest::check_profile(
                    &paths,
                    &profile,
                    jobs.unwrap_or(2),
                    &out,
                    validated_cache.as_deref(),
                )
                .map(|_| ());
            }
            let validation_cache = validation_cache.or_else(|| {
                std::env::var_os("LARP_DXIL_VALIDATE_CACHE")
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from)
            });
            shader_manifest::run(paths, out, check, jobs, validation_cache)
        }
        Command::ShaderKey { diff, require_equal } => shader_manifest::key(diff, require_equal),
        Command::PrepareShaders {
            paths,
            console,
            pipelines,
            prepare_mode,
            jobs,
        } => {
            use translate::PrepareMode;
            // Include the faulting module in the launcher's current-run diagnostics.
            larp_loader::report_unhandled_crashes();
            let mode = prepare_mode.unwrap_or(if pipelines { PrepareMode::Full } else { PrepareMode::Fast });
            if matches!(console, Console::SeriesS) {
                larp_gpu::console::set(larp_gpu::console::Console::SeriesS);
            }
            translate::prepare_shaders(paths, mode, jobs)
        }
        Command::Run {
            exe,
            unimplemented,
            strict,
            execute,
            console,
            stream_budget,
            card_budget,
            title_args,
        } => {
            // Mods load before the title is mapped and started, as LarpCity's do.
            if execute {
                run::remember_window(&exe);
                mods::start_ultrawide(exe.parent());
                mods::load_mods();
            }
            run::run(&exe, unimplemented, strict, execute, console, stream_budget, card_budget, &title_args)
        }
        Command::Config => show_config(),
        Command::Nvprofile => {
            let status = larp_hle::nvprofile::command();
            larp_core::logging::flush();
            std::process::exit(status)
        }
    }
}

fn show_config() -> Result<()> {
    let cfg = larp_core::Config::load()?;
    let game = match &cfg.game_dir {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (no existe)", p.display()),
        None => "(sin definir)".to_owned(),
    };
    println!("Juego  : {game}");
    println!("Caché  : {}", cfg.cache_dir.display());
    println!("Datos  : {}", cfg.data_dir.display());
    for p in cfg.game_dir.iter().chain([&cfg.cache_dir, &cfg.data_dir]) {
        if let Err(e) = larp_core::ensure_outside_repo(p) {
            println!("RUTA NO PERMITIDA: {e}");
        }
    }
    Ok(())
}

/// Paths given on the command line, or the game directory (`LARP_GAME_DIR`).
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let game = larp_core::Config::load()?.game_dir;
    anyhow::ensure!(game.is_some(), "no paths given and LARP_GAME_DIR is not set");
    Ok(game.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn digest_flags_are_paired() {
        for args in [
            vec!["orion", "translate", "--profile", "amd"],
            vec!["orion", "translate", "--promoted-only"],
            vec!["orion", "translate", "--reverse"],
            vec!["orion", "translate", "--digests", "out"],
            vec!["orion", "translate", "--digests", "out", "--profile", "amd", "--list"],
            vec!["orion", "translate", "--digests", "out", "--profile", "amd", "--pipelines"],
            vec!["orion", "shader-key", "--require-equal"],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
        let args = ["orion", "translate", "--digests", "out", "--profile", "amd"];
        assert!(matches!(Cli::try_parse_from(args).unwrap().command, Command::Translate {
            promoted_only: false, reverse: false, ..
        }));
        assert!(Cli::try_parse_from(["orion", "translate", "--check-placement"]).is_err());
        let audit = Cli::try_parse_from(args.into_iter().chain(["--check-placement"])).unwrap();
        assert!(matches!(audit.command, Command::Translate { check_placement: true, .. }));
        let child = Cli::try_parse_from(args.into_iter().chain(["--promoted-only", "--reverse"])).unwrap();
        assert!(matches!(child.command, Command::Translate {
            promoted_only: true, reverse: true, validate: false, ..
        }));
    }

    #[test]
    fn only_a_run_of_the_title_reserves_low_memory() {
        let starts = |args: &[&str]| {
            Cli::try_parse_from([&["orion"], args].concat()).is_ok_and(|cli| cli.command.starts_title())
        };
        // As the launcher starts it, and as the title starts itself again.
        assert!(starts(&["run", "game.exe", "--execute"]));
        assert!(starts(&["run", "game.exe", "--execute", "--console", "series-s", "--", "-again"]));
        for other in [
            &["run", "game.exe"][..],
            &["run", "game.exe", "--", "--execute"],
            &["prepare-shaders", "folder", "--pipelines"],
            &["translate", "folder"],
            &["shader-key"],
            &["inspect", "game.exe"],
            &["config"],
            &["nvprofile"],
            &["--version"],
            &["--help"],
            &["run", "--execute"],
            &[],
        ] {
            assert!(!starts(other), "{other:?}");
        }
    }

    #[test]
    fn low_memory_is_reserved_before_anything_is_loaded_or_started() {
        let source = include_str!("main.rs");
        let body = &source[source.find("fn main() -> Result<()> {").unwrap()..];
        let at = |text: &str| body.find(text).unwrap_or_else(|| panic!("{text}"));
        let reserved = at("xmem::reserve_low4g_cushion");
        for later in ["logging::init()", "wait_for_profiler()", "start_ultrawide(", "load_mods()", "run::run("] {
            assert!(reserved < at(later), "{later}");
        }
        // The second try, before the device and its drivers.
        let run = include_str!("run.rs");
        let again = run.find("reserve_low4g_cushion().log(\"before device creation\")").unwrap();
        assert!(again < run.find("require_gameplay_device()").unwrap());
    }

    #[test]
    fn legacy_translate_dispatch_is_unchanged() {
        let cli = Cli::try_parse_from(["orion", "translate", "--list", "--pipelines"]).unwrap();
        assert!(matches!(cli.command, Command::Translate {
            digests: None, profile: None, list: true, pipelines: true, ..
        }));
    }

    #[test]
    fn the_help_is_in_spanish_and_the_commands_still_parse() {
        let help = |args: &[&str]| Cli::read([&["orion"], args].concat()).err().expect("help").to_string();
        for args in [&["--help"][..], &["help"], &["run", "--help"], &["help", "run"], &["prepare-shaders", "-h"], &["config", "--help"], &["nvprofile", "--help"]] {
            let text = help(args);
            assert!(text.contains("Uso: orion") && text.contains("Opciones:"), "{args:?} {text}");
            for english in ["Usage", "Commands:", "Options:", "Arguments:", "Print ", "[default", "[possible", "OPTIONS", "COMMAND"] {
                assert!(!text.contains(english), "{args:?} {english}: {text}");
            }
        }
        // The launcher looks for clap's own sentence.
        assert!(help(&["config", "--console"]).contains("unexpected argument '--console'"));
        let cli = Cli::read(["orion", "run", "game.exe", "--execute", "--console", "series-s", "--", "-again"]).unwrap();
        assert!(cli.command.starts_title());
        assert!(matches!(Cli::read(["orion", "nv-profile"]).unwrap().command, Command::Nvprofile));
    }

    #[test]
    fn nvprofile_answers_to_nv_profile_too() {
        for name in ["nvprofile", "nv-profile"] {
            let cli = Cli::try_parse_from(["orion", name]).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(matches!(cli.command, Command::Nvprofile), "{name}");
            let help = Cli::try_parse_from(["orion", name, "--help"]).err().expect("subcommand help");
            assert_eq!(help.kind(), ErrorKind::DisplayHelp, "{name}");
            assert!(help.to_string().contains("Orion"), "{help}");
        }
        assert!(Cli::try_parse_from(["orion", "nv_profile"]).is_err());
    }

    #[test]
    fn nvprofile_alias_is_visible_in_help() {
        let help = Cli::try_parse_from(["orion", "--help"]).err().expect("top-level help");
        assert_eq!(help.kind(), ErrorKind::DisplayHelp);
        let text = help.to_string();
        assert!(text.split_whitespace().any(|word| word == "nvprofile"), "{text}");
        assert!(text.contains("nv-profile"), "{text}");
    }
}
