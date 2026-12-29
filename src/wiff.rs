/* SCIEX writes each acquisition as a .wiff (OLE container with the method, scan
index and sample info) plus a .wiff.scan holding the spectra. the .wiff2 that
SCIEX OS also writes is an encrypted database, so everything here comes from
the two unencrypted files. layouts were worked out against vendor-converted
mzML of ZenoTOF 7600 Echo MS runs */

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

mod drift;

const METHOD: &str = "/MethodSubtree/Method1/DeviceMethod0";
const SAMPLE: &str = "/SampleSubtree/Sample1";
// every stream in the .wiff starts with the same 32 byte record header
const STREAM_HEADER: usize = 32;
const INDEX_ENTRY: usize = 54;
const SCAN_FILE_HEADER: u64 = 20;
const SCAN_BLOCK_MAGIC: u32 = 0x1111_1111;

pub struct Experiment {
    // 0 for scan types EchoMSkit does not extract from
    pub ms_level: u8,
    pub precursor: f64,
}

pub struct ScanEntry {
    offset: u64,
    size: u32,
    pub time: f64,
    pub tic: f64,
}

pub struct Acquisition {
    pub experiments: Vec<Experiment>,
    pub scans: Vec<ScanEntry>,
    pub wells: Vec<String>,
}

// (time in minutes, intensity) per scan of the target's experiment
pub type Xic = Vec<(f64, f64)>;

pub struct Target {
    pub experiment: usize,
    pub mz: f64,
    pub half_width: f64,
}

impl Target {
    // sciex extraction uses the target mass to five decimal places
    fn center(&self) -> f64 {
        (self.mz * 100_000.0).round() / 100_000.0
    }
}

pub fn scan_path(wiff: &Path) -> PathBuf {
    let mut path = wiff.as_os_str().to_owned();
    path.push(".scan");
    PathBuf::from(path)
}

fn le<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at + N)?.try_into().ok()
}

