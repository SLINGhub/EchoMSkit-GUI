// Keep the nominal sum until neighboring scans support the same moving peak.
use super::{Calibration, Target, Window};

#[derive(Clone, Copy)]
pub(super) struct Candidate {
    // fraction of the configured half-width, independent of the scan calibration
    offset: f64,
    sum: f64,
}

type Bin = (u32, u32);

fn covered(bins: &[Bin], lo: f64, hi: f64) -> &[Bin] {
    let first = bins.partition_point(|&(bin, _)| f64::from(bin) <= lo - 1.0);
    let last = bins.partition_point(|&(bin, _)| f64::from(bin) < hi + 1.0);
    &bins[first..last]
}

// Only follow a resolved summit with a measured bin on either side. A gap
// or a second rise in the profile could be a neighboring ion.
fn summit(bins: &[Bin]) -> Option<f64> {
    if bins.len() < 3 {
        return None;
    }
    let peak = (0..bins.len()).max_by_key(|&i| bins[i].1)?;
    if peak == 0 || peak + 1 == bins.len() {
        return None;
    }
    for (i, pair) in bins.windows(2).enumerate() {
        if pair[1].0 - pair[0].0 != 1
            || (i < peak && pair[0].1 > pair[1].1)
            || (i >= peak && pair[0].1 < pair[1].1)
        {
            return None;
        }
    }
    // Three-point quadratic interpolation in time-of-flight bins.
    let top = f64::from(bins[peak].1);
    let left = top - f64::from(bins[peak - 1].1);
    let right = top - f64::from(bins[peak + 1].1);
    if left == 0.0 || right == 0.0 {
        return None;
    }
    Some(f64::from(bins[peak].0) + 0.5 * (left - right) / (left + right))
}

pub(super) fn measure(
    bins: &[Bin],
    nominal: &mut Window,
    target: &Target,
    calibration: &Calibration,
    start: u32,
) -> Option<Candidate> {
    for &(bin, value) in covered(bins, nominal.lo, nominal.hi) {
        nominal.add(f64::from(bin), value);
    }
    if nominal.sum == 0.0 {
        return None;
    }

    let mz = target.center();
    let half = target.half_width;
    let bin_of = |mass: f64| calibration.bin(start, mass.max(0.0).sqrt());
    // Inspect the full range that a shifted window could include.
    let profile = covered(bins, bin_of(mz - 2.0 * half), bin_of(mz + 2.0 * half));
    let bin = summit(profile)?;
    let center = calibration.mass(start, bin)?;
    let offset = (center - mz) / half;
    if !(-1.0..=1.0).contains(&offset) {
        return None;
    }
    let mut shifted = Window {
        lo: bin_of(center - half),
        hi: bin_of(center + half),
        target: nominal.target,
        sum: 0.0,
    };
    for &(bin, value) in profile {
        shifted.add(f64::from(bin), value);
    }
    Some(Candidate {
        offset,
        sum: shifted.sum,
    })
}

