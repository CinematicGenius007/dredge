# dredge

dredge shows what is using your disk space. It is a read-only disk-space explorer with two
front ends over one engine: a command-line tool that prints a readable view on a terminal and
JSON to scripts, and a stdio MCP server for AI agents.

Supported platforms: Windows, macOS and Linux. Windows is the primary development platform;
macOS and Linux run the same code. CI builds, lints and tests on all three.

Status: early development.

## Read-only

- dredge writes, and on request removes, only its own snapshot files, in `DREDGE_DATA_DIR` or
  the OS local data directory.
- It never deletes, moves or modifies any other file.
- It does not follow symlinks or junctions, and it does not download cloud placeholders.
- It makes no network connections and sends no telemetry.
- Sizes are allocated bytes (space on disk). Hard links count once.

Read [SECURITY.md](SECURITY.md) for what counts as a security issue.

## Install

Windows, with [Scoop](https://scoop.sh):

```powershell
scoop bucket add cinematicgenius https://github.com/CinematicGenius007/scoop-bucket
scoop install cinematicgenius/dredge
```

macOS, with [Homebrew](https://brew.sh):

```bash
brew install CinematicGenius007/tap/dredge
```

Release builds are unsigned: Windows Smart App Control blocks unsigned programs. Archives and `SHA256SUMS` are also on the
[releases page](https://github.com/CinematicGenius007/dredge/releases), including a Linux x64 build.

From source, with Cargo, in a clone of this repository:

```bash
cargo install --path crates/dredge-cli
dredge --version
```

[docs/INSTALL.md](docs/INSTALL.md) has the full steps for each OS, the Windows upgrade
procedure, MCP registration, and snapshot locations.

## Usage

Run `dredge` on its own to browse the current folder: it scans the folder the first time and
then opens it, largest first. The commands below answer one question each and read saved
snapshots, so run `dredge scan` on a path first.

```bash
dredge scan ~/Downloads              # scan and save a snapshot
dredge volumes                       # volumes, free space, snapshot age
dredge browse ~ --limit 5            # children of a path, largest first
dredge largest ~ --ext log --min-bytes 1048576 --limit 10
dredge types ~ --limit 10            # space by file extension
dredge categories ~                  # space by kind: developer, caches, photos, ...
dredge insights ~                    # regenerable space, with a command to review (never run)
dredge detail ~/Library              # everything known about one path
dredge --json browse ~ | jq .        # JSON (the default when piped)
dredge --pretty browse ~             # indented JSON
```

On a terminal each command prints the answer first, one table, how old the snapshot is, and
the next command to run. For example:

```
$ dredge browse ~/proj
4.2 GiB in ~/proj/ · 2 items, largest first

       SIZE   SHARE              NAME
    3.1 GiB   73.8%  ━━━━━━━───  node_modules/
    1.1 GiB   26.2%  ━━━───────  assets/

snapshot 2 hours old
Next  dredge browse ~/proj/node_modules  go into the largest folder
      dredge largest ~/proj  the biggest files below
```

Piped or redirected, or with `--json`, the same command prints one JSON document. The rules for
this view are in [docs/UX.md](docs/UX.md).

Other commands: `dredge snapshots` lists saved snapshots, `dredge doctor` checks snapshot and environment health, `dredge completions bash` prints shell completions, and `dredge schema` prints the JSON
Schema of every output document.

### Space used by dredge itself

Snapshots take about 6 bytes per scanned file or folder on disk, so a home directory of 8 million
entries is close to 50 MB. `dredge snapshots` shows the total and marks snapshots no query will
use: `shadowed_by` names a newer snapshot that covers the same paths (you scanned `~/code/app`,
then `~`), and `root_exists: false` means the folder is gone.

```bash
dredge snapshots                     # each snapshot, the total, and what is prunable
dredge forget --prune --dry-run      # what --prune would remove; removes nothing
dredge forget --prune                # remove shadowed, deleted-root and unreadable snapshots
dredge forget ~/code/app             # remove the snapshot of one root
dredge forget --all                  # remove every snapshot
```

`forget` removes only files in the data directory that carry dredge's snapshot header (and temp
files from interrupted writes, older than an hour). A snapshot of a drive that is not plugged in
is kept by `--prune`. Set `DREDGE_MAX_DATA` (for example `500M`) to cap the data directory: after
each scan dredge removes unused snapshots, then the oldest, and never the one it just wrote. The
cap is off by default, and when set it applies to MCP `disk_scan` too. `forget` itself is not
available over MCP.

Global flags: `--json`, `--pretty`, `--verbose` (every extra field on each row), and `--data-dir <DIR>`.
`dredge scan` also takes `--threads <N>` and `--quiet`.

### Browsing (`dredge` or `dredge tui`)

`dredge` with no command, on a terminal, opens an interactive browser on the current folder.
`dredge tui [path]` opens it on another path; with no path it uses the first of
`DREDGE_FOCUS_ROOTS`, else the current directory. With no snapshot yet it scans the path first, in
the background at low priority. Its folders fill in largest first while the scan runs, and the
browser opens when it finishes.

```
  dredge › ~/Development                         Data · apfs · scanned 2 h ago
  316.1 GiB · 8 items, largest first
  █ developer   █ other   █ photos   █ movies

  ▌ 215.4 GiB   68%  ████████████████────────  nebula/
     58.2 GiB   18%  ████────────────────────  scratch/
     21.0 GiB    7%  ██──────────────────────  archive/

  ◆ 41.8 GiB reclaimable in nebula/dredge/target/                     i all 12
  ↵ open   ← back   / filter   tab kinds   i insights          ? help   q quit
```

Each row is a folder: its size, its share of this folder, and a bar whose length is that share
and whose colors are the kinds of data inside it (developer files, photos, caches, …). The line
above the rows names the colors. With `NO_COLOR` each kind is drawn with its own character
instead (`=` developer, `+` photos, `!` other, …).

| Key | Action |
|---|---|
| `↑` `↓` or `j` `k` | move; `PgUp` `PgDn` `Home` `End` jump |
| `Enter`, `→` or `l` | open the folder |
| `←`, `h`, `Backspace` or `Esc` | back up one folder (`Esc` clears a filter first) |
| `/` | filter this folder by name |
| `~` | back to the root |
| `Tab` | space by kind, with the largest paths of each; `Enter` shows a path in its folder |
| `i` | cleanup hints with the suggested command; `Enter` shows the path in its folder |
| `y` | copy the selected path, or a hint's command, to the clipboard (OSC 52); never run |
| `r` | rescan in the background at low priority; `Esc` at the root cancels (nothing is saved) |
| `?` | help |
| `q` or `Ctrl-C` | quit |

The browser is a default cargo feature; build the CLI with `--no-default-features` to leave it
out (`mcp` stays).

Piped output (or `--json`) is one JSON document on stdout. Progress and error text go to stderr. A failed command
exits nonzero and prints a document with `kind: "error"`. The shape of each document is in
[docs/OUTPUT_SCHEMA.md](docs/OUTPUT_SCHEMA.md). Lists are sorted by allocated size, largest
first, and default to 10 rows.

## MCP server

`dredge mcp` runs a read-only MCP server on stdin and stdout. Its tools are `disk_volumes`,
`disk_scan`, `disk_job_status`, `disk_browse`, `disk_largest`, `disk_types`, `disk_categories`,
`disk_insights`, `disk_detail` and `disk_doctor`.
`disk_scan` runs a scan in the background, and `disk_job_status` reports on it. To register the
server with an agent client, see [docs/INSTALL.md](docs/INSTALL.md).

## Configuration

| Variable | Purpose |
|---|---|
| `DREDGE_FOCUS_ROOTS` | Roots you mostly work in, as a path list (`;` on Windows, `:` elsewhere). `dredge scan` with no path scans them. |
| `DREDGE_DATA_DIR` | Snapshot directory. |
| `DREDGE_MAX_DATA` | Optional size cap for the snapshot directory, such as `500M` or `2G` (binary units). Off by default. |
| `DREDGE_MCP_IDLE_SECS` | Seconds before the MCP server drops its loaded index (default 120). |

## Documentation

- [docs/ROADMAP.md](docs/ROADMAP.md): phases and what each one delivers.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crates, data flow, and design decisions.
- [docs/OUTPUT_SCHEMA.md](docs/OUTPUT_SCHEMA.md): the output contract.
- [docs/UX.md](docs/UX.md): how commands and the TUI look on a terminal.
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md): scan speed and memory.
- [docs/INSTALL.md](docs/INSTALL.md): install, upgrade and MCP registration.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md). Report vulnerabilities
privately, as described in [SECURITY.md](SECURITY.md). Participation is governed by the
[Code of Conduct](CODE_OF_CONDUCT.md).

## License

MIT. See [LICENSE](LICENSE).
