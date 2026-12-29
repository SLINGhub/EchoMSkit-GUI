# EchoMSkit

EchoMSkit processes targeted (MRMHR) data from SCIEX Echo MS experiments. It is free and open source under the BSD 3-Clause license, see [LICENSE](LICENSE).

## What it does

The tool takes the following as input: (i) SCIEX `.wiff` files with their `.wiff.scan` data, one per acquisition, (ii) a transition list with Q1 and Q3 masses and (iii) the approximate run time of each sample. The scans are read directly from the SCIEX files, so no vendor software or mzML conversion is needed. The package finds each ejection in the total ion trace, extracts the transition chromatograms from the TOF MS and TOF MS/MS scans, and reports the ion intensities integrated over each sample window.

## Project folder

```
param.txt          settings, see below
transitions.csv    transition list
sample_list.csv    optional names for individual ejections
wiff_dir/          acquisitions, each name.wiff next to name.wiff.scan
```

The GUI sets up a raw SCIEX export when the folder is selected or refreshed: `.wiff`, `.wiff.scan` and `.wiff2` files are moved into `wiff_dir/`, a transition workbook (`.xlsx`, `.xlsm` or `.xls`, named like a transition list or the only one in the folder) is converted to a CSV of the same name, and a missing `param.txt` is written pointing at that CSV. `sample_duration` is read from a seconds token in the acquisition names (`..._30s_...`), otherwise it defaults to 30. Workbooks often hold the acquisition method next to the transitions, so the sheet whose header has both Q1 and Q3 columns is converted. Existing files are never overwritten, and every change is listed in the activity log.

`param.txt` is TOML:

```toml
transition_list = "transitions.csv"
sample_duration = 30   # seconds of signal per ejection, the window width
mass_tolerance = 0.03  # optional, ± Da, applied to every transition
track_mz_drift = false  # optional, keep the target m/z fixed by default
```

The transition list needs a name, Q1 and Q3 column. Columns are matched by header, so SCIEX style sheets (`Name`, `Precursor (Q1) Mass (Da)`, `Fragment (Q3) Mass (Da)`, `XIC Width (Da)`) and plain `Name,Q1,Q3` lists both work. A blank Q3 traces the precursor in the TOF MS scan; otherwise the Q3 mass is extracted from the TOF MS/MS experiment whose precursor is within 0.5 Da of Q1.

`XIC Width (Da)` is the **full width**, as in SCIEX OS. A width of 0.01 extracts ±0.005 Da. For ±0.01 Da on MS1 and ±0.025 Da on MS2, enter 0.02 and 0.05 in the respective rows. A blank width defaults to 0.02. The optional `mass_tolerance` in `param.txt` is a **± tolerance** and overrides every row, so leave it unset for mixed widths.

### m/z drift within a peak

By default, EchoMSkit uses each scan’s calibration to locate a fixed m/z window. It sums the measured profile inside that window, including fractional contributions at the edges. If a peak drifts across an edge during an ejection, the extracted area can drop.

To enable tracking for a project, open **Edit data → param.txt**, check **Track m/z drift**, save and rerun EchoMSkit. On the command line, set `track_mz_drift = true` in `param.txt`. Leaving the setting out keeps tracking off.

Tracking applies to MS1 and MS2. The XIC width stays the same. Its center can move by up to half the width in either direction. For a width of 0.02 Da, the center can move by ±0.01 Da, so the window can reach 0.02 Da from the original target. A `mass_tolerance` override sets the half-width for both extraction and tracking.

Tracking evaluates each transition and ejection separately. It estimates the peak position from the apex and its two neighbors in the calibrated scan. It requires a single peak with contiguous bins, at least three consecutive qualifying scans and a position within half the allowed shift of the target at least once. A step exceeding half the allowed shift breaks the sequence. The measured positions must span at least 10% of the allowed shift. Missing signal, multiple resolved peaks, overlapping ejections and unsupported scans retain the fixed window.

**Check the result against a fixed-window run before adopting tracking for a method.** Nearby unresolved ions can influence the estimated position. A larger area alone does not establish drift. With tracking on, editing ejection times triggers fresh extraction for that acquisition. To reproduce the original behavior, set `track_mz_drift = false` or omit the key and rerun.

### Sample names

Put one SCIEX worklist (`.xlsx`, `.xlsm`, `.xls` or `.csv` with “worklist” in its name) in the project folder before opening or refreshing it. The GUI creates `sample_list.csv` if a sample list is missing. To choose a file elsewhere or replace an existing list, use **Edit data → Sample list → Import worklist**. Check the matched ejection count, save, then run EchoMSkit to update the CSV. Open plots pick up the names immediately.

The GUI and command line both read `sample_list.csv`. SCIEX columns `No.`, `Sample Name`, `Well`, `Filename` and existing `Index`, `Sample_ID`, `File` lists work. Match by acquisition and one-based ejection number. The well is a cross-check because a well can be ejected repeatedly. A blank file applies to every acquisition unless a file-specific row exists.

The results use the worklist name in `sample` and the original acquisition in `File`. If only a name or ID is supplied, that value fills both `sample` and `Sample_ID`. Unmatched ejections retain their place with empty name fields. Without a sample list, the command line keeps its original eight-column format.

## Outputs

