//! `dredge`: thin CLI over `dredge-core`. Every data command prints one JSON document on
//! stdout when stdout is not a terminal (or with `--json`/`--pretty`), and a readable view
//! (RFC 0003, docs/UX.md) when it is; progress and error text go to stderr. `tui` draws on
//! the terminal instead (errors still go to stderr with a nonzero exit); plain `dredge` on a
//! terminal opens it on the current folder.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use dredge_core::output::schema_json;
use dredge_core::util::human_bytes;
use dredge_core::{Engine, EngineConfig, Error, Forget, Output, Query, ScanOptions, ScanProgress};
use dredge_render::{Caps, ColorTier, Glyphs};
use dredge_scan::WalkScanner;

#[derive(Parser)]
#[command(
    name = "dredge",
    version,
    about = "Find what is using your disk space.",
    long_about = "Find what is using your disk space.\n\nOn a terminal, commands print a readable view. \
Piped, redirected, or with --json, they print one JSON document (see `dredge schema`). \
With no command on a terminal, dredge opens the interactive browser on the current folder."
)]
struct Cli {
    /// Print JSON even on a terminal (always JSON when piped).
    #[arg(long, global = true)]
    json: bool,
    /// Print indented JSON.
    #[arg(long, global = true)]
    pretty: bool,
    /// Include every extra field on each row.
    #[arg(long, global = true)]
    verbose: bool,
    /// Snapshot directory (default: $DREDGE_DATA_DIR or the OS local data directory).
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List volumes with free space, snapshot age, and the configured focus roots.
    Volumes,
    /// List saved snapshots, their total size, and which ones no query uses.
    Snapshots,
    /// Remove dredge's own snapshot files. Touches nothing outside the data directory.
    #[command(group(clap::ArgGroup::new("what").required(true).args(["roots", "prune", "all"])))]
    Forget {
        /// Remove the snapshot rooted at each path (exactly that root, not nested ones).
        roots: Vec<String>,
        /// Remove snapshots no query uses (shadowed by a newer covering snapshot, root gone,
        /// unreadable) and temp files left by interrupted writes.
        #[arg(long)]
        prune: bool,
        /// Remove every snapshot.
        #[arg(long)]
        all: bool,
        /// List what would be removed and remove nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Check snapshot storage, focus roots, and available disk space.
    Doctor,
    /// Print shell completion scripts.
    Completions { shell: CompletionShell },
    /// Scan paths and save a snapshot. With no path, scans $DREDGE_FOCUS_ROOTS.
    /// Several paths print one JSON document per line.
    Scan {
        paths: Vec<String>,
        /// Worker threads (default: logical cores, at most 4 on macOS).
        #[arg(long)]
        threads: Option<usize>,
        /// Do not print progress to stderr.
        #[arg(long)]
        quiet: bool,
    },
    /// List the children of a path, largest first.
    Browse {
        path: String,
        /// Rows to return (default 10).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Largest files under a path.
    Largest {
        path: String,
        /// Only files with this extension, e.g. `log`.
        #[arg(long)]
        ext: Option<String>,
        /// Only files at least this many allocated bytes.
        #[arg(long, value_name = "BYTES")]
        min_bytes: Option<u64>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Space by file extension under a path.
    Types {
        path: String,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Space by category (developer, caches, photos, ...) under a path.
    Categories {
        path: String,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Cleanup hints with suggested commands as text. dredge never runs them.
    Insights {
        path: String,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Everything known about one path.
    Detail { path: String },
    /// Browse space interactively in the terminal (not JSON). Needs a terminal on stdout.
    Tui {
        /// Root to explore (default: the first of $DREDGE_FOCUS_ROOTS, else the current directory).
        path: Option<String>,
    },
    /// Print the JSON Schema of every output document.
    Schema,
    /// Run the read-only MCP server on stdin/stdout.
    Mcp {
        /// Drop the loaded index after this many idle seconds (default 120, or $DREDGE_MCP_IDLE_SECS).
        #[arg(long)]
        idle_timeout_secs: Option<u64>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

/// Decides the color tier: plain text when `NO_COLOR` is set or the stream is not a terminal.
fn resolve_color(
    no_color: bool,
    is_tty: bool,
    colorterm: Option<&str>,
    term: Option<&str>,
) -> ColorTier {
    if no_color || !is_tty {
        ColorTier::None
    } else if matches!(colorterm, Some("truecolor" | "24bit")) {
        ColorTier::TrueColor
    } else if term.is_some_and(|t| t.contains("256color")) {
        ColorTier::Ansi256
    } else {
        ColorTier::Ansi16
    }
}

/// Terminal width: `$COLUMNS`, else the size the terminal reports, else 80.
fn term_width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.trim().parse().ok())
        .or_else(|| {
            crossterm::terminal::size()
                .ok()
                .map(|(w, _)| usize::from(w))
        })
        .filter(|w| *w > 0)
        .unwrap_or(80)
}

/// The human view's style for a stream: color only on a terminal and without `NO_COLOR`.
fn human_style(is_tty: bool) -> dredge_render::human::Style {
    let env = |k: &str| std::env::var(k).ok();
    let color = resolve_color(
        std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        is_tty,
        env("COLORTERM").as_deref(),
        env("TERM").as_deref(),
    );
    let glyphs = if env("TERM").as_deref() == Some("dumb") {
        Glyphs::Ascii
    } else {
        Glyphs::Unicode
    };
    dredge_render::human::Style {
        caps: Caps { color, glyphs },
        width: term_width(),
        home: dirs_home(),
    }
}

fn dirs_home() -> Option<String> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|h| h.to_string_lossy().into_owned())
        .filter(|h| !h.is_empty())
}

/// Human mode: the view on stdout, errors as `✗ message` and `fix hint` on stderr.
fn emit_human(out: &Output, first: bool) {
    if let Output::Error(e) = out {
        let st = human_style(std::io::stderr().is_terminal());
        let mut stderr = std::io::stderr().lock();
        for line in dredge_render::human::render_error(&e.error, &st) {
            let _ = writeln!(stderr, "{line}");
        }
        return;
    }
    let st = human_style(true);
    let mut stdout = std::io::stdout().lock();
    if !first {
        let _ = writeln!(stdout);
    }
    for line in dredge_render::human::render_human(out, &st) {
        // A closed pipe is not an error worth reporting.
        if writeln!(stdout, "{line}").is_err() {
            break;
        }
    }
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("dredge: {msg}");
    ExitCode::from(1)
}

/// Root for `dredge tui` when no path is given: the first focus root, else the cwd.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
/// The folder the TUI opens, made absolute the way the engine stores paths, so the TUI can
/// compare it with the paths its listings carry.
fn tui_root(path: Option<String>, focus_roots: &[String]) -> Result<String, String> {
    let cwd = std::env::current_dir()
        .map(|p| dredge_core::util::strip_verbatim(&p.to_string_lossy()))
        .map_err(|e| format!("cannot read the current directory: {e}"))?;
    let chosen = path
        .or_else(|| focus_roots.first().cloned())
        .unwrap_or_else(|| cwd.clone());
    Ok(dredge_core::util::absolutize(&chosen, &cwd))
}

#[cfg(feature = "tui")]
fn run_tui(cfg: EngineConfig, path: Option<String>) -> ExitCode {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return fail(
            "`dredge tui` needs a terminal on stdin and stdout; use the JSON commands in scripts",
        );
    }
    let root = match tui_root(path, &cfg.focus_roots) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let engine = std::sync::Arc::new(Engine::new(cfg));
    match dredge_tui::run(engine, std::sync::Arc::new(WalkScanner), root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

#[cfg(not(feature = "tui"))]
fn run_tui(_cfg: EngineConfig, _path: Option<String>) -> ExitCode {
    fail("this build of dredge has no terminal UI (built without the `tui` feature); reinstall with default features")
}

const DEFAULT_IDLE_SECS: u64 = 120;

fn run_mcp(cfg: EngineConfig, idle_secs: Option<u64>) -> ExitCode {
    let idle_secs = idle_secs
        .or_else(|| {
            std::env::var("DREDGE_MCP_IDLE_SECS")
                .ok()?
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or(DEFAULT_IDLE_SECS);
    match dredge_mcp::serve(cfg, Duration::from_secs(idle_secs)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dredge: mcp server failed: {e}");
            ExitCode::from(1)
        }
    }
}

fn emit(out: &Output, pretty: bool) {
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`| head`) is not an error worth reporting.
    let _ = writeln!(stdout, "{}", out.render(pretty));
    if let Output::Error(e) = out {
        eprintln!("dredge: {}", e.error.message);
        if let Some(h) = &e.error.hint {
            eprintln!("hint: {h}");
        }
    }
}

fn scan_one(engine: &Engine, path: &str, threads: Option<usize>, show_progress: bool) -> Output {
    let progress = ScanProgress::default();
    let opts = ScanOptions { threads };
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        if show_progress {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let p = progress.snapshot();
                    eprint!(
                        "\rscanning {path}  {} files · {} folders · {}   ",
                        p.files,
                        p.dirs,
                        human_bytes(p.allocated_bytes)
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
                eprint!("\r{:width$}\r", "", width = 100);
            });
        }
        let r = engine.scan(&WalkScanner, path, &opts, &progress);
        done.store(true, Ordering::Relaxed);
        r
    });
    match result {
        Ok(out) => Output::Scan(out),
        Err(e) => Output::from_error(&e),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = EngineConfig::from_env(cli.data_dir, cli.verbose);
    let engine = Engine::new(cfg.clone());

    let Some(command) = cli.command else {
        // Bare `dredge`: the browser on a terminal. Anywhere else, or when JSON was asked for,
        // the usage text on stderr, so stdout stays for JSON.
        let terminal = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
        if terminal && !cli.json && !cli.pretty {
            return run_tui(cfg, Some(".".into()));
        }
        eprint!("{}", Cli::command().render_help());
        return ExitCode::from(2);
    };
    let outputs: Vec<Output> = match command {
        Command::Schema => {
            println!("{}", schema_json(cli.pretty));
            return ExitCode::SUCCESS;
        }
        Command::Completions { shell } => {
            let shell = match shell {
                CompletionShell::Bash => clap_complete::Shell::Bash,
                CompletionShell::Zsh => clap_complete::Shell::Zsh,
                CompletionShell::Fish => clap_complete::Shell::Fish,
                CompletionShell::Powershell => clap_complete::Shell::PowerShell,
                CompletionShell::Elvish => clap_complete::Shell::Elvish,
            };
            clap_complete::generate(shell, &mut Cli::command(), "dredge", &mut std::io::stdout());
            return ExitCode::SUCCESS;
        }
        Command::Mcp { idle_timeout_secs } => return run_mcp(cfg, idle_timeout_secs),
        Command::Tui { path } => return run_tui(cfg, path),
        Command::Volumes => vec![engine.run(&Query::Volumes)],
        Command::Snapshots => vec![engine.run(&Query::Snapshots)],
        Command::Forget {
            roots,
            prune,
            all,
            dry_run,
        } => {
            let what = if all {
                Forget::All
            } else if prune {
                Forget::Prune
            } else {
                Forget::Roots(roots)
            };
            vec![engine
                .forget(&what, dry_run)
                .map(Output::Forget)
                .unwrap_or_else(|e| Output::from_error(&e))]
        }
        Command::Doctor => vec![engine.run(&Query::Doctor)],
        Command::Browse { path, limit } => vec![engine.run(&Query::Browse { path, limit })],
        Command::Largest {
            path,
            ext,
            min_bytes,
            limit,
        } => vec![engine.run(&Query::Largest {
            path,
            ext,
            min_bytes,
            limit,
        })],
        Command::Types { path, limit } => vec![engine.run(&Query::Types { path, limit })],
        Command::Categories { path, limit } => vec![engine.run(&Query::Categories { path, limit })],
        Command::Insights { path, limit } => vec![engine.run(&Query::Insights { path, limit })],
        Command::Detail { path } => vec![engine.run(&Query::Detail { path })],
        Command::Scan {
            paths,
            threads,
            quiet,
        } => {
            let targets: Vec<String> = if paths.is_empty() {
                engine.focus_roots().to_vec()
            } else {
                paths
            };
            if targets.is_empty() {
                vec![Output::from_error(&Error::InvalidArgument(
                    "no path given and DREDGE_FOCUS_ROOTS is not set".into(),
                ))]
            } else {
                let show = !quiet && std::io::stderr().is_terminal();
                targets
                    .iter()
                    .map(|p| scan_one(&engine, p, threads, show))
                    .collect()
            }
        }
    };

    // Rule 7 (docs/UX.md): anything but a terminal gets the JSON, byte for byte.
    let human = !cli.json && !cli.pretty && std::io::stdout().is_terminal();
    let mut failed = false;
    for (i, o) in outputs.iter().enumerate() {
        failed |= o.is_error();
        if human {
            emit_human(o, i == 0);
        } else {
            emit(o, cli.pretty);
        }
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_root_prefers_arg_then_focus_then_cwd() {
        // Absolute paths built from the working directory, so they are absolute on Windows too.
        let cwd = dredge_core::util::current_dir_string();
        let sep = std::path::MAIN_SEPARATOR;
        let at = |name: &str| format!("{cwd}{sep}{name}");
        let roots = vec![at("f1"), at("f2")];
        assert_eq!(tui_root(Some(at("x")), &roots).unwrap(), at("x"));
        assert_eq!(tui_root(None, &roots).unwrap(), at("f1"));
        assert_eq!(tui_root(None, &[]).unwrap(), cwd);
        // Relative paths become absolute, as the engine stores them.
        assert_eq!(tui_root(Some(".".into()), &[]).unwrap(), cwd);
        assert_eq!(tui_root(Some("a/../b".into()), &[]).unwrap(), at("b"));
    }

    #[test]
    fn color_detection() {
        let t = resolve_color;
        assert_eq!(t(true, true, Some("truecolor"), None), ColorTier::None);
        assert_eq!(t(false, false, Some("truecolor"), None), ColorTier::None);
        assert_eq!(t(false, true, Some("24bit"), None), ColorTier::TrueColor);
        assert_eq!(
            t(false, true, None, Some("xterm-256color")),
            ColorTier::Ansi256
        );
        assert_eq!(t(false, true, None, Some("xterm")), ColorTier::Ansi16);
        assert_eq!(t(false, true, None, None), ColorTier::Ansi16);
    }
}
