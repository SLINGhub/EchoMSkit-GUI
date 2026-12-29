use crate::acq_time::{self, Split};
use crate::common::{Acq, DATA_DIR, Param, read_acq_time};
use crate::samples::SampleList;
use crate::trace_cache::TraceCache;
use crate::wiff::{Acquisition, Target, extract_xics, read_acquisition};
use std::error::Error;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
const MISCDIR: &str = "misc";
// ms2 transitions match the experiment whose precursor is this close to q1
const PRECURSOR_TOL: f64 = 0.5;
const DEFAULT_HALF_WIDTH: f64 = 0.01;

pub fn calc_auc(param_t: &Param) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(MISCDIR)?;
    let t_list = read_assay(&param_t.t_list, param_t.mass_tolerance)?;
    report_widths(&t_list, param_t.mass_tolerance);
    if param_t.track_mz_drift {
        println!("m/z drift tracking on: centers can move by up to half the XIC width per target");
    }
    let samples = SampleList::read(Path::new("."))?;
    if samples.as_ref().is_some_and(SampleList::is_empty) {
        println!("The sample list has no names. Sample names will be blank.");
    }
    let (duration, acq_time) = read_acq_time()?;
    let duration = duration.filter(|&s| s == param_t.sample_duration);
    let mut dat_l = Vec::with_capacity(acq_time.len());
    let workers = crate::parallel::workers();
    // limit the number of acquisitions and complete plot buffers in memory
    for batch in acq_time.chunks(workers.min(4)) {
        println!("{:?}", batch[0].file);
        let results = crate::parallel::map(batch, |acq| {
            parse_auc(
                acq,
                &t_list,
                duration,
                workers / batch.len(),
                param_t.track_mz_drift,
            )
            .map_err(|err| err.to_string())
        });
        // save in order, including when the same file appears twice
        for (i, (acq, result)) in batch.iter().zip(results).enumerate() {
            let file = &acq.file;
            if i > 0 {
                println!("{file:?}");
            }
            let plot = result.map_err(|error| format!("{file}: {error}"))?;
            let path = plot_path(file);
            match plot.cache {
                Some(cache) => cache.save(&Path::new(DATA_DIR).join(file), &path, &plot.bytes),
                None => std::fs::write(path, &plot.bytes),
            }
            .map_err(|error| format!("{file}: {error}"))?;
            dat_l.push(plot.rows);
        }
    }
    write_long(&dat_l, &acq_time, &t_list, samples.as_ref())?;
    Ok(())
}

// reuse the formatting buffer while preserving the csv precision
fn push_number(row: &mut csv::StringRecord, text: &mut String, value: f64, intensity: bool) {
    text.clear();
    if intensity {
        write!(text, "{value:.6}").unwrap();
        while text.ends_with('0') && !text.ends_with(".0") {
            text.pop();
        }
    } else {
        write!(text, "{value:.3}").unwrap();
    }
    row.push_field(text);
}

fn write_long(
    dat_l: &[Vec<Vec<RowDat>>],
    acq_time: &[Acq],
    t_list: &[QQ],
    samples: Option<&SampleList>,
) -> std::io::Result<()> {
    let mut wtr = csv::WriterBuilder::new()
        .buffer_capacity(64 * 1024)
        .from_path("long.csv")?;
    let mut header = vec![
        "sample",
        "ID",
        "well",
        "window start",
        "window end",
        "RT at apex",
        "area",
        "height",
    ];
    if samples.is_some() {
        header.insert(3, "Sample_ID");
        header.push("File");
    }
    wtr.write_record(header)?;
    let mut row = csv::StringRecord::new();
    let mut number = String::with_capacity(24);
    for (Acq { file, windows }, dat_l_f) in acq_time.iter().zip(dat_l) {
        let labels: Vec<_> = windows
            .iter()
            .map(|(label, _, _)| (label, samples.and_then(|s| s.get(file, label))))
            .collect();
        if samples.is_some() {
            let matched = labels.iter().filter(|(_, sample)| sample.is_some()).count();
            println!(
                "{file:?}: matched {matched} of {} sample names",
                labels.len()
            );
        }
        for (qq, dat_l_f_c) in t_list.iter().zip(dat_l_f) {
            for (dat, (label, sample)) in dat_l_f_c.iter().zip(&labels) {
                row.clear();
                if samples.is_some() {
                    row.push_field(sample.map_or("", |s| &s.name));
                } else {
                    row.push_field(file);
                }
                row.push_field(&qq.name);
                row.push_field(label);
                if samples.is_some() {
                    row.push_field(sample.map_or("", |s| &s.id));
                }
                for value in [dat.beg, dat.end, dat.rt] {
                    push_number(&mut row, &mut number, value, false);
                }
                for value in [dat.auc, dat.height] {
                    push_number(&mut row, &mut number, value, true);
                }
                if samples.is_some() {
                    row.push_field(file);
                }
                wtr.write_byte_record(row.as_byte_record())?;
            }
        }
    }
    wtr.flush()
}