- `acq_time.csv` lists the detected window of every ejection, labelled with its number and the Echo well. Each window is `sample_duration` plus one scan cycle on either side, so the rising edge of late-cycle transitions stays inside; back to back windows meet halfway instead of overlapping. Edited bounds are kept on later runs unless `sample_duration` changes.
- `long.csv` (command line) or `EchoMSkit_results.csv` (GUI) has the window start and end, apex time, area and height per transition and sample. Times are in minutes. Areas use trapezoids in intensity-seconds. Areas and heights retain up to six decimal places.
- `misc/` holds the chromatogram data used by the GUI visualizer and the PDF plots.

The visualizer keeps every detected ejection in acquisition order, including zero-area and zero-height wells. **Plot settings → Data points** switches between **Large** (default) and **Small** without changing integration bounds. The app remembers the setting. PDF plots use the sample names from the results CSV.

Saving or restoring bounds recalculates areas from the full-precision traces in `misc/` when available. The GUI keeps a small fingerprint per acquisition in its local app cache. It checks both raw files’ identities, sizes and change times, the extraction targets and widths, and the plot contents. If a check fails or the plot uses an older format, EchoMSkit extracts fresh traces from the raw files. A full run always reads the raw scans.

## Command line

```bash
EchoMSkit 1        # find sample windows, write acq_time.csv
EchoMSkit 2        # calculate areas, write long.csv and PDF chromatograms (needs R)
EchoMSkit 2only    # calculate areas only
```

Run without arguments for the interactive menu. The project folder defaults to the executable's folder; set `ECHOMSKIT_PROJECT_DIR` to use another one. `ECHOMSKIT_RSCRIPT` and `ECHOMSKIT_PLOT_SCRIPT` point at Rscript and `EchoMSkit_plot.r` when they are not found automatically.

## Building from source

Once the repository is downloaded:

```bash
cd EchoMSkit-GUI
cargo build --release
```

Windows:
```powershell
cd EchoMSkit-GUI
powershell -ExecutionPolicy Bypass -File app/build-windows.ps1
```

The script creates a lightweight per-user setup executable under
`app/src-tauri/target/release/bundle/nsis`. It bundles the EchoMSkit processing
engine, so the installed GUI does not require Rust, R, or any source files.
The setup program uses the WebView2 runtime already present on current Windows
systems. If WebView2 is missing, setup downloads Microsoft's small bootstrapper
at that point instead of making every download include the full runtime.

MacOS:
```bash
cd EchoMSkit-GUI
bash app/build-macos.sh
```

The default command creates a native, ad-hoc signed app and DMG for local
testing. The finished files are under `app/src-tauri/target/release/bundle`.

For a public macOS release, install a **Developer ID Application** certificate
and its private key in the login keychain. Then run:

```bash
bash app/build-macos.sh --release --universal
```

To use a `notarytool` Keychain profile instead of environment variables:

```bash
bash app/build-macos.sh --release --universal --notary-profile echomskit-notary
```

The release build is signed with the Developer ID identity, uses the hardened
runtime, is notarized, stapled, and checked with Gatekeeper. The universal
option creates one DMG that runs natively on both Apple Silicon and Intel Macs.

## Tests

Run from the repository root with Rust and Node.js 18 or newer installed:

```bash
cargo test
cargo test --locked --manifest-path app/src-tauri/Cargo.toml
node --test app/tests/frontend.test.cjs
cargo clippy --all-targets -- -D warnings
cargo clippy --locked --manifest-path app/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo fmt --check
cargo fmt --check --manifest-path app/src-tauri/Cargo.toml
node --check app/ui/app.js
```

The GUI Rust checks require the platform's Tauri build prerequisites and worker
sidecar (prepared by the platform build script in `app/`). The worker tests build
small synthetic `.wiff` and `.wiff.scan` files and invoke the real CLI; they do
not modify existing datasets.

With R installed, `Rscript tests/plot.r` checks PDF sample names in a temporary folder.

## Data format notes

SCIEX OS writes `.wiff2` as an encrypted database, so EchoMSkit reads the `.wiff`
and `.wiff.scan` pair that is written alongside it. A `.wiff2` without its `.wiff`
stops the run with a message, and a `.wiff` without its `.wiff.scan` still gets
its sample windows but cannot be integrated. Ejections are found where the total
ion trace rises a quarter of the way from its baseline to its plateau level. A
blank well never lifts the trace, so when fewer windows than Echo wells are
found, blanks between ejections are placed at the regular ejection spacing and
reported. A blank first or last well, uneven spacing or too many blanks leave
the windows numbered instead of labelled with wells, and a well count that
matches despite uneven spacing is flagged so the labels can be checked. Files holding more than one
sample, or methods with more than one period, are reported as unsupported rather
than guessed at. For each scan, EchoMSkit rounds the target m/z to five decimal
places as in the SCIEX comparison, converts the extraction limits to calibrated
TOF bins and sums the measured profile. The two edge bins contribute fractionally.
This retains isolated counts and any part of the profile that still overlaps
the window when its centroid moves outside. Scan times and intensities are stored
at double precision in new plot files. The visualizer and PDF script also read older plots.
Rerun the calculation to replace previously centroided traces.

For regular runs with at least three measured ejections and room for a
baseline between them, EchoMSkit estimates the ejection spacing from the
total ion trace. It aligns each transition to local minima in those gaps,
keeping one baseline point on each side of the signal. The plot and result
row use those scan bounds. This is an estimate from the acquisition, so
check the plots when using a new method. Irregular or tightly spaced runs
keep the detected windows. Editing either bound in `acq_time.csv` overrides
alignment for that well without moving the timing estimate for the rest.
