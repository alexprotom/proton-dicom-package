//! Reader for ROOT `TTree::Scan()` text output, e.g.
//!
//! ```text
//! ************************************************
//! *    Row   *       x.x *       y.y * WEPL.WEPL *
//! ************************************************
//! *        0 *         0 *         0 *         0 *
//! *        1 *         0 *         1 * 0.3162373 *
//! ```
//!
//! x and y are integer bin indices; the value column is the WEPL.

use crate::config::InputCfg;
use std::path::Path;

/// WEPL map in DICOM pixel order: `data[row * cols + col]`, row 0 = top.
pub struct Image {
    pub rows: usize,
    pub cols: usize,
    /// WEPL in the input unit.
    pub data: Vec<f64>,
    pub x_range: (i64, i64),
    pub y_range: (i64, i64),
    pub entries: usize,
    pub missing: usize,
    pub duplicates: usize,
}

fn fields(line: &str) -> Option<Vec<&str>> {
    let t = line.trim();
    if !t.starts_with('*') || !t.ends_with('*') || t.len() < 2 {
        return None;
    }
    let inner = &t[1..t.len() - 1];
    if inner.chars().all(|c| c == '*') {
        return None; // separator line
    }
    Some(inner.split('*').map(str::trim).collect())
}

fn as_index(s: &str, what: &str, line_no: usize) -> Result<i64, String> {
    let v: f64 = s
        .parse()
        .map_err(|_| format!("line {line_no}: cannot parse {what} value '{s}'"))?;
    let r = v.round();
    if !v.is_finite() || (v - r).abs() > 1e-6 {
        return Err(format!(
            "line {line_no}: {what} = '{s}' is not an integer bin index"
        ));
    }
    Ok(r as i64)
}

/// Largest grid that is allocated whatever the number of entries (2048 x 2048).
const DENSE_CELLS: u64 = 1 << 22;
/// Largest grid that is allocated at all: 2^28 cells, 2 GiB of WEPL values.
const MAX_CELLS: u64 = 1 << 28;
/// Beyond [`DENSE_CELLS`], a grid needs at least one entry per this many cells.
const MAX_CELLS_PER_ENTRY: u64 = 64;

/// Columns and rows of the grid spanned by the bin indices, or why it is not
/// a usable image.
///
/// The indices come straight from a text file, so nothing is assumed about
/// them: the spans are computed without overflow, each side has to fit a
/// DICOM image (65535), and a grid that is large *and* almost empty is
/// refused - one stray index (a corrupt row, a wrong column) would otherwise
/// ask for gigabytes and take the whole run down instead of failing this
/// one file.
fn grid_size(x: (i64, i64), y: (i64, i64), entries: usize) -> Result<(usize, usize), String> {
    let span = |(lo, hi): (i64, i64)| {
        hi.checked_sub(lo)
            .and_then(|d| d.checked_add(1))
            .filter(|n| (1..=65535).contains(n))
    };
    let (Some(cols), Some(rows)) = (span(x), span(y)) else {
        return Err(format!(
            "bin indices x {}..{}, y {}..{} span more than 65535 pixels, too large for DICOM",
            x.0, x.1, y.0, y.1
        ));
    };
    let cells = cols as u64 * rows as u64;
    let sparse = cells > DENSE_CELLS && cells / MAX_CELLS_PER_ENTRY > entries as u64;
    if cells > MAX_CELLS || sparse {
        return Err(format!(
            "bin indices x {}..{}, y {}..{} make a {cols} x {rows} grid from only {entries} \
             entries - is there a stray index in the file?",
            x.0, x.1, y.0, y.1
        ));
    }
    Ok((cols as usize, rows as usize))
}