fn plot_path(file: &str) -> std::path::PathBuf {
    Path::new(MISCDIR).join(format!("plot_{file}.bin"))
}

struct Plot {
    cache: Option<TraceCache>,
    bytes: Vec<u8>,
    rows: Vec<Vec<RowDat>>,
}

fn parse_auc(
    Acq { file, windows }: &Acq,
    t_list: &[QQ],
    duration: Option<f32>,
    workers: usize,
    track_mz_drift: bool,
) -> Result<Plot, Box<dyn Error>> {
    let wiff = Path::new(DATA_DIR).join(file);
    let mut cache = TraceCache::open(&wiff);
    let acquisition = read_acquisition(&wiff)?;
    let targets = t_list
        .iter()
        .map(|trans| target(trans, &acquisition))
        .collect::<Result<Vec<_>, _>>()?;
    let tracking = track_mz_drift.then_some(windows.as_slice());
    let cached = cache.as_mut().and_then(|cache| {
        cache.set_targets(&targets);
        if let Some(bounds) = tracking {
            cache.set_drift_windows(bounds);
        }
        cache.load(
            &wiff,
            &plot_path(file),
            t_list.iter().map(|t| t.name.as_str()),
        )
    });
    let xics = match cached {
        Some(traces) => traces,
        None => extract_xics(&wiff, &acquisition, &targets, workers, tracking)?,
    };
    let splits = duration
        .and_then(|s| acq_time::splits(&acquisition, windows, s))
        .unwrap_or_default();

    // build the whole plot first so a failure never leaves a partial file behind
    // a zero count marks a versioned plot. v2 stores time and intensity as f64
    let count = u16::try_from(t_list.len())?;
    u16::try_from(windows.len())?;
    let window_bytes = windows
        .iter()
        .map(|(label, _, _)| label.len() + 9)
        .sum::<usize>();
    let bytes = t_list
        .iter()
        .zip(&xics)
        .map(|(trans, xic)| trans.name.len() + 7 + xic.len() * 16 + window_bytes)
        .sum::<usize>();
    let mut bufp = Vec::new();
    bufp.try_reserve_exact(6 + bytes)?;
    bufp.extend_from_slice(&[0, 0, 2, 0]);
    bufp.extend_from_slice(&count.to_le_bytes());
    let rows = t_list
        .iter()
        .zip(&xics)
        .map(|(trans, xic)| print_plot(&mut bufp, trans, xic, windows, &splits))
        .collect::<Result<_, _>>()?;
    Ok(Plot {
        cache,
        bytes: bufp,
        rows,
    })
}

fn target(trans: &QQ, acquisition: &Acquisition) -> Result<Target, String> {
    let experiments = acquisition.experiments.iter().enumerate();
    let (experiment, mz) = match trans.q3 {
        None => experiments
            .clone()
            .find(|(_, experiment)| experiment.ms_level == 1)
            .map(|(index, _)| (index, trans.q1))
            .ok_or_else(|| {
                format!(
                    "{} needs a TOF MS experiment, none was acquired",
                    trans.name
                )
            })?,
        Some(q3) => experiments
            .filter(|(_, experiment)| experiment.ms_level == 2)
            .map(|(index, experiment)| (index, (experiment.precursor - trans.q1).abs()))
            .filter(|(_, distance)| *distance <= PRECURSOR_TOL)
            .min_by(|left, right| left.1.total_cmp(&right.1))
            .map(|(index, _)| (index, q3))
            .ok_or_else(|| {
                format!(
                    "Transition {} has no MS/MS experiment with precursor {}",
                    trans.name, trans.q1
                )
            })?,
    };
    Ok(Target {
        experiment,
        mz,
        half_width: trans.half_width,
    })
}

