use crate::file_revision::FileRevision;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Block {
    name: String,
    start: u64,
    length: usize,
}

struct Index {
    revision: Option<FileRevision>,
    value_bytes: usize,
    blocks: Vec<Block>,
}

#[derive(Clone, Default)]
pub struct PlotCache(Arc<Mutex<HashMap<PathBuf, Arc<Index>>>>);

impl PlotCache {
    // never hold the cache lock during disk reads
    fn index(&self, path: &Path, file: &mut File) -> io::Result<Arc<Index>> {
        let revision = FileRevision::read(file);
        if revision.is_some()
            && let Some(index) = self.0.lock().unwrap().get(path)
            && index.revision == revision
        {
            return Ok(Arc::clone(index));
        }
        let index = Arc::new(read_index(file, revision)?);
        if revision.is_some() && revision == FileRevision::read(file) {
            let mut cache = self.0.lock().unwrap();
            if cache
                .keys()
                .next()
                .is_some_and(|p| p.parent() != path.parent())
            {
                cache.clear();
            }
            cache.insert(path.to_owned(), Arc::clone(&index));
        }
        Ok(index)
    }

    pub fn names(&self, path: &Path) -> io::Result<Vec<String>> {
        let index = self.index(path, &mut File::open(path)?)?;
        Ok(index
            .blocks
            .iter()
            .map(|block| block.name.clone())
            .collect())
    }

    pub fn select(&self, path: &Path, name: &str) -> io::Result<Option<(Vec<u8>, usize)>> {
        let mut file = File::open(path)?;
        let index = self.index(path, &mut file)?;
        // keep the first match when transition names repeat
        let Some(block) = index.blocks.iter().find(|b| b.name == name) else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(block.start))?;
        let mut data = vec![0; block.length];
        file.read_exact(&mut data)?;
        if index.revision.is_some() && FileRevision::read(&file) != index.revision {
            return Err(io::Error::other(
                "plot data changed while loading, refresh the visualizer",
            ));
        }
        Ok(Some((data, index.value_bytes)))
    }
}

fn read_index(file: &mut File, revision: Option<FileRevision>) -> io::Result<Index> {
    fn read<const N: usize>(reader: &mut impl Read) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        reader.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    fn text<'a>(reader: &mut impl BufRead, buf: &'a mut Vec<u8>) -> io::Result<&'a str> {
        buf.clear();
        reader.read_until(0, buf)?;
        if buf.pop() != Some(0) {
            return Err(io::Error::other(
                "the visualizer data string terminator was missing",
            ));
        }
        std::str::from_utf8(buf).map_err(io::Error::other)
    }

    let length = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    // legacy plots start with a count and use f32. version 2 uses f64
    let count = u16::from_le_bytes(read(&mut reader)?);
    let (count, value_bytes) = if count == 0 {
        let version = u16::from_le_bytes(read(&mut reader)?);
        if version != 2 {
            return Err(io::Error::other(format!(
                "unsupported plot version {version}"
            )));
        }
        (u16::from_le_bytes(read(&mut reader)?), 8)
    } else {
        (count, 4)
    };
    let mut blocks = Vec::with_capacity(usize::from(count));
    let mut buf = Vec::new();
    for _ in 0..count {
        let name = text(&mut reader, &mut buf)?.to_owned();
        let start = reader.stream_position()?;
        let points = u32::from_le_bytes(read(&mut reader)?);
        let bytes = u64::from(points) * 2 * value_bytes;
        // seek permits jumping past EOF. check both points and the final window
        if bytes > length.saturating_sub(start + 4) {
            return Err(io::Error::other(
                "the visualizer data file ended unexpectedly",
            ));
        }
        reader.seek_relative(bytes as i64)?;
        let windows = u16::from_le_bytes(read(&mut reader)?);
        for _ in 0..windows {
            text(&mut reader, &mut buf)?;
            read::<8>(&mut reader)?;
        }
        let end = reader.stream_position()?;
        blocks.push(Block {
            name,
            start,
            length: usize::try_from(end - start).map_err(io::Error::other)?,
        });
    }
    Ok(Index {
        revision,
        value_bytes: value_bytes as usize,
        blocks,
    })
}
