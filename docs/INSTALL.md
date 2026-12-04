# Installing and upgrading dredge

## Package managers

Windows, with Scoop:

```powershell
scoop bucket add cinematicgenius https://github.com/CinematicGenius007/scoop-bucket
scoop install cinematicgenius/dredge
```

macOS, with Homebrew:

```bash
brew install CinematicGenius007/tap/dredge
```

Release builds are unsigned: Windows Smart App Control blocks unsigned programs.

With either one, `dredge` is on `PATH`, so register the MCP server with
`claude mcp add dredge --scope user -- dredge mcp`. The rest of this page covers installing from
source.

## From source

The sections from here up to "macOS and Linux" are for Windows and use PowerShell. If `cargo` is not
found, open a new terminal so `PATH` picks up `~\.cargo\bin`. macOS and Linux have their own
section below.

## First install

```powershell
cd C:\path\to\dredge
cargo install --path crates\dredge-cli
dredge --version
```

This builds an optimized binary and puts `dredge.exe` in `~\.cargo\bin`.

Register it as an MCP server for Claude Code, with your focus roots:

```powershell
claude mcp add dredge --scope user -e "DREDGE_FOCUS_ROOTS=C:\work;C:\" -- "$env:USERPROFILE\.cargo\bin\dredge.exe" mcp
```

Scan the focus roots once so agents have data on their first call:

```powershell
$env:DREDGE_FOCUS_ROOTS = "C:\work;C:\"
dredge scan
```

## Upgrading (the "Access is denied" problem)

Every agent session that uses the MCP server runs its own `dredge.exe mcp` process from
`~\.cargo\bin\dredge.exe`. Windows cannot overwrite an exe that is running, so
`cargo install` fails at the last step:

```
error: failed to move `...\cargo-installXXXX\dredge.exe` to `...\.cargo\bin\dredge.exe`
Caused by:
  Access is denied. (os error 5)
```

This happens on **every** reinstall while any session that uses dredge is open. Pick one fix.

### The script (does Option A or B for you)

```powershell
cd C:\path\to\dredge
.\scripts\update.ps1          # rename the running exe aside, then install (sessions keep running)
.\scripts\update.ps1 -Stop    # end every dredge process first, then install
.\scripts\update.ps1 -Pull    # git pull --ff-only first (combine with either)
```

`-Stop` disconnects the dredge MCP server in every session that uses it, and those sessions must
be restarted or reconnect the server to get dredge back. Use it only when no session is
mid-task. The default mode interrupts nothing. If PowerShell blocks the script, run it as
`powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\update.ps1`.

The two manual options below are what the script does.

### Option A: rename the running exe, then install (no sessions need to close)

Windows allows renaming a running exe, just not overwriting it.

```powershell
$bin = "$env:USERPROFILE\.cargo\bin"

# Remove leftovers from earlier upgrades (skips any still in use)
Get-ChildItem $bin -Filter "dredge.old*.exe" | ForEach-Object {
    try { Remove-Item $_.FullName -ErrorAction Stop } catch {}
}

# Move the running exe out of the way, then install the new one
Rename-Item "$bin\dredge.exe" "dredge.old.$(Get-Date -Format HHmmss).exe"
cd C:\path\to\dredge
cargo install --path crates\dredge-cli
dredge --version
```

Sessions that were already running keep using the old code until they end. New sessions pick up
the new binary. The `dredge.old.*.exe` files are harmless; the cleanup step at the top removes
them on a later upgrade once those sessions have ended.

### Option B: end the sessions first

1. See what is running:
   ```powershell
   Get-Process dredge | Select-Object Id, StartTime, Path
   ```
2. Close the agent sessions that use dredge (or restart them), so their `dredge mcp` processes
   exit. Do not kill the processes by hand unless you know which session owns each one.
3. Run `cargo install --path crates\dredge-cli`.

### Check that it worked

```powershell
dredge --version
Get-Process dredge | Select-Object Id, StartTime, Path
```

A session started after the upgrade runs the new binary. A session started before it still runs
the old one.

## macOS and Linux

CI builds, lints and tests on both on every push, and the macOS install and scan path has been run on a real Mac.

Install Rust with `rustup` (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`,
then `rustup set profile minimal` and `rustup component add clippy rustfmt`). On Linux you also
need a C compiler (`build-essential` on Debian/Ubuntu), because `zstd` compiles C code; macOS
needs the Xcode command line tools (`xcode-select --install`).

```bash
cd /path/to/dredge
cargo install --path crates/dredge-cli
dredge --version

claude mcp add dredge --scope user -e "DREDGE_FOCUS_ROOTS=/srv/app:/" -- "$HOME/.cargo/bin/dredge" mcp
```

`DREDGE_FOCUS_ROOTS` is a `:`-separated path list on these systems.

Upgrading does not hit the Windows "Access is denied" problem: Unix lets `cargo install` replace
a running binary. The script wraps the same steps as Windows:

```bash
./scripts/update.sh           # reinstall; running sessions keep the old version until they end
./scripts/update.sh --pull    # git pull --ff-only first
./scripts/update.sh --stop    # end every dredge process first (disconnects live MCP sessions)
```

Snapshots live in `~/.local/share/dredge` on Linux and `~/Library/Application Support/dredge`
on macOS (or `DREDGE_DATA_DIR` if set). `dredge snapshots` shows how much space they take, and
`dredge forget --prune` removes the ones no query uses (see the README).

## Cleaning up

```powershell
# Old renamed binaries (only the ones no session is using can be deleted)
Get-ChildItem "$env:USERPROFILE\.cargo\bin" -Filter "dredge.old*.exe" | Remove-Item

# Build output inside the repo (rebuilt on demand)
cd C:\path\to\dredge
cargo clean
```

Snapshots live in `%LOCALAPPDATA%\dredge` (or `DREDGE_DATA_DIR` if set). `dredge snapshots`
shows how much space they take; `dredge forget --prune` removes the ones no query uses,
`dredge forget <root>` one root's, and `dredge forget --all` every one. A rescan replaces a
root's snapshot, so none of this is needed for a fresh scan.

## Prebuilt release binaries

Tagged releases attach archives for Windows x64, macOS Apple Silicon, macOS Intel, and Linux x64 to the GitHub Releases page. Download the archive for your platform and `SHA256SUMS`, then verify before extracting:

```powershell
# Windows PowerShell: compare this output with the matching line in SHA256SUMS
(Get-FileHash .\dredge-vX.Y.Z-x86_64-pc-windows-msvc.zip -Algorithm SHA256).Hash.ToLower()
```

```bash
# macOS / Linux
shasum -a 256 -c SHA256SUMS
# Then extract the matching archive, for example:
tar -xzf dredge-vX.Y.Z-aarch64-apple-darwin.tar.gz
```

Replace `X.Y.Z` with the release version. The checksum file is published alongside the archives.

## Shell completions

Print a completion script with `dredge completions <shell>` (bash, zsh, fish, powershell, or elvish). Install it using your shell's standard completion directory:

```bash
# bash (current user)
dredge completions bash > ~/.local/share/bash-completion/completions/dredge
# zsh (ensure this directory is on $fpath)
dredge completions zsh > ~/.zfunc/_dredge
# fish
dredge completions fish > ~/.config/fish/completions/dredge.fish
# PowerShell: add the output to a profile script
dredge completions powershell >> $PROFILE
# elvish
dredge completions elvish > ~/.config/elvish/lib/dredge.elv
```

## winget (planned)

A winget package is **not available yet**. The files in [`docs/packaging/`](packaging/) are
templates with placeholder URLs and hashes, not the published Scoop or Homebrew manifests.