/* the integration takes every scan segment the window overlaps, so a window
edge that falls between scans takes in the whole ramp on both sides instead of
whichever scan happens to be nearer. bounds saved from the visualizer sit on
scan times but are written to 3 decimals, SNAP keeps them on the same scan */
const SNAP: f64 = 0.001;

fn window_points(xic: &[(f64, f64)], beg: f64, end: f64) -> (usize, usize) {
    let first = xic
        .partition_point(|point| point.0 <= beg + SNAP)
        .saturating_sub(1);
    let last = xic
        .partition_point(|point| point.0 < end - SNAP)
        .clamp(first, xic.len() - 1);
    (first, last)
}

// follow a falling edge to the local minimum without walking through a
// flat baseline or into the middle of the ejection
fn split_points(xic: &[(f64, f64)], split: Split) -> (usize, usize) {
    let mut first = split.first;
    let mut last = xic[split.first..=split.last].partition_point(|p| p.0 < split.end) + split.first;
    if last > split.last || (last > first && split.end - xic[last - 1].0 <= xic[last].0 - split.end)
    {
        last -= 1;
    }
    while first < last && xic[first + 1].0 <= split.rise && xic[first + 1].1 < xic[first].1 {
        first += 1;
    }
    while last > first && xic[last - 1].0 >= split.fall && xic[last - 1].1 < xic[last].1 {
        last -= 1;
    }
    while last < split.last && xic[last + 1].1 < xic[last].1 {
        last += 1;
    }
    (first, last)
}

#[derive(Debug, PartialEq)]
struct Bounds {
    first: usize,
    last: usize,
    aligned: bool,
}

fn plot_bounds(
    xic: &[(f64, f64)],
    windows: &[(String, f32, f32)],
    splits: &[Option<Split>],
) -> Vec<Bounds> {
    let mut bounds: Vec<Bounds> = Vec::with_capacity(windows.len());
    for (i, (_, beg, end)) in windows.iter().enumerate() {
        let split = splits
            .get(i)
            .copied()
            .flatten()
            .filter(|s| s.last < xic.len());
        let (mut first, mut last) = match split {
            Some(split) => split_points(xic, split),
            None => window_points(xic, f64::from(*beg), f64::from(*end)),
        };
        if let Some(previous) = bounds.last_mut() {
            // two windows can share a baseline point, never a trapezoid
            if previous.aligned {
                previous.last = previous.last.min(first.max(previous.first));
            } else if split.is_some() {
                first = first.max(previous.last.min(last));
            } else if previous.last > first && windows[i - 1].2 <= *beg {
                // separate windows can round outwards onto the same segment.
                // share its lower scan, or the closer one on a flat trace
                let left = xic[first];
                let right = xic[previous.last];
                let mid = (f64::from(windows[i - 1].2) + f64::from(*beg)) / 2.0;
                if left.1 < right.1 || (left.1 == right.1 && mid - left.0 <= right.0 - mid) {
                    previous.last = first;
                } else {
                    first = previous.last;
                }
            }
        }
        // keep one zero immediately before and after the signal. a completely
        // blank well keeps its full span so it remains useful in the viewer
        if split.is_some() && xic[first..=last].iter().any(|p| p.1 > 0.0) {
            while first < last && xic[first].1 == 0.0 && xic[first + 1].1 == 0.0 {
                first += 1;
            }
            while last > first && xic[last].1 == 0.0 && xic[last - 1].1 == 0.0 {
                last -= 1;
            }
        }
        bounds.push(Bounds {
            first,
            last,
            aligned: split.is_some(),
        });
    }
    bounds
}