fn read_stream<F: Read + Seek>(
    file: &mut cfb::CompoundFile<F>,
    path: &str,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = Vec::new();
    file.open_stream(path)
        .map_err(|error| format!("{path}: {error}"))?
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn read_acquisition(wiff: &Path) -> Result<Acquisition, Box<dyn Error>> {
    // cfb reads many small sectors. keep ordinary method files in memory, never spectra
    let mut input = File::open(wiff)?;
    let length = input.metadata()?.len();
    if length <= 32 * 1024 * 1024 {
        let mut bytes = Vec::with_capacity(length as usize);
        input.read_to_end(&mut bytes)?;
        read_acquisition_from(std::io::Cursor::new(bytes))
    } else {
        read_acquisition_from(BufReader::new(input))
    }
}

fn read_acquisition_from<F: Read + Seek>(input: F) -> Result<Acquisition, Box<dyn Error>> {
    let mut file = cfb::CompoundFile::open(input)?;
    if file.exists("/SampleSubtree/Sample2") {
        return Err("files with more than one sample are not supported yet".into());
    }
    if file.exists(format!("{METHOD}/Period1")) {
        return Err("acquisition methods with more than one period are not supported".into());
    }

    let mut experiments = Vec::new();
    loop {
        let path = format!(
            "{METHOD}/Period0/Experiment{}/ExperimentHeader",
            experiments.len()
        );
        if !file.is_stream(&path) {
            break;
        }
        let bytes = read_stream(&mut file, &path)?;
        experiments.push(parse_experiment(&bytes).ok_or("experiment header is truncated")?);
    }
    if experiments.is_empty() {
        return Err("the acquisition method contains no experiments".into());
    }

    let index = read_stream(&mut file, &format!("{SAMPLE}/Idx"))?;
    let entries = index
        .get(STREAM_HEADER..)
        .filter(|entries| entries.len() % INDEX_ENTRY == 0)
        .ok_or("scan index has an unexpected size")?;
    let scans = entries
        .chunks_exact(INDEX_ENTRY)
        .map(|entry| ScanEntry {
            offset: u64::from(u32::from_le_bytes(le(entry, 0).unwrap())),
            size: u32::from_le_bytes(le(entry, 4).unwrap()),
            time: f64::from_le_bytes(le(entry, 8).unwrap()) / 60_000.0,
            tic: f64::from_le_bytes(le(entry, 18).unwrap()),
        })
        .collect::<Vec<_>>();
    if scans.is_empty() {
        return Err("the acquisition contains no scans".into());
    }
    if scans.iter().any(|scan| !scan.time.is_finite()) {
        return Err("the acquisition contains an invalid scan time".into());
    }
    if scans.windows(2).any(|pair| pair[1].time < pair[0].time) {
        return Err("scan times are not in acquisition order".into());
    }

    // the echo well list is optional, windows fall back to numbered labels
    let wells = read_stream(&mut file, "/SampleSubtree/DabsInfo")
        .ok()
        .and_then(|bytes| parse_wells(&bytes))
        .unwrap_or_default();

    Ok(Acquisition {
        experiments,
        scans,
        wells,
    })
}

// precursor at 42, then the experiment name and a u16 field before the scan type
fn parse_experiment(bytes: &[u8]) -> Option<Experiment> {
    let precursor = f64::from_le_bytes(le(bytes, 42)?);
    let name_len = usize::from(u16::from_le_bytes(le(bytes, 90)?));
    let ms_level = match u16::from_le_bytes(le(bytes, 94 + name_len)?) {
        8 => 1,
        9 => 2,
        _ => 0,
    };
    Some(Experiment {
        ms_level,
        precursor,
    })
}

// utf-16 strings in the .wiff carry a u16 byte length prefix
fn utf16_at(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let len = usize::from(u16::from_le_bytes(le(bytes, at)?));
    let text = bytes.get(at + 2..at + 2 + len)?;
    let units = text
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
    Some((
        char::decode_utf16(units).collect::<Result<_, _>>().ok()?,
        at + 2 + len,
    ))
}

// DabsInfo holds the data file name, a u32, then the ejected wells as "A1, A2, ..."
fn parse_wells(bytes: &[u8]) -> Option<Vec<String>> {
    let (_, next) = utf16_at(bytes, STREAM_HEADER + 4)?;
    let (wells, _) = utf16_at(bytes, next + 4)?;
    let wells = wells
        .split(',')
        .map(|well| well.trim().to_string())
        .filter(|well| !well.is_empty())
        .collect::<Vec<_>>();
    (!wells.is_empty()).then_some(wells)
}

struct Calibration {
    a: f64,
    t0: f64,
}

impl Calibration {
    // sqrt(mz) = a * ((bin - 0.75 * start) / 10 - t0)
    fn bin(&self, start: u32, sqrt_mz: f64) -> f64 {
        0.75 * f64::from(start) + 10.0 * (sqrt_mz / self.a + self.t0)
    }

    fn mass(&self, start: u32, bin: f64) -> Option<f64> {
        let root = self.a * ((bin - 0.75 * f64::from(start)) / 10.0 - self.t0);
        (root > 0.0).then_some(root * root)
    }
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0_u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

// pulls field 1 {1: a, 2: t0} out of the protobuf scan header
fn parse_calibration(bytes: &[u8]) -> Option<Calibration> {
    fn fields(bytes: &[u8], mut visit: impl FnMut(u64, &[u8])) -> Option<()> {
        let mut at = 0;
        while at < bytes.len() {
            let key = varint(bytes, &mut at)?;
            let len = match key & 7 {
                0 => {
                    varint(bytes, &mut at)?;
                    0
                }
                1 => 8,
                2 => usize::try_from(varint(bytes, &mut at)?).ok()?,
                5 => 4,
                _ => return None,
            };
            let end = at.checked_add(len)?;
            visit(key >> 3, bytes.get(at..end)?);
            at = end;
        }
        Some(())
    }

    let mut calibration = None;
    fields(bytes, |field, value| {
        if field == 1 && calibration.is_none() {
            let mut a = None;
            let mut t0 = None;
            fields(value, |field, value| {
                let number = le(value, 0).map(f64::from_le_bytes);
                match field {
                    1 => a = number,
                    2 => t0 = number,
                    _ => {}
                }
            });
            calibration = Some((a, t0));
        }
    })?;
    let (Some(a), Some(t0)) = calibration? else {
        return None;
    };
    (a.is_finite() && a > 0.0 && t0.is_finite()).then_some(Calibration { a, t0 })
}

// walks the run-length coded tof bins and reports each nonzero intensity
fn decode_bins(
    stream: &[u8],
    start: u32,
    mut emit: impl FnMut(u32, u32),
) -> Result<(), &'static str> {
    const TRUNCATED: &str = "scan data ended unexpectedly";
    fn operand<const N: usize>(stream: &[u8], at: &mut usize) -> Result<[u8; N], &'static str> {
        let bytes = le(stream, *at).ok_or(TRUNCATED)?;
        *at += N;
        Ok(bytes)
    }

    let mut bin = start;
    let mut at = 0;
    loop {
        let op = *stream.get(at).ok_or(TRUNCATED)?;
        at += 1;
        let value = match op {
            0x00..=0x7b => u32::from(op),
            0x7c | 0xfc => u32::from(operand::<1>(stream, &mut at)?[0]),
            0x7d | 0xfd => u32::from(u16::from_le_bytes(operand(stream, &mut at)?)),
            0x7e | 0xfe => u32::from_le_bytes(operand(stream, &mut at)?),
            0x80..=0xfb => u32::from(op - 0x80),
            0xff => return Ok(()),
            0x7f => return Err("scan data uses an unknown encoding"),
        };
        let step = if op >= 0x80 {
            value
        } else {
            if value > 0 {
                emit(bin, value);
            }
            1
        };
        bin = bin.checked_add(step).ok_or("scan data is out of range")?;
    }
}