pub(super) fn apply(
    xic: &mut [(f64, f64)],
    candidates: &[Option<Candidate>],
    windows: &[(String, f32, f32)],
) {
    // An overlap between edited windows cannot unambiguously belong to one well.
    let mut owners = vec![None; xic.len()];
    for (index, &(_, beg, end)) in windows.iter().enumerate() {
        let first = xic.partition_point(|p| p.0 < f64::from(beg));
        let last = xic.partition_point(|p| p.0 <= f64::from(end));
        for owner in &mut owners[first..last] {
            *owner = Some(if owner.is_none() { index } else { usize::MAX });
        }
    }

    let mut i = 0;
    while i < xic.len() {
        let start = i;
        i += 1;
        let Some(first) = candidates[start] else {
            continue;
        };
        if matches!(owners[start], None | Some(usize::MAX)) {
            continue;
        }
        let mut previous = first.offset;
        let mut anchored = previous.abs() <= 0.5;
        let (mut low, mut high) = (previous, previous);
        while i < xic.len() && owners[i] == owners[start] {
            let Some(next) = candidates[i] else { break };
            if (next.offset - previous).abs() > 0.5 {
                break;
            }
            previous = next.offset;
            anchored |= previous.abs() <= 0.5;
            low = low.min(previous);
            high = high.max(previous);
            i += 1;
        }
        // Require three consecutive scans, a near-target observation and
        // actual movement. A static off-center ion is not evidence of drift.
        if i - start >= 3 && anchored && high - low >= 0.1 {
            for j in start..i {
                xic[j].1 = candidates[j].unwrap().sum;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_one_resolved_peak_and_interpolate_its_apex() {
        assert_eq!(summit(&[(10, 5), (11, 10), (12, 5)]), Some(11.0));
        assert_eq!(summit(&[(10, 4), (11, 10), (12, 8)]), Some(11.25));
        for profile in [
            &[][..],
            &[(10, 3)],
            &[(10, 3), (11, 5)],
            &[(10, 3), (11, 5), (12, 5), (13, 3)],
            &[(10, 3), (11, 7), (12, 5), (14, 1)],
            &[(10, 3), (11, 7), (12, 5), (13, 21), (14, 4)],
        ] {
            assert!(summit(profile).is_none());
        }
    }

    #[test]
    fn an_outside_ion_cannot_pull_the_window_off_target() {
        let target = Target {
            experiment: 0,
            mz: 100.0,
            half_width: 0.007,
        };
        let calibration = Calibration { a: 0.001, t0: 0.0 };
        let mut window = Window {
            lo: 99996.5,
            hi: 100003.5,
            target: 0,
            sum: 0.0,
        };
        // the shoulder overlaps the window but the summit is outside
        let bins = [(100003, 4), (100004, 100), (100005, 9)];
        assert!(measure(&bins, &mut window, &target, &calibration, 0).is_none());
        assert_eq!(window.sum, 54.0); // fixed window includes half the edge bin
    }

    #[test]
    fn tracking_needs_a_continuous_anchored_run_inside_one_well() {
        let check = |offsets: &[f64], bounds: &[(f32, f32)]| {
            let mut xic = (0..offsets.len())
                .map(|i| (i as f64, 1.0))
                .collect::<Vec<_>>();
            let candidates = offsets
                .iter()
                .map(|&offset| offset.is_finite().then_some(Candidate { offset, sum: 2.0 }))
                .collect::<Vec<_>>();
            let windows = bounds
                .iter()
                .map(|&(a, b)| (String::new(), a, b))
                .collect::<Vec<_>>();
            apply(&mut xic, &candidates, &windows);
            xic.iter().map(|p| p.1 as u32).collect::<Vec<_>>()
        };
        let one = [(0.0, 8.0)];
        let drift = [0.0, 0.3, 0.6, 0.9];
        assert_eq!(check(&drift, &one), [2; 4]);
        assert_eq!(check(&[0.9, 0.6, 0.3, 0.0], &one), [2; 4]);
        assert_eq!(check(&[0.2; 4], &one), [1; 4]);
        assert_eq!(check(&[0.6, 0.7, 0.9, 1.0], &one), [1; 4]);
        assert_eq!(check(&[0.0, 0.1, 0.9, 0.8], &one), [1; 4]);
        assert_eq!(check(&[0.0, 0.3, f64::NAN, 0.6, 0.9], &one), [1; 5]);
        assert_eq!(check(&drift, &[(0.0, 1.0), (2.0, 3.0)]), [1; 4]);
        assert_eq!(check(&drift, &[(0.0, 2.0), (1.0, 3.0)]), [1; 4]);
        assert_eq!(check(&drift, &[(1.0, 3.0)]), [1, 2, 2, 2]);
        assert_eq!(check(&drift, &[]), [1; 4]);
    }
}
