// the gui keeps only a fingerprint outside the project. the actual scans
// come from the existing v2 plot and are always integrated again
use crate::file_revision::FileRevision;
use crate::wiff::{Target, Xic, scan_path};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

pub struct TraceCache {
    key_path: PathBuf,
    raw: [FileRevision; 2],
    inputs: Sha256,
    loaded: Option<([u8; 32], FileRevision)>,
}

fn revisions(wiff: &Path) -> Option<[FileRevision; 2]> {
    Some([
        FileRevision::read(&File::open(wiff).ok()?)?,
        FileRevision::read(&File::open(scan_path(wiff)).ok()?)?,
    ])
}

impl TraceCache {
    pub fn open(wiff: &Path) -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("ECHOMSKIT_TRACE_CACHE")?);
        if !dir.is_absolute() {
            return None;
        }
        let raw = revisions(wiff)?;
        let path = std::path::absolute(wiff).ok()?;
        let name = Sha256::digest(path.as_os_str().as_encoded_bytes());
        let mut inputs = Sha256::new();
        inputs.update(env!("CARGO_PKG_VERSION"));
        inputs.update(name);
        for revision in raw {
            for value in revision.0 {
                inputs.update(value.to_le_bytes());
            }
        }
        Some(Self {
            key_path: dir.join(format!("{name:x}.key")),
            raw,
            inputs,
            loaded: None,
        })
    }

    pub fn set_targets(&mut self, targets: &[Target]) {
        self.inputs.update(targets.len().to_le_bytes());
        for target in targets {
            self.inputs.update(target.experiment.to_le_bytes());
            self.inputs.update(target.mz.to_le_bytes());
            self.inputs.update(target.half_width.to_le_bytes());
        }
    }

    // tracking restarts at each ejection, so edits can change the trace itself
    pub fn set_drift_windows(&mut self, windows: &[(String, f32, f32)]) {
        self.inputs.update(b"track_mz_drift_v1");
        self.inputs.update(windows.len().to_le_bytes());
        for (_, start, end) in windows {
            self.inputs.update(start.to_le_bytes());
            self.inputs.update(end.to_le_bytes());
        }
    }

    fn fingerprint(&self, bytes: &[u8]) -> [u8; 32] {
        self.inputs.clone().chain_update(bytes).finalize().into()
    }

    pub fn load<'a>(
        &mut self,
        wiff: &Path,
        plot: &Path,
        names: impl ExactSizeIterator<Item = &'a str>,
    ) -> Option<Vec<Xic>> {
        if std::env::var_os("ECHOMSKIT_REINTEGRATE")? != "1" {
            return None;
        }
        let key = fs::read(&self.key_path).ok()?;
        let key: [u8; 40] = key.try_into().ok()?;
        let size = u64::from_le_bytes(key[..8].try_into().ok()?);
        let mut file = File::open(plot).ok()?;
        if file.metadata().ok()?.len() != size {
            return None;
        }
        let revision = FileRevision::read(&file);
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(usize::try_from(size).ok()?).ok()?;
        file.read_to_end(&mut bytes).ok()?;
        let digest = self.fingerprint(&bytes);
        if key[8..] != digest || revisions(wiff)? != self.raw {
            return None;
        }
        let traces = read_traces(&bytes, names)?;
        self.loaded = revision.map(|r| (digest, r));
        Some(traces)
    }

    pub fn save(&self, wiff: &Path, plot: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let digest = self.fingerprint(bytes);
        // editing one acquisition needn't rewrite every other plot
        if let Some((previous, revision)) = self.loaded
            && digest == previous
            && File::open(plot)
                .ok()
                .and_then(|file| FileRevision::read(&file))
                == Some(revision)
        {
            return Ok(());
        }
        fs::write(plot, bytes)?;
        if revisions(wiff) == Some(self.raw) {
            let mut key = [0; 40];
            key[..8].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            key[8..].copy_from_slice(&digest);
            // an absent, incomplete or outdated key is just a cache miss
            let _ = fs::write(&self.key_path, key);
        }
        Ok(())
    }
}

fn read_traces<'a>(
    mut data: &[u8],
    names: impl ExactSizeIterator<Item = &'a str>,
) -> Option<Vec<Xic>> {
    fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
        let (bytes, rest) = data.split_at_checked(N)?;
        *data = rest;
        bytes.try_into().ok()
    }
    data = data.strip_prefix(&[0, 0, 2, 0])?;
    if usize::from(u16::from_le_bytes(take(&mut data)?)) != names.len() {
        return None;
    }
    let mut traces = Vec::with_capacity(names.len());
    for name in names {
        data = data.strip_prefix(name.as_bytes())?.strip_prefix(&[0])?;
        let count = u32::from_le_bytes(take(&mut data)?) as usize;
        let (points, rest) = data.split_at_checked(count.checked_mul(16)?)?;
        traces.push(
            points
                .chunks_exact(16)
                .map(|pair| {
                    (
                        f64::from_le_bytes(pair[..8].try_into().unwrap()),
                        f64::from_le_bytes(pair[8..].try_into().unwrap()),
                    )
                })
                .collect(),
        );
        data = rest;
        for _ in 0..u16::from_le_bytes(take(&mut data)?) {
            let end = data.iter().position(|&byte| byte == 0)?;
            data = data.get(end + 9..)?;
        }
    }
    data.is_empty().then_some(traces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_v2_traces_in_target_order_are_reusable() {
        let mut data = vec![0, 0, 2, 0, 2, 0];
        for name in ["a", "b"] {
            data.extend(name.as_bytes());
            data.extend([0, 1, 0, 0, 0]);
            data.extend(104.123456789_f64.to_le_bytes());
            data.extend(0.0123456789_f64.to_le_bytes());
            data.extend([1, 0, b'1', 0]);
            data.extend(1_u32.to_le_bytes());
            data.extend(1_u32.to_le_bytes());
        }
        let read = |data: &[u8]| read_traces(data, ["a", "b"].into_iter());
        let traces = read(&data).unwrap();
        assert_eq!(traces, vec![vec![(104.123456789, 0.0123456789)]; 2]);
        for end in 0..data.len() {
            assert!(read(&data[..end]).is_none());
        }
        assert!(read_traces(&data, ["b", "a"].into_iter()).is_none());
        assert!(read(&data[4..]).is_none());
        data.push(0);
        assert!(read(&data).is_none());
    }
}