struct Window {
    lo: f64,
    hi: f64,
    target: usize,
    sum: f64,
}

impl Window {
    fn add(&mut self, bin: f64, value: u32) {
        let distance = (self.lo - bin).max(bin - self.hi);
        if distance < 1.0 {
            self.sum += f64::from(value) * (1.0 - distance.max(0.0));
        }
    }
}

/* the xic is a sum of the measured profile. a bin inside the mass window
counts in full, the bin just outside either edge contributes in proportion
to the fraction covered. a single ion still counts */
fn sum_profile(stream: &[u8], start: u32, windows: &mut [Window]) -> Result<(), &'static str> {
    // a fractional edge can include the bin just outside the window
    // u64::MAX is past every possible u32 bin, including an empty target list
    fn next_bin(windows: &[Window]) -> u64 {
        windows.first().map_or(u64::MAX, |w| w.lo.floor() as u64)
    }

    #[cold]
    fn accumulate(windows: &mut [Window], bin: f64, value: u32) {
        for window in windows {
            if window.lo >= bin + 1.0 {
                break;
            }
            window.add(bin, value);
        }
    }

    let mut first = 0;
    let mut next = next_bin(windows);
    decode_bins(stream, start, |bin, value| {
        if u64::from(bin) < next {
            return;
        }
        let bin = f64::from(bin);
        if windows[first].hi <= bin - 1.0 {
            while first < windows.len() && windows[first].hi <= bin - 1.0 {
                first += 1;
            }
            next = next_bin(&windows[first..]);
        }
        accumulate(&mut windows[first..], bin, value);
    })
}

struct Chunk {
    xics: Vec<Xic>,
    candidates: Vec<Vec<Option<drift::Candidate>>>,
}

impl Chunk {
    fn new(targets: usize, cycles: usize, tracking: bool) -> Self {
        let tracked = if tracking { targets } else { 0 };
        Self {
            xics: (0..targets).map(|_| Vec::with_capacity(cycles)).collect(),
            candidates: (0..tracked).map(|_| Vec::with_capacity(cycles)).collect(),
        }
    }

    // merge before tracking so a run of matching scans can cross a chunk boundary
    fn finish(mut self, tracking: Option<&[(String, f32, f32)]>) -> Vec<Xic> {
        if let Some(bounds) = tracking {
            for (xic, candidates) in self.xics.iter_mut().zip(self.candidates) {
                drift::apply(xic, &candidates, bounds);
            }
        }
        self.xics
    }
}