fn print_plot(
    bufp: &mut Vec<u8>,
    trans: &QQ,
    rt_i_l: &[(f64, f64)],
    windows: &[(String, f32, f32)],
    splits: &[Option<Split>],
) -> Result<Vec<RowDat>, Box<dyn Error>> {
    if rt_i_l.is_empty() {
        return Err(format!("Transition {} has no scans", trans.name).into());
    }
    bufp.write_all(trans.name.as_bytes())?;
    bufp.write_all(b"\0")?;
    bufp.write_all(&u32::try_from(rt_i_l.len())?.to_le_bytes())?;
    let start = bufp.len();
    bufp.resize(start + rt_i_l.len() * 16, 0);
    for (bytes, &(rt, intensity)) in bufp[start..].chunks_exact_mut(16).zip(rt_i_l) {
        bytes[..8].copy_from_slice(&rt.to_le_bytes());
        bytes[8..].copy_from_slice(&intensity.to_le_bytes());
    }
    bufp.write_all(&u16::try_from(windows.len())?.to_le_bytes())?;
    let bounds = plot_bounds(rt_i_l, windows, splits);
    windows
        .iter()
        .zip(bounds)
        .map(|((lab, beg, end), bounds)| {
            bufp.write_all(lab.as_bytes())?;
            bufp.write_all(b"\0")?;
            let pos0 = bounds.first;
            let (beg, end) = if bounds.aligned {
                (rt_i_l[pos0].0, rt_i_l[bounds.last].0)
            } else {
                (f64::from(*beg), f64::from(*end))
            };
            let pos1 = bounds.last + 1;
            bufp.write_all(&u32::try_from(pos0 + 1)?.to_le_bytes())?;
            bufp.write_all(&u32::try_from(pos1)?.to_le_bytes())?;
            // minutes to seconds, halved for the trapezoids
            let auc = rt_i_l[pos0..pos1]
                .windows(2)
                .map(|x| (x[0].1 + x[1].1) * (x[1].0 - x[0].0) * 30.0)
                .sum();
            let (rt, height): (f64, f64) = rt_i_l[pos0..pos1]
                .iter()
                .max_by(|x, y| x.1.total_cmp(&y.1))
                .map_or((beg, 0.), |x| *x);
            Ok(RowDat {
                beg,
                end,
                auc,
                height,
                rt,
            })
        })
        .collect()
}

struct RowDat {
    beg: f64,
    end: f64,
    auc: f64,
    height: f64,
    rt: f64,
}

struct QQ {
    name: String,
    q1: f64,
    // none for TOF MS traces
    q3: Option<f64>,
    // ± Da around the target mass
    half_width: f64,
}

// report the actual extraction limits so a full width isn't mistaken for ± Da
fn report_widths(transitions: &[QQ], override_da: Option<f64>) {
    if let Some(da) = override_da {
        println!("mass_tolerance overrides all XIC widths with ±{da} Da");
        return;
    }
    for (level, ms2) in [("MS1", false), ("MS2", true)] {
        let mut widths = transitions
            .iter()
            .filter(|t| t.q3.is_some() == ms2)
            .map(|t| t.half_width);
        let Some(first) = widths.next() else { continue };
        let (min, max) = widths.fold((first, first), |(lo, hi), w| (lo.min(w), hi.max(w)));
        if min == max {
            println!("{level} XIC width {} Da (±{min} Da)", min * 2.0);
        } else {
            println!("{level} extraction ranges vary from ±{min} to ±{max} Da");
        }
    }
}

struct Columns {
    name: usize,
    q1: usize,
    q3: Option<usize>,
    width: Option<usize>,
}

