use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_SAMPLE_LIST: &str = "sample_list.csv";

pub fn sample_display_name(file: &str) -> String {
    let path = Path::new(file);
    match (path.extension(), path.file_stem()) {
        (Some(extension), Some(stem)) if extension.eq_ignore_ascii_case("wiff") => {
            stem.to_string_lossy().into_owned()
        }
        _ => file.to_string(),
    }
}

fn file_key(file: &str) -> String {
    let name = file.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    if name.to_ascii_lowercase().ends_with(".wiff2") {
        name[..name.len() - 6].to_lowercase()
    } else {
        sample_display_name(name).to_lowercase()
    }
}

pub fn window_index(label: &str) -> Option<u32> {
    label.split_whitespace().next()?.parse().ok()
}

pub fn normalized_header(value: &str) -> String {
    value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn find_sample_list(project: &Path) -> Option<PathBuf> {
    let exact = project.join(DEFAULT_SAMPLE_LIST);
    if exact.is_file() {
        return Some(exact);
    }
    fs::read_dir(project)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            name.ends_with(".csv")
                && !name.starts_with("._")
                && !name.starts_with("~$")
                && name.contains("sample")
                && name.contains("list")
                && path.is_file()
        })
        .min()
}

#[derive(Debug, PartialEq)]
pub struct Sample {
    pub name: String,
    pub id: String,
    well: String,
}

// a well can be ejected many times. only file and ejection identify a row
#[derive(Default)]
pub struct SampleList {
    rows: HashMap<(String, u32), Sample>,
}

impl SampleList {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, file: &str, label: &str) -> Option<&Sample> {
        let index = window_index(label)?;
        let row = self
            .rows
            .get(&(file_key(file), index))
            .or_else(|| self.rows.get(&(String::new(), index)))?;
        let well = label.split_whitespace().nth(1).unwrap_or_default();
        // marker ejections have a suffix in DabsInfo, absent in the worklist
        let well = well.split(':').next().unwrap_or_default();
        (row.well.is_empty() || well.is_empty() || row.well.eq_ignore_ascii_case(well))
            .then_some(row)
    }

    pub fn read(project: &Path) -> Result<Option<Self>, String> {
        let Some(path) = find_sample_list(project) else {
            return Ok(None);
        };
        let mut reader = csv::ReaderBuilder::new()
            .flexible(true)
            .from_path(&path)
            .map_err(|e| e.to_string())?;
        let headers = reader
            .headers()
            .map_err(|e| e.to_string())?
            .iter()
            .map(String::from)
            .collect::<Vec<_>>();
        let rows = reader
            .records()
            .map(|row| row.map(|r| r.iter().map(String::from).collect()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Self::from_table(&headers, &rows)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn from_table(headers: &[String], rows: &[Vec<String>]) -> Result<Self, String> {
        let headers = headers
            .iter()
            .map(|s| normalized_header(s))
            .collect::<Vec<_>>();
        let find = |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));
        let index = find(&["index", "ejection", "injection", "no"])
            .ok_or("the sample list needs an Index or No. column")?;
        let name = find(&["samplename"]);
        let id = find(&["sampleid"]);
        if name.is_none() && id.is_none() {
            return Err("the sample list needs a Sample Name or Sample_ID column".into());
        }
        let file = find(&["file", "filename", "datafile", "wiff"]);
        let well = find(&["well", "vialnumber"]);
        let mut ids = Self::default();
        for (i, row) in rows.iter().enumerate() {
            let cell = |col: Option<usize>| col.and_then(|c| row.get(c)).map_or("", |s| s.trim());
            let (name, id) = (cell(name), cell(id));
            if name.is_empty() && id.is_empty() {
                continue;
            }
            let number = cell(Some(index))
                .parse::<u32>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("invalid ejection number on row {}", i + 2))?;
            let sample = Sample {
                name: if name.is_empty() { id } else { name }.to_string(),
                id: if id.is_empty() { name } else { id }.to_string(),
                well: cell(well)
                    .split(':')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            };
            let key = (file_key(cell(file)), number);
            if ids
                .rows
                .get(&key)
                .is_some_and(|previous| *previous != sample)
            {
                return Err(format!(
                    "conflicting sample names for ejection {number} on row {}",
                    i + 2
                ));
            }
            ids.rows.insert(key, sample);
        }
        Ok(ids)
    }
}