// calibrate each scan separately and skip experiments without targets
pub fn extract_xics(
    wiff: &Path,
    acquisition: &Acquisition,
    targets: &[Target],
    workers: usize,
    tracking: Option<&[(String, f32, f32)]>,
) -> Result<Vec<Xic>, Box<dyn Error>> {
    let experiments = acquisition.experiments.len();
    let mut by_experiment = vec![Vec::new(); experiments];
    for (index, target) in targets.iter().enumerate() {
        let mz = target.center();
        let lo = (mz - target.half_width).max(0.0).sqrt();
        let hi = (mz + target.half_width).sqrt();
        if !hi.is_finite() || mz <= 0.0 {
            return Err(format!("invalid extraction range for m/z {}", target.mz).into());
        }
        by_experiment[target.experiment].push((index, lo, hi));
    }
    for group in &mut by_experiment {
        group.sort_unstable_by(|left, right| left.1.total_cmp(&right.1));
    }
    let path = scan_path(wiff);
    let mut scan = File::open(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            "the .wiff.scan file next to the .wiff was not found, it holds the scan data"
                .to_string()
        }
        _ => format!(".wiff.scan could not be opened: {error}"),
    })?;
    scan.seek(SeekFrom::Start(SCAN_FILE_HEADER))?;
    let mut block = [0_u8; 24];
    scan.read_exact(&mut block)?;
    if u32::from_le_bytes(le(&block, 0).unwrap()) != SCAN_BLOCK_MAGIC
        || u32::from_le_bytes(le(&block, 8).unwrap()) != 1
    {
        return Err("the .wiff.scan file does not start with sample 1".into());
    }
    // each chunk starts at experiment zero and reads its own scan headers
    let chunks = workers
        .min((scan.metadata()?.len() / (16 << 20)) as usize)
        .max(1);
    let scans = &acquisition.scans;
    if chunks == 1 {
        return Ok(
            extract_chunk(scan, scans, 0, &by_experiment, targets, tracking.is_some())?
                .finish(tracking),
        );
    }
    let cycles = scans.len().div_ceil(experiments);
    let chunk_size = cycles.div_ceil(chunks) * experiments;
    let starts: Vec<_> = (0..scans.len()).step_by(chunk_size).collect();
    let parts = crate::parallel::map(&starts, |&start| {
        let offset = if start == 0 {
            0
        } else {
            let previous = &scans[start - 1];
            previous.offset + u64::from(previous.size)
        };
        let chunk = &scans[start..(start + chunk_size).min(scans.len())];
        // a cloned descriptor would share the seek position
        File::open(&path)
            .map_err(|e| e.to_string())
            .and_then(|file| {
                extract_chunk(
                    file,
                    chunk,
                    offset,
                    &by_experiment,
                    targets,
                    tracking.is_some(),
                )
                .map_err(|e| e.to_string())
            })
    });
    let mut merged = Chunk::new(targets.len(), cycles, tracking.is_some());
    for part in parts {
        let part = part?;
        for (trace, points) in merged.xics.iter_mut().zip(part.xics) {
            trace.extend(points);
        }
        for (trace, points) in merged.candidates.iter_mut().zip(part.candidates) {
            trace.extend(points);
        }
    }
    Ok(merged.finish(tracking))
}

