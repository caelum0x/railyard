//! Benchmarks `clove new` + `clove rm` on a throwaway repo, step by step.
//!
//!   cargo run --release -p clove-core --example bench_new -- [--files N]
//!       [--ignored N] [--iterations N] [--warmup N] [--mode spare|cold|both] [--json]
//!   cargo run --release -p clove-core --example bench_new -- compare BASE.json NEW.json
//!
//! Builds a fixture repo and its golden image in a temp dir, times the cycles
//! through the library (no CLI start-up, no background spare refill), then
//! ejects every image it attached. macOS only, like tests/e2e.rs.

use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use std::path::Path;
#[cfg(target_os = "macos")]
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Params {
    files: usize,
    ignored: usize,
    iterations: usize,
    warmup: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StepStats {
    step: String,
    /// Iterations the step ran in; skipped steps (setup with unchanged inputs) report none.
    n: usize,
    median_ms: f64,
    min_ms: f64,
    max_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModeResult {
    mode: String,
    steps: Vec<StepStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Report {
    bench: String,
    clove_version: String,
    clove_commit: Option<String>,
    machine: String,
    params: Params,
    init_ms: f64,
    modes: Vec<ModeResult>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = if args.first().map(String::as_str) == Some("compare") {
        compare(&args[1..])
    } else {
        bench(&args)
    };
    if let Err(e) = res {
        eprintln!("bench_new: {e:#}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
fn stats(step: &str, mut samples: Vec<f64>) -> StepStats {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    let median = if n.is_multiple_of(2) {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    } else {
        samples[n / 2]
    };
    StepStats {
        step: step.to_string(),
        n,
        median_ms: median,
        min_ms: samples[0],
        max_ms: samples[n - 1],
    }
}

#[cfg(target_os = "macos")]
fn print_report(r: &Report, out: &mut dyn std::io::Write) -> std::io::Result<()> {
    writeln!(
        out,
        "clove {} ({})",
        r.clove_version,
        r.clove_commit.as_deref().unwrap_or("?")
    )?;
    writeln!(out, "machine: {}", r.machine)?;
    writeln!(
        out,
        "fixture: {} tracked files, {} ignored; {} iterations after {} warmup; init {:.0} ms",
        r.params.files, r.params.ignored, r.params.iterations, r.params.warmup, r.init_ms
    )?;
    for m in &r.modes {
        writeln!(out, "\n{}", m.mode)?;
        writeln!(
            out,
            "  {:<16} {:>4} {:>9} {:>9} {:>9}",
            "step", "n", "median", "min", "max"
        )?;
        for s in &m.steps {
            writeln!(
                out,
                "  {:<16} {:>4} {:>7.1}ms {:>7.1}ms {:>7.1}ms",
                s.step, s.n, s.median_ms, s.min_ms, s.max_ms
            )?;
        }
    }
    Ok(())
}

// ---- compare ----------------------------------------------------------

fn compare(args: &[String]) -> anyhow::Result<()> {
    let [base, new] = args else {
        anyhow::bail!("usage: bench_new compare BASE.json NEW.json");
    };
    let load = |p: &str| -> anyhow::Result<Report> {
        let text = std::fs::read_to_string(p).map_err(|e| anyhow::anyhow!("{p}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{p}: {e}"))
    };
    let (a, b) = (load(base)?, load(new)?);
    println!(
        "base: {} {} | new: {} {}",
        a.clove_version,
        a.clove_commit.as_deref().unwrap_or("?"),
        b.clove_version,
        b.clove_commit.as_deref().unwrap_or("?")
    );
    if a.machine != b.machine {
        println!(
            "warning: different machines\n  base: {}\n  new:  {}",
            a.machine, b.machine
        );
    }
    if (a.params.files, a.params.ignored) != (b.params.files, b.params.ignored) {
        println!("warning: different fixtures");
    }
    let mut modes: Vec<&str> = a.modes.iter().map(|m| m.mode.as_str()).collect();
    for m in &b.modes {
        if !modes.contains(&m.mode.as_str()) {
            modes.push(&m.mode);
        }
    }
    let find = |r: &Report, mode: &str| r.modes.iter().find(|m| m.mode == mode).cloned();
    for mode in modes {
        let (ma, mb) = (find(&a, mode), find(&b, mode));
        let steps_of = |m: &Option<ModeResult>| m.as_ref().map(|m| m.steps.clone()).unwrap_or_default();
        let (sa, sb) = (steps_of(&ma), steps_of(&mb));
        let mut names: Vec<String> = sa.iter().map(|s| s.step.clone()).collect();
        for s in &sb {
            if !names.contains(&s.step) {
                names.push(s.step.clone());
            }
        }
        println!("\n{mode} (medians)");
        println!(
            "  {:<16} {:>9} {:>9} {:>9} {:>7}",
            "step", "base", "new", "delta", "%"
        );
        let fmt = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.1}ms"));
        for name in names {
            let get = |ss: &[StepStats]| ss.iter().find(|s| s.step == name).map(|s| s.median_ms);
            let (x, y) = (get(&sa), get(&sb));
            let (delta, pct) = match (x, y) {
                (Some(x), Some(y)) => (
                    format!("{:+.1}ms", y - x),
                    if x > 0.0 {
                        format!("{:+.0}%", (y - x) / x * 100.0)
                    } else {
                        "-".into()
                    },
                ),
                _ => ("-".into(), "-".into()),
            };
            println!(
                "  {:<16} {:>9} {:>9} {:>9} {:>7}",
                name,
                fmt(x),
                fmt(y),
                delta,
                pct
            );
        }
    }
    Ok(())
}

// ---- bench --------------------------------------------------------------

#[cfg(not(target_os = "macos"))]
fn bench(_: &[String]) -> anyhow::Result<()> {
    anyhow::bail!("macOS only for now: it measures the APFS disk-image backend")
}

#[cfg(target_os = "macos")]
fn bench(args: &[String]) -> anyhow::Result<()> {
    use clove_core::{Clove, Event, NewOptions, RemoveOptions, Silent, Timing};
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    let mut params = Params {
        files: 5000,
        ignored: 20000,
        iterations: 10,
        warmup: 1,
    };
    let mut mode = "both".to_string();
    let mut json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut num = || -> anyhow::Result<usize> {
            let v = it.next().ok_or_else(|| anyhow::anyhow!("{a} needs a value"))?;
            v.parse().map_err(|_| anyhow::anyhow!("{a}: not a number: {v}"))
        };
        match a.as_str() {
            "--files" => params.files = num()?,
            "--ignored" => params.ignored = num()?,
            "--iterations" => params.iterations = num()?.max(1),
            "--warmup" => params.warmup = num()?,
            "--mode" => mode = it.next().cloned().unwrap_or_default(),
            "--json" => json = true,
            _ => anyhow::bail!(
                "unknown argument {a}\nusage: bench_new [--files N] [--ignored N] [--iterations N] [--warmup N] [--mode spare|cold|both] [--json]\n       bench_new compare BASE.json NEW.json"
            ),
        }
    }
    let modes: &[&str] = match mode.as_str() {
        "both" => &["cold", "spare"],
        "spare" => &["spare"],
        "cold" => &["cold"],
        m => anyhow::bail!("--mode: expected spare, cold or both, got {m}"),
    };

    let tmp = tempfile::Builder::new()
        .prefix("clove-bench")
        .tempdir_in(std::env::temp_dir())?;
    let t = tmp.path().canonicalize()?;
    let _unmount = UnmountOnDrop(t.clone());
    // SAFETY: single-threaded here, before any clove call.
    unsafe {
        std::env::set_var("CLOVE_HOME", t.join("state"));
        std::env::set_var("CLOVE_CLONE_ROOT", t.join("clones"));
        std::env::set_var("CLOVE_CONFIG", t.join("no-user-config.toml"));
        std::env::set_var("CLOVE_NO_SERVICE", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1");
        for (k, v) in [
            ("GIT_AUTHOR_NAME", "bench"),
            ("GIT_AUTHOR_EMAIL", "bench@localhost"),
            ("GIT_COMMITTER_NAME", "bench"),
            ("GIT_COMMITTER_EMAIL", "bench@localhost"),
        ] {
            std::env::set_var(k, v);
        }
        // Ctrl-C stops between iterations instead of killing the process, so the
        // images it attached still get ejected.
        libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t);
    }

    eprintln!(
        "fixture: {} files, {} ignored, in {}",
        params.files,
        params.ignored,
        t.display()
    );
    let root = make_fixture(&t, &params)?;
    let mut c = Clove::discover(&root)?;
    let start = Instant::now();
    c.init(&Silent)?;
    let init_ms = start.elapsed().as_secs_f64() * 1000.0;
    eprintln!("init: {init_ms:.0} ms");

    let seen: Mutex<Vec<Timing>> = Mutex::new(vec![]);
    let reporter = |e: Event| {
        if let Event::Done { step, took } = e {
            seen.lock().unwrap().push(Timing {
                step,
                ms: took.as_secs_f64() * 1000.0,
            });
        }
    };
    let take = || std::mem::take(&mut *seen.lock().unwrap());

    let mut results = vec![];
    let mut i = 0usize;
    'modes: for &m in modes {
        c.config.spare = m == "spare";
        if m == "cold" {
            c.discard_spare(false)?;
        }
        // Step name -> samples, in first-seen order.
        let mut samples: Vec<(String, Vec<f64>)> = vec![];
        for n in 0..params.warmup + params.iterations {
            if INTERRUPTED.load(Ordering::Relaxed) {
                eprintln!("interrupted");
                break 'modes;
            }
            // The CLI refills in the background after `new`; here it is untimed.
            if m == "spare" {
                let state = c.fill_spare(true)?;
                anyhow::ensure!(
                    state == clove_core::spare::SpareState::Ready(1),
                    "spare not ready: {state:?}"
                );
            }
            i += 1;
            let branch = format!("bench/{i}");
            take();
            let started = Instant::now();
            let info = c.new_clone(
                &NewOptions {
                    branch: Some(branch),
                    fetch: Some(false),
                    ..Default::default()
                },
                &reporter,
            )?;
            let new_ms = started.elapsed().as_secs_f64() * 1000.0;
            // "other" is the time outside any reported step, where an unreported
            // regression would otherwise hide.
            let finish = |row: &mut Vec<Timing>, prefix: &str, tag: &str, steps: Vec<Timing>, total: f64| {
                let timed: f64 = steps.iter().map(|t| t.ms).sum();
                row.extend(steps.into_iter().map(|t| Timing {
                    step: format!("{prefix}{}", t.step),
                    ms: t.ms,
                }));
                row.push(Timing {
                    step: format!("{tag} other"),
                    ms: (total - timed).max(0.0),
                });
                row.push(Timing {
                    step: format!("{tag} total"),
                    ms: total,
                });
            };
            let mut row = vec![];
            finish(&mut row, "", "new", take(), new_ms);
            let started = Instant::now();
            c.remove(&info.name, &RemoveOptions::default(), &reporter)?;
            let rm_ms = started.elapsed().as_secs_f64() * 1000.0;
            finish(&mut row, "rm ", "rm", take(), rm_ms);
            let warm = n < params.warmup;
            eprintln!(
                "{m} {}{}: new {new_ms:.0} ms, rm {rm_ms:.0} ms",
                n + 1,
                if warm { " (warmup)" } else { "" }
            );
            if warm {
                continue;
            }
            for t in row {
                match samples.iter_mut().find(|(s, _)| *s == t.step) {
                    Some((_, v)) => v.push(t.ms),
                    None => samples.push((t.step, vec![t.ms])),
                }
            }
        }
        results.push(ModeResult {
            mode: m.to_string(),
            steps: samples.into_iter().map(|(s, v)| stats(&s, v)).collect(),
        });
    }
    c.discard_spare(false)?;

    let report = Report {
        bench: "clove-new".into(),
        clove_version: env!("CARGO_PKG_VERSION").into(),
        clove_commit: cmd_out(
            Path::new(env!("CARGO_MANIFEST_DIR")),
            "git",
            &["rev-parse", "--short", "HEAD"],
        ),
        machine: machine(),
        params,
        init_ms,
        modes: results,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        print_report(&report, &mut std::io::stderr())?;
    } else {
        print_report(&report, &mut std::io::stdout())?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A bare origin and a checkout of it: `files` tracked files, a lockfile whose
/// warm step makes `ignored` files under node_modules, and an always-run setup.
#[cfg(target_os = "macos")]
fn make_fixture(t: &Path, p: &Params) -> anyhow::Result<std::path::PathBuf> {
    let sh = |dir: &Path, script: &str| -> anyhow::Result<()> {
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(dir)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "{script}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    let write_tree = |dir: &Path, n: usize, ext: &str| -> anyhow::Result<()> {
        for i in 0..n {
            let d = dir.join(format!("d{:02}", i % 64));
            if i < 64 {
                std::fs::create_dir_all(&d)?;
            }
            std::fs::write(
                d.join(format!("f{i:06}.{ext}")),
                format!("// file {i}\n{}\n", "x".repeat(i % 512)),
            )?;
        }
        Ok(())
    };

    let template = t.join("node_modules-template");
    write_tree(&template, p.ignored, "js")?;
    let config = format!(
        r#"image_size = "4G"
[refresh]
auto = false
[[step]]
name = "deps"
warm = "cp -R {} node_modules"
setup = "rm -rf node_modules && cp -R {} node_modules"
watch = ["package-lock.json"]
[[step]]
name = "env"
setup = "echo ok > .bench-env"
"#,
        template.display(),
        template.display()
    );

    let remote = t.join("remote.git");
    sh(t, &format!("git init -q --bare -b main {}", remote.display()))?;
    let seed = t.join("seed");
    sh(t, &format!("git clone -q {} seed", remote.display()))?;
    std::fs::write(seed.join(".clove.toml"), config)?;
    std::fs::write(seed.join(".gitignore"), "node_modules/\n.env\n.bench-env\n")?;
    std::fs::write(seed.join("package-lock.json"), "{}\n")?;
    write_tree(&seed.join("src"), p.files, "ts")?;
    sh(
        &seed,
        "git add -A && git commit -qm init && git push -q origin main",
    )?;
    sh(t, &format!("git clone -q {} app", remote.display()))?;
    let root = t.join("app");
    std::fs::write(root.join(".env"), "SECRET=1\n")?;
    Ok(root)
}

/// Ejects every volume mounted under the bench dir, on success, error or panic.
#[cfg(target_os = "macos")]
struct UnmountOnDrop(std::path::PathBuf);

#[cfg(target_os = "macos")]
impl Drop for UnmountOnDrop {
    fn drop(&mut self) {
        let Ok(out) = Command::new("mount").output() else {
            return;
        };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((dev, rest)) = line.split_once(" on ")
                && let Some((point, _)) = rest.split_once(" (")
                && point.starts_with(&*self.0.to_string_lossy())
            {
                let _ = Command::new("diskutil")
                    .args(["unmount", "force", point])
                    .output();
                // By device: once unmounted, the path names nothing to eject.
                let _ = Command::new("diskutil").args(["eject", dev]).output();
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn cmd_out(dir: &Path, cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).current_dir(dir).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

#[cfg(target_os = "macos")]
fn machine() -> String {
    let here = Path::new("/");
    let sysctl = |k: &str| cmd_out(here, "sysctl", &["-n", k]);
    let mem = sysctl("hw.memsize")
        .and_then(|b| b.parse::<u64>().ok())
        .map(|b| format!("{} GB", b >> 30));
    [
        sysctl("hw.model"),
        sysctl("machdep.cpu.brand_string"),
        mem,
        cmd_out(here, "sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}
