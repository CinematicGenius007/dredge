# RFC 0004: A folder-first TUI, and rows that carry the color

Status: Accepted

## Summary

`dredge` with no command opens the TUI on the current folder, scanning it first when there is no
snapshot. The TUI starts in that folder's listing, largest first, instead of a dashboard of
categories. Each row has a bar whose length is its share of the folder and whose cells are
colored by the kinds of data inside it. The dithered category bar and `dredge bar` are removed.

## Motivation

People compared the TUI with other disk browsers and found it harder to start with:

- **Setup before the first answer.** `dredge tui` with no snapshot showed an empty screen and
  asked for `r`. Most people expect the tool to look when they open it.
- **Category first, folder second.** The home screen was a bar of categories. The first question
  people ask is "which folder is big here?", and the answer was three keys away.
- **The bar did not say where.** The dithered bar showed proportions between categories, but not
  which folders held them, and its dot density was hard to read as a quantity.
- **Keys meant different things on different screens.** `Enter`, `Esc`, `c`, `g` and `b` each
  changed meaning with the focus. A broken Paths view made this worse.

## Design

- **Start.** `dredge` with no command, on a terminal, runs `dredge tui` on the current folder. Without a terminal it
  prints the usage and exits with 2, as before. With no snapshot the TUI starts a scan of the
  root at once (the same low-priority background scan `r` starts) and shows the honest scan
  screen until it finishes. `Esc` at the root cancels it.
- **Folders fill in while it scans.** The scan screen lists the root's children as the scanner
  reads them, largest first, each with its size and share so far. A row is dim and ends in `…`
  until every folder under it has been listed; then its size is final. Bars stay grey and
  `Enter` waits until the scan finishes, because kinds and the snapshot only exist then. The
  walker keeps one counter per child of the root in `ScanProgress`, so this costs two atomic
  operations per folder.
- **Browse is home.** The screen is one folder: a lead line (`size · N items, largest first`,
  free space on the right at a volume root), a line naming the colors on screen, then one row
  per child: size, share, bar, name. A `../` row goes up. The largest cleanup hint inside the
  folder sits above the footer, with `N here · i all`.
- **Rows carry the color.** A new library method, `Engine::mix_within(root, paths)`, returns
  the bytes per category under each path from the classes already computed for
  `categories`. The TUI draws the bar's length from the share and splits its cells between the
  kinds by their bytes, largest first, sampling each cell at its middle. Partial cells use eighth
  blocks. With `NO_COLOR`, each kind is drawn with its own plain character.
- **Kinds.** `Tab` switches to a list of kinds, each followed by its largest paths. `Enter` on a
  path opens its parent folder with the path selected. This replaces the category dashboard and
  the Paths view.
- **One meaning per key.** `Enter`/`→`/`l` open, `←`/`h`/`Backspace`/`Esc` go back (Esc clears a
  filter first), `/` filters, `~` returns to the root, `Tab` kinds, `i` hints, `y` copies, `r`
  rescans, `?` helps, `q` quits. `c`, `g` and `b` are gone.
- **Removed.** `dredge bar`, its flags (`--color`, `--focus`, `--glyphs`, `--width`), the
  dithered bar and legend in `dredge-render`, its golden tests, and the bar above the
  `categories` table (the table already has a bar per row, in each kind's color). `Ink::Free` and
  the pale tints are gone with it.

## Output change

None. `mix_within` and the live rows in `ScanProgress` are library only, used by the TUI; there is
no new query, CLI flag or MCP tool, and `disk_job_status` is unchanged.
`dredge bar` printed text, not a JSON document, so removing it does not change the schema, and
`schema_version` stays the same. Scripts that called `dredge bar` should use
`dredge categories <path> --json`.

## Read-only and local impact

None. The TUI may now start a scan without a key press. That scan reads the folder the user
opened, at low priority, and writes only the snapshot that `dredge scan` would write.

## Alternatives

- **Keep the dashboard and make `Enter` go to folders.** Still asks people to think in
  categories before folders.
- **A waffle chart of categories** (Paper board, direction B). Readable proportions, but the
  same "not where" problem as the dithered bar.
- **Keep `dredge bar` for scripts.** Its only output was decorative text; `categories --json`
  already gives scripts the numbers.