fn extract_chunk(
    mut file: File,
    scans: &[ScanEntry],
    mut cursor: u64,
    by_experiment: &[Vec<(usize, f64, f64)>],
    targets: &[Target],
    tracking: bool,
) -> Result<Chunk, Box<dyn Error>> {
    let experiments = by_experiment.len();
    let cycles = scans.len().div_ceil(experiments);
    let mut chunk = Chunk::new(targets.len(), cycles, tracking);
    let mut bins = Vec::new();
    file.seek(SeekFrom::Start(SCAN_FILE_HEADER + 24 + cursor))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut record = Vec::new();
    let mut windows = Vec::new();
    for (scan_index, scan) in scans.iter().enumerate() {
        let marker = scan.offset;
        let header_len = marker
            .checked_sub(cursor)
            .filter(|len| (1..1 << 16).contains(len))
            .ok_or("scan index does not match the .wiff.scan file")?;
        let wanted = &by_experiment[scan_index % experiments];
        cursor = marker + u64::from(scan.size);
        if wanted.is_empty() {
            reader.seek_relative((header_len + u64::from(scan.size)) as i64)?;
            continue;
        }

        record.resize((header_len + u64::from(scan.size)) as usize, 0);
        reader.read_exact(&mut record)?;
        let (header, data) = record.split_at(header_len as usize);
        let mut at = 0;
        let calibration = varint(header, &mut at)
            .filter(|&len| len == header_len - at as u64)
            .and_then(|_| parse_calibration(&header[at..]))
            .ok_or("scan header is malformed")?;
        if data.get(..4) != Some(&[0xff; 4]) {
            return Err("scan record marker is missing".into());
        }
        let start = u32::from_le_bytes(le(data, 4).ok_or("scan record is truncated")?);

        windows.clear();
        windows.extend(wanted.iter().map(|&(target, lo, hi)| Window {
            lo: calibration.bin(start, lo),
            hi: calibration.bin(start, hi),
            target,
            sum: 0.0,
        }));
        if tracking {
            bins.clear();
            decode_bins(&data[8..], start, |bin, value| bins.push((bin, value)))?;
            for window in &mut windows {
                let index = window.target;
                let candidate = drift::measure(&bins, window, &targets[index], &calibration, start);
                chunk.candidates[index].push(candidate);
            }
        } else {
            sum_profile(&data[8..], start, &mut windows)?;
        }
        for window in &windows {
            chunk.xics[window.target].push((scan.time, window.sum));
        }
    }
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_value_and_skip_width() {
        let stream = [
            0x05, 0x7c, 0xc8, 0x7d, 0x10, 0x27, 0x7e, 0xa0, 0x86, 0x01, 0x00, 0x83, 0x02, 0xfc,
            0x0a, 0x03, 0xfd, 0x00, 0x01, 0x04, 0xfe, 0x00, 0x00, 0x01, 0x00, 0x00, 0x06, 0xff,
        ];
        let mut bins = Vec::new();
        decode_bins(&stream, 100, |bin, value| bins.push((bin, value))).unwrap();
        assert_eq!(
            bins,
            [
                (100, 5),
                (101, 200),
                (102, 10_000),
                (103, 100_000),
                (107, 2),
                (118, 3),
                (375, 4),
                (65_913, 6),
            ]
        );
    }

    #[test]
    fn profile_sums_include_partial_edges_singletons_and_overlapping_targets() {
        let window = |lo, hi| Window {
            lo,
            hi,
            target: 0,
            sum: 0.0,
        };
        let mut windows = [
            window(9.0, 16.0),
            window(10.25, 11.5),
            window(10.5, 10.75),
            window(11.0, 12.0),
            window(11.0, 12.0),
            window(13.0, 14.0),
            window(15.0, 15.5),
        ];
        // bins 10, 11, 12 and an isolated ion at 15
        sum_profile(&[4, 20, 8, 0x82, 1, 0xff], 10, &mut windows).unwrap();
        assert_eq!(
            windows.map(|w| w.sum),
            [33.0, 27.0, 17.0, 28.0, 28.0, 0.0, 1.0]
        );
    }

    #[test]
    fn a_shifting_profile_keeps_the_signal_inside_the_window() {
        for (stream, expected) in [
            ([10, 20, 40, 30, 0xff], 60.0),
            ([5, 10, 20, 90, 0xff], 30.0),
        ] {
            let mut windows = [Window {
                lo: 11.0,
                hi: 12.0,
                target: 0,
                sum: 0.0,
            }];
            sum_profile(&stream, 10, &mut windows).unwrap();
            assert_eq!(windows[0].sum, expected);
        }
    }

    #[test]
    fn skipping_bins_preserves_every_fractional_edge() {
        let stream = [8, 0x82, 13, 27, 0x84, 0x7d, 0x57, 0x03, 0x82, 7, 0xff];
        for start in [0, 1, 1_000_000, u32::MAX - 100] {
            let mut windows = Vec::new();
            for offset in -3..18 {
                let edge = f64::from(start) + f64::from(offset);
                for lo in [edge.next_down(), edge, edge.next_up(), edge + 0.25] {
                    for width in [0.0, 0.75, 3.5, 8.0] {
                        windows.push(Window {
                            lo,
                            hi: lo + width,
                            target: 0,
                            sum: 0.0,
                        });
                    }
                }
            }
            sum_profile(&stream, start, &mut windows).unwrap();
            for w in windows {
                let mut expected = 0.0;
                decode_bins(&stream, start, |bin, value| {
                    let pos = f64::from(bin);
                    let distance = (w.lo - pos).max(pos - w.hi);
                    if distance < 1.0 {
                        expected += f64::from(value) * (1.0 - distance.max(0.0));
                    }
                })
                .unwrap();
                assert_eq!(w.sum.to_bits(), expected.to_bits());
            }
        }
    }

    #[test]
    fn validates_the_entire_scan_even_beyond_the_last_window() {
        for bad in [&[0x7f][..], &[0xfd, 0], &[0xfe, 255, 255, 255, 255], &[]] {
            let mut stream = vec![1, 5, 0x86, 3];
            stream.extend_from_slice(bad);
            let mut window = [Window {
                lo: 1.0,
                hi: 1.0,
                target: 0,
                sum: 0.0,
            }];
            assert!(sum_profile(&stream, 0, &mut window).is_err());
            assert!(sum_profile(&stream, 0, &mut []).is_err());
        }
    }

    #[test]
    fn truncated_and_unknown_streams_fail() {
        assert!(decode_bins(&[0x05, 0x7d, 0x01], 0, |_, _| {}).is_err());
        assert!(decode_bins(&[0x05], 0, |_, _| {}).is_err());
        assert!(decode_bins(&[0x7f, 0xff], 0, |_, _| {}).is_err());
    }

    #[test]
    fn calibration_ignores_index_fields() {
        let mut header = vec![0x0a, 0x12, 0x09];
        header.extend(0.0005_f64.to_le_bytes());
        header.push(0x11);
        header.extend((-13.0_f64).to_le_bytes());
        header.extend([0x12, 0x03, 0x08, 0x96, 0x01]);
        let calibration = parse_calibration(&header).unwrap();
        assert_eq!((calibration.a, calibration.t0), (0.0005, -13.0));
        assert!(parse_calibration(&header[..10]).is_none());
    }
}