/* columns are found by header so SCIEX style sheets ("Precursor (Q1) Mass (Da)",
"Fragment (Q3) Mass (Da)", "XIC Width (Da)") and plain name,q1,q3 lists both
load. without recognizable headers the first three columns are used */
fn columns(headers: &csv::StringRecord) -> Columns {
    let headers = headers.iter().map(str::to_lowercase).collect::<Vec<_>>();
    let find = |keys: &[&str]| {
        headers
            .iter()
            .position(|header| keys.iter().any(|key| header.contains(key)))
    };
    let width = find(&["xic", "width"]);
    let q3 = find(&["q3", "fragment", "product", "daughter"]);
    let q1 = find(&["q1", "precursor", "parent"]);
    let name = headers
        .iter()
        .position(|header| header == "name" || header == "id")
        .or_else(|| find(&["compound", "transition", "name"]));
    match q1 {
        Some(q1) => Columns {
            name: name.unwrap_or(0),
            q1,
            q3,
            width,
        },
        None => Columns {
            name: 0,
            q1: 1,
            q3: Some(2),
            width: None,
        },
    }
}

/* the xic is q ± half the transition's xic width (SCIEX sheets give the full
width), ± 0.01 Da without one. a mass_tolerance in param.txt replaces all of
them, the way RFkit uses one tolerance for every transition */
fn read_assay(assay_f: &Path, tolerance: Option<f64>) -> Result<Vec<QQ>, Box<dyn Error>> {
    let mut rdr = csv::ReaderBuilder::new()
        .comment(Some(b'#'))
        .has_headers(true)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_path(assay_f)?;
    let columns = columns(rdr.headers()?);
    let mut t_list = Vec::new();
    for record in rdr.records() {
        let record = record?;
        let line = record.position().map_or(0, |position| position.line());
        if record.iter().all(str::is_empty) {
            continue;
        }
        let field =
            |column: Option<usize>| column.and_then(|column| record.get(column)).unwrap_or("");
        let mass = |column: Option<usize>, label: &str| -> Result<Option<f64>, String> {
            let text = field(column);
            if text.is_empty() {
                return Ok(None);
            }
            let value: f64 = text
                .parse()
                .map_err(|err| format!("Invalid {label} in transition line {line}: {err}"))?;
            if !value.is_finite() || value < 0.0 {
                return Err(format!("Invalid {label} in transition line {line}"));
            }
            Ok(Some(value))
        };
        let name = field(Some(columns.name));
        let q1 = mass(Some(columns.q1), "Q1")?
            .filter(|q1| *q1 > 0.0)
            .ok_or_else(|| format!("Transition line {line} requires a Q1 mass"))?;
        if name.is_empty() {
            return Err(format!("Transition line {line} requires a name").into());
        }
        // a blank or zero q3 traces the precursor in TOF MS
        let q3 = mass(columns.q3, "Q3")?.filter(|q3| *q3 > 0.0);
        let half_width = match mass(columns.width, "XIC width")? {
            Some(width) if width > 0.0 => width / 2.0,
            Some(_) => {
                return Err(format!("XIC width must be positive in transition line {line}").into());
            }
            None => DEFAULT_HALF_WIDTH,
        };
        t_list.push(QQ {
            name: name.to_string(),
            q1,
            q3,
            half_width: tolerance.unwrap_or(half_width),
        });
    }
    if t_list.is_empty() {
        return Err("Transition list contains no transitions".into());
    }
    Ok(t_list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_fields_keep_precision_and_trailing_zero_conventions() {
        let mut row = csv::StringRecord::new();
        let mut text = String::new();
        for value in [0.0, -0.0, 0.00000051, 0.0190005, 17.125, 1e22, f64::MAX] {
            row.clear();
            push_number(&mut row, &mut text, value, false);
            push_number(&mut row, &mut text, value, true);
            let mut expected = format!("{value:.6}");
            while expected.ends_with('0') && !expected.ends_with(".0") {
                expected.pop();
            }
            assert_eq!(&row[0], format!("{value:.3}"));
            assert_eq!(&row[1], expected);
        }
    }

    #[test]
    fn sciex_headers_map_by_name() {
        let headers = csv::StringRecord::from(vec![
            "No.",
            "MS_Lvl",
            "Group",
            "Name",
            "Adduct/Charge",
            "Precursor (Q1) Mass (Da)",
            "Fragment (Q3) Mass (Da)",
            "XIC Width (Da)",
        ]);
        let columns = columns(&headers);
        assert_eq!(
            (columns.name, columns.q1, columns.q3, columns.width),
            (3, 5, Some(6), Some(7))
        );
    }

    #[test]
    fn unknown_headers_fall_back_to_position() {
        let columns = columns(&csv::StringRecord::from(vec!["a", "b", "c"]));
        assert_eq!((columns.name, columns.q1, columns.q3), (0, 1, Some(2)));
    }

    #[test]
    fn windows_take_in_every_overlapped_scan() {
        let xic = [(0.0, 0.0), (0.1, 10.0), (0.2, 20.0), (0.3, 0.0)];
        let mut buf = Vec::new();
        let trans = QQ {
            name: "x".into(),
            q1: 1.0,
            q3: None,
            half_width: 0.01,
        };
        let windows = [("w".into(), 0.09, 0.21), ("saved".into(), 0.1004, 0.1996)];
        let rows = print_plot(&mut buf, &trans, &xic, &windows, &[]).unwrap();
        // both ramps count, trapezoids in intensity seconds
        assert!((rows[0].auc - 60.0 * 0.1 * 60.0 / 2.0).abs() < 1e-3);
        assert_eq!((rows[0].rt, rows[0].height), (0.2, 20.0));
        // bounds rounded off scan times stay on those scans
        assert!((rows[1].auc - 30.0 * 0.1 * 60.0 / 2.0).abs() < 1e-3);
        let tail = &buf[buf.len() - 8..];
        assert_eq!(tail, [2, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(window_points(&xic, 0.5, 0.6), (3, 3));
        assert_eq!(window_points(&xic, -1.0, -0.5), (0, 0));
    }

    #[test]
    fn split_keeps_the_point_before_the_ramp_and_stops_at_the_trailing_valley() {
        let window = [("1 A1".into(), 2.0, 6.0)];
        let split = Split {
            first: 0,
            last: 8,
            rise: 3.0,
            fall: 5.0,
            end: 7.2,
        };
        let bounds = |signal: [f64; 9]| {
            let xic: Vec<_> = signal
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i as f64, v))
                .collect();
            plot_bounds(&xic, &window, &[Some(split)]).remove(0)
        };
        let result = |first, last| Bounds {
            first,
            last,
            aligned: true,
        };
        assert_eq!(bounds([0., 0., 0., 4., 8., 3., 0., 0., 10.]), result(2, 6));
        assert_eq!(bounds([3., 1., 4., 5., 8., 4., 1., 2., 10.]), result(1, 6));
        assert_eq!(bounds([1., 1., 4., 5., 8., 5., 4., 3., 2.]), result(0, 8));
        assert_eq!(bounds([0.; 9]), result(0, 7));
    }

    #[test]
    fn only_disjoint_windows_share_a_scan_when_rounding_outwards() {
        let xic = [(0., 0.), (1., 1.), (2., 1.), (3., 0.)];
        let edges = |end, beg| {
            let windows = [("1".into(), 0., end), ("2".into(), beg, 3.)];
            let pair = plot_bounds(&xic, &windows, &[]);
            (pair[0].last, pair[1].first)
        };
        assert_eq!(edges(1.1, 1.2), (1, 1));
        assert_eq!(edges(1.8, 1.8), (2, 2));
        assert_eq!(edges(1.8, 1.1), (2, 1));
    }

    #[test]
    fn aligned_windows_cannot_integrate_the_same_segment_twice() {
        let xic: Vec<_> = (0..15).map(|i| (f64::from(i), 1.0)).collect();
        let windows = [("1".into(), 1.0, 7.0), ("2".into(), 6.0, 13.0)];
        let a = Some(Split {
            first: 0,
            last: 8,
            rise: 2.0,
            fall: 5.0,
            end: 8.0,
        });
        let b = Some(Split {
            first: 6,
            last: 14,
            rise: 8.0,
            fall: 11.0,
            end: 14.0,
        });
        for (splits, shared) in [([a, b], 6), ([a, None], 6), ([None, b], 7)] {
            let bounds = plot_bounds(&xic, &windows, &splits);
            assert_eq!((bounds[0].last, bounds[1].first), (shared, shared));
        }
    }
}