pub fn read_root_scan(path: &Path, cfg: &InputCfg) -> Result<Image, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read file: {e}"))?;

    let mut cols_idx: Option<(usize, usize, usize, usize)> = None; // (x, y, v, n_fields)
    let mut points: Vec<(i64, i64, f64)> = Vec::new();

    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        let Some(f) = fields(line) else { continue };

        match cols_idx {
            None => {
                let find = |name: &str| f.iter().position(|c| *c == name);
                if let (Some(x), Some(y), Some(v)) = (
                    find(&cfg.x_column),
                    find(&cfg.y_column),
                    find(&cfg.value_column),
                ) {
                    cols_idx = Some((x, y, v, f.len()));
                }
            }
            Some((xi, yi, vi, n)) => {
                if f.len() != n {
                    continue; // e.g. a repeated header after "Type <CR> to continue"
                }
                if f[xi] == cfg.x_column {
                    continue; // repeated header
                }
                let x = as_index(f[xi], &cfg.x_column, line_no)?;
                let y = as_index(f[yi], &cfg.y_column, line_no)?;
                let v: f64 = f[vi].parse().map_err(|_| {
                    format!(
                        "line {line_no}: cannot parse {} value '{}'",
                        cfg.value_column, f[vi]
                    )
                })?;
                points.push((x, y, v));
            }
        }
    }

    if cols_idx.is_none() {
        return Err(format!(
            "no header line with columns '{}', '{}', '{}' found (check [input] column names)",
            cfg.x_column, cfg.y_column, cfg.value_column
        ));
    }
    if points.is_empty() {
        return Err("no data rows found".into());
    }

    let (mut x0, mut x1, mut y0, mut y1) = (i64::MAX, i64::MIN, i64::MAX, i64::MIN);
    for &(x, y, _) in &points {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let (cols, rows) = grid_size((x0, x1), (y0, y1), points.len())?;

    let mut data = vec![f64::NAN; rows * cols];
    let mut filled = vec![false; rows * cols];
    let mut duplicates = 0;
    for &(x, y, v) in &points {
        let ix = (x - x0) as usize;
        let iy = (y - y0) as usize;
        let col = if cfg.x_axis_right { ix } else { cols - 1 - ix };
        let row = if cfg.y_axis_up { rows - 1 - iy } else { iy };
        let k = row * cols + col;
        if filled[k] {
            duplicates += 1;
        }
        filled[k] = true;
        data[k] = v;
    }

    let mut missing = 0;
    for v in data.iter_mut() {
        if !v.is_finite() {
            *v = cfg.missing_value;
            missing += 1;
        }
    }

    Ok(Image {
        rows,
        cols,
        data,
        x_range: (x0, x1),
        y_range: (y0, y1),
        entries: points.len(),
        missing,
        duplicates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn write(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("prad-rti-gen-reader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    const SCAN: &str = "\
************************************************
*    Row   *       x.x *       y.y * WEPL.WEPL *
************************************************
*        0 *         0 *         0 *         1 *
*        1 *         0 *         1 *         2 *
*        2 *         1 *         0 *         3 *
Type <CR> to continue or q to quit ==>
************************************************
*    Row   *       x.x *       y.y * WEPL.WEPL *
************************************************
*        3 *         1 *         1 *       nan *
*        4 *         2 *         0 *       4.5 *
************************************************
==> 5 selected entries
";

    #[test]
    fn reads_a_paged_scan_with_y_up() {
        let cfg = Config::default_config().input;
        let img = read_root_scan(&write("a.txt", SCAN), &cfg).unwrap();
        assert_eq!((img.cols, img.rows), (3, 2));
        assert_eq!(img.entries, 5);
        // y up: y = 1 is the top row
        assert_eq!(img.data, vec![2.0, 0.0, 0.0, 1.0, 3.0, 4.5]);
        // (2, 1) is absent and (1, 1) is NaN
        assert_eq!(img.missing, 2);
    }

    #[test]
    fn y_down_and_mirrored_x() {
        let mut cfg = Config::default_config().input;
        cfg.y_axis_up = false;
        cfg.x_axis_right = false;
        let img = read_root_scan(&write("b.txt", SCAN), &cfg).unwrap();
        assert_eq!(img.data, vec![4.5, 3.0, 1.0, 0.0, 0.0, 2.0]);
    }

    #[test]
    fn wrong_column_names_are_reported() {
        let mut cfg = Config::default_config().input;
        cfg.value_column = "dose".into();
        let err = read_root_scan(&write("c.txt", SCAN), &cfg).err().unwrap();
        assert!(err.contains("dose"), "{err}");
    }

    #[test]
    fn non_integer_indices_are_rejected() {
        let cfg = Config::default_config().input;
        let text = SCAN.replace(
            "*         2 *         0 *       4.5 *",
            "*       2.5 *         0 *       4.5 *",
        );
        let err = read_root_scan(&write("d.txt", &text), &cfg).err().unwrap();
        assert!(err.contains("not an integer"), "{err}");
    }

    #[test]
    fn a_stray_index_fails_the_file_instead_of_exhausting_memory() {
        let cfg = Config::default_config().input;
        // One corrupt row far outside the rest: 60001 x 60001 cells.
        let text = SCAN.replace(
            "*         2 *         0 *       4.5 *",
            "*     60000 *     60000 *       4.5 *",
        );
        let err = read_root_scan(&write("e.txt", &text), &cfg).err().unwrap();
        assert!(err.contains("stray index"), "{err}");
        // Indices no integer type holds: the span must not overflow.
        let text = SCAN.replace(
            "*         2 *         0 *       4.5 *",
            "*     1e300 *    -1e300 *       4.5 *",
        );
        let err = read_root_scan(&write("f.txt", &text), &cfg).err().unwrap();
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn grids_are_sized_from_the_index_spans() {
        assert_eq!(grid_size((0, 2), (0, 1), 5), Ok((3, 2)));
        assert_eq!(grid_size((-4, 4), (10, 10), 9), Ok((9, 1)));
        // A full 4096 x 4096 radiograph, and one with gaps, are fine.
        assert_eq!(
            grid_size((0, 4095), (0, 4095), 4096 * 4096),
            Ok((4096, 4096))
        );
        assert!(grid_size((0, 4095), (0, 4095), 4096 * 4096 / 10).is_ok());
        // A small grid may be as empty as it likes.
        assert!(grid_size((0, 2047), (0, 2047), 1).is_ok());
        assert!(grid_size((0, 65535), (0, 0), 65536).is_err());
        assert!(grid_size((0, 30000), (0, 30000), usize::MAX).is_err());
        assert!(grid_size((i64::MIN, i64::MAX), (0, 0), 2).is_err());
    }
}
