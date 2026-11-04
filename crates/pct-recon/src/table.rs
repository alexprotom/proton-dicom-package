//! Column tables: the exchange format between ROOT and this tool.
//!
//! Every ROOT `TNtuple` of the original workflow (`WEPLator.root`, `TD.root`,
//! `SF.root`, `Hull.root`, `R_from_K.root`) is exported with
//! `root/export_ntuple.C` to one of two forms that [`Table::read`] detects by
//! content:
//!
//! * **text** — a header line with the column names, then one row per line,
//!   whitespace, comma, tab or semicolon separated; `#` starts a comment.
//!   ROOT `TTree::Scan()` output (`* Row * E0.E0 * ... *`) is accepted too,
//!   its `Row` column is dropped and a `branch.leaf` name also matches `leaf`.
//! * **binary** — magic `PDPTBL1\0`, u32 column count, the names (each as
//!   u16 length and UTF-8 bytes), u64 row count, then all values as
//!   little-endian f32, row by row. Compact and fast for tens of millions
//!   of events.
//!
//! Values are kept as f32, which is what the ntuples hold.

use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;

pub const BINARY_MAGIC: &[u8; 8] = b"PDPTBL1\0";

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub names: Vec<String>,
    pub rows: usize,
    /// Row-major: `data[row * names.len() + col]`.
    pub data: Vec<f32>,
}

impl Table {
    pub fn new(names: &[&str]) -> Table {
        Table {
            names: names.iter().map(|s| s.to_string()).collect(),
            rows: 0,
            data: Vec::new(),
        }
    }

    pub fn cols(&self) -> usize {
        self.names.len()
    }

    pub fn push_row(&mut self, row: &[f32]) {
        debug_assert_eq!(row.len(), self.names.len());
        self.data.extend_from_slice(row);
        self.rows += 1;
    }

    pub fn get(&self, row: usize, col: usize) -> f32 {
        self.data[row * self.names.len() + col]
    }

    pub fn row(&self, row: usize) -> &[f32] {
        let n = self.names.len();
        &self.data[row * n..(row + 1) * n]
    }

    /// Column index by name: exact match (case-insensitive) first, then the
    /// part after the last `.` (`E0.E0` matches `E0`).
    pub fn column_index(&self, name: &str) -> Option<usize> {
        fn leaf(s: &str) -> &str {
            s.rsplit('.').next().unwrap_or(s)
        }
        let want = name.trim();
        self.names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(want))
            .or_else(|| {
                self.names
                    .iter()
                    .position(|n| leaf(n).eq_ignore_ascii_case(leaf(want)))
            })
    }

    pub fn column(&self, name: &str) -> Result<Vec<f32>, String> {
        let c = self
            .column_index(name)
            .ok_or_else(|| format!("no column '{name}' (columns: {})", self.names.join(", ")))?;
        let n = self.names.len();
        Ok((0..self.rows).map(|r| self.data[r * n + c]).collect())
    }

    // ---- reading ------------------------------------------------------------

    pub fn read(path: &Path) -> Result<Table, String> {
        let file = std::fs::File::open(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut reader = BufReader::with_capacity(1 << 20, file);
        let head = reader
            .fill_buf()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if head.starts_with(BINARY_MAGIC) {
            Table::read_binary(&mut reader).map_err(|e| format!("{}: {e}", path.display()))
        } else {
            Table::read_text(&mut reader).map_err(|e| format!("{}: {e}", path.display()))
        }
    }

    pub fn read_binary(r: &mut impl Read) -> Result<Table, String> {
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if &magic != BINARY_MAGIC {
            return Err("not a PDPTBL1 binary table".into());
        }
        let ncols = read_u32(r)? as usize;
        if ncols == 0 || ncols > 4096 {
            return Err(format!("implausible column count {ncols}"));
        }
        let mut names = Vec::with_capacity(ncols);
        for _ in 0..ncols {
            let len = read_u16(r)? as usize;
            let mut b = vec![0u8; len];
            r.read_exact(&mut b).map_err(|e| e.to_string())?;
            names.push(String::from_utf8(b).map_err(|_| "column name is not UTF-8")?);
        }
        let rows = read_u64(r)? as usize;
        let n = rows.checked_mul(ncols).ok_or("table too large")?;
        let mut bytes = vec![0u8; n * 4];
        r.read_exact(&mut bytes).map_err(|e| {
            format!("truncated table ({rows} rows x {ncols} columns expected): {e}")
        })?;
        let data: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        Ok(Table { names, rows, data })
    }

    pub fn read_text(r: &mut impl BufRead) -> Result<Table, String> {
        let mut names: Vec<String> = Vec::new();
        let mut skip_col: Option<usize> = None; // the ROOT scan `Row` column
        let mut data: Vec<f32> = Vec::new();
        let mut rows = 0usize;
        let mut line = String::new();
        let mut line_no = 0usize;
        loop {
            line.clear();
            if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                break;
            }
            line_no += 1;
            let t = line.trim();
            if t.is_empty()
                || t.starts_with('#')
                || t.starts_with("Type <CR>")
                || t.starts_with("==>")
            {
                continue;
            }
            let mut fields: Vec<&str> = Vec::with_capacity(16);
            let scan = t.starts_with('*') && t.ends_with('*') && t.len() >= 2;
            if scan {
                let inner = &t[1..t.len() - 1];
                if inner.chars().all(|c| c == '*') {
                    continue; // separator line
                }
                fields.extend(inner.split('*').map(str::trim));
            } else {
                fields.extend(
                    t.split([' ', '\t', ',', ';'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty()),
                );
            }
            if fields.is_empty() {
                continue;
            }
            if names.is_empty() {
                if fields.iter().all(|f| f.parse::<f64>().is_ok()) {
                    return Err(format!(
                        "line {line_no}: the first line must name the columns"
                    ));
                }
                if scan && fields[0].eq_ignore_ascii_case("Row") {
                    skip_col = Some(0);
                }
                names = fields
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| Some(*i) != skip_col)
                    .map(|(_, f)| f.to_string())
                    .collect();
                continue;
            }
            // a repeated header (paged scan output)
            if scan && fields.len() == names.len() + skip_col.map_or(0, |_| 1) {
                let first = skip_col.map_or(0, |_| 1);
                if fields[first] == names[0] {
                    continue;
                }
            }
            let expected = names.len() + skip_col.map_or(0, |_| 1);
            if fields.len() != expected {
                return Err(format!(
                    "line {line_no}: {} values, expected {expected}",
                    fields.len()
                ));
            }
            for (i, f) in fields.iter().enumerate() {
                if Some(i) == skip_col {
                    continue;
                }
                let v: f32 = f.parse().map_err(|_| {
                    format!(
                        "line {line_no}: cannot parse '{f}' in column {}",
                        names[i - skip_col.map_or(0, |_| 1)]
                    )
                })?;
                data.push(v);
            }
            rows += 1;
        }
        if names.is_empty() {
            return Err("empty table".into());
        }
        Ok(Table { names, rows, data })
    }

    // ---- writing ------------------------------------------------------------

    pub fn write_binary(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        let r = (|| -> std::io::Result<()> {
            w.write_all(BINARY_MAGIC)?;
            w.write_all(&(self.names.len() as u32).to_le_bytes())?;
            for n in &self.names {
                w.write_all(&(n.len() as u16).to_le_bytes())?;
                w.write_all(n.as_bytes())?;
            }
            w.write_all(&(self.rows as u64).to_le_bytes())?;
            for v in &self.data {
                w.write_all(&v.to_le_bytes())?;
            }
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }

    /// Header line and whitespace-separated rows.
    pub fn write_text(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        let r = (|| -> std::io::Result<()> {
            writeln!(w, "{}", self.names.join(" "))?;
            let n = self.names.len();
            for row in 0..self.rows {
                for c in 0..n {
                    if c > 0 {
                        w.write_all(b" ")?;
                    }
                    write!(w, "{}", fmt_f32(self.data[row * n + c]))?;
                }
                w.write_all(b"\n")?;
            }
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }

    /// The layout of ROOT `TTree::Scan("*")` output, as read by prad-rti-gen:
    /// a `Row` column, then the columns, 9 characters wide.
    pub fn write_root_scan(&self, path: &Path) -> Result<(), String> {
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        let r = (|| -> std::io::Result<()> {
            let n = self.names.len();
            let border = "*".repeat(1 + 11 + 12 * n);
            writeln!(w, "{border}")?;
            write!(w, "*    Row   *")?;
            for name in &self.names {
                write!(w, " {name:>9} *")?;
            }
            writeln!(w)?;
            writeln!(w, "{border}")?;
            for row in 0..self.rows {
                write!(w, "* {row:>8} *")?;
                for c in 0..n {
                    write!(w, " {:>9} *", fmt_g(self.data[row * n + c] as f64))?;
                }
                writeln!(w)?;
            }
            writeln!(w, "{border}")?;
            w.flush()
        })();
        r.map_err(|e| format!("writing {}: {e}", path.display()))
    }
}

fn read_u16(r: &mut impl Read) -> Result<u16, String> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u16::from_le_bytes(b))
}
fn read_u32(r: &mut impl Read) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}
fn read_u64(r: &mut impl Read) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(b))
}

/// Shortest text that reads back as the same f32.
pub fn fmt_f32(v: f32) -> String {
    if v == 0.0 || !v.is_finite() || (v.abs() >= 1e-4 && v.abs() < 1e9) {
        format!("{v}")
    } else {
        format!("{v:e}")
    }
}

/// `%g`-like formatting with 7 significant digits (what ROOT's Scan prints).
pub fn fmt_g(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if v == 0.0 {
        return "0".into();
    }
    let exp = v.abs().log10().floor() as i32;
    let s = if (-5..7).contains(&exp) {
        let decimals = (6 - exp).max(0) as usize;
        format!("{v:.decimals$}")
    } else {
        format!("{v:.6e}")
    };
    // trim trailing zeros of the fraction (and of an exponent's mantissa)
    if let Some(e) = s.find('e') {
        let (m, x) = s.split_at(e);
        let m = if m.contains('.') {
            m.trim_end_matches('0').trim_end_matches('.')
        } else {
            m
        };
        format!("{m}{x}")
    } else if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pct-recon-table-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    #[test]
    fn f32_round_trips() {
        for v in [
            0.0f32,
            1.5308084e-15,
            -3.061617e-16,
            123456.79,
            1e12,
            f32::MAX,
            0.1,
        ] {
            assert_eq!(fmt_f32(v).parse::<f32>().unwrap(), v, "{v}");
        }
        assert_eq!(fmt_f32(0.5), "0.5");
        assert_eq!(fmt_f32(2.0), "2");
    }

    #[test]
    fn g_formatting() {
        assert_eq!(fmt_g(0.0), "0");
        assert_eq!(fmt_g(3.0), "3");
        assert_eq!(fmt_g(0.3546601), "0.3546601");
        assert_eq!(fmt_g(-12.5), "-12.5");
        assert_eq!(fmt_g(123456.0), "123456");
        assert_eq!(fmt_g(1234567.0), "1234567");
        assert_eq!(fmt_g(12345678.0), "1.234568e7");
        assert_eq!(fmt_g(0.00001234), "0.00001234");
        assert_eq!(fmt_g(0.000001234), "1.234e-6");
    }

    #[test]
    fn text_and_binary_round_trip() {
        let mut t = Table::new(&["E0", "wepl", "t"]);
        t.push_row(&[200.0, 3.5, 0.0]);
        t.push_row(&[200.0, -0.25, 1.0]);
        let p = tmp("a.txt");
        t.write_text(&p).unwrap();
        assert_eq!(Table::read(&p).unwrap(), t);
        let p = tmp("a.bin");
        t.write_binary(&p).unwrap();
        assert_eq!(Table::read(&p).unwrap(), t);
        let p = tmp("a.scan");
        t.write_root_scan(&p).unwrap();
        let back = Table::read(&p).unwrap();
        assert_eq!(back.names, t.names);
        assert_eq!(back.data, t.data);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("************************************************\n*    Row   *"));
        assert!(text.contains("*        1 *       200 *     -0.25 *         1 *\n"));
    }

    #[test]
    fn reads_root_scan_with_pager_lines() {
        let s = "\
************************************************
*    Row   *     E0.E0 * wepl.wepl *       t.t *
************************************************
*        0 *       200 *       3.5 *         0 *
Type <CR> to continue or q to quit ==>
************************************************
*    Row   *     E0.E0 * wepl.wepl *       t.t *
************************************************
*        1 *       200 *     -0.25 *         1 *
************************************************
==> 2 selected entries
";
        let p = tmp("scan.txt");
        std::fs::write(&p, s).unwrap();
        let t = Table::read(&p).unwrap();
        assert_eq!(t.rows, 2);
        assert_eq!(t.column_index("wepl"), Some(1));
        assert_eq!(t.column_index("E0"), Some(0));
        assert_eq!(t.column("t").unwrap(), vec![0.0, 1.0]);
    }

    #[test]
    fn csv_with_comments() {
        let p = tmp("c.csv");
        std::fs::write(&p, "# comment\nx,y\n1,2\n\n3,4\n").unwrap();
        let t = Table::read(&p).unwrap();
        assert_eq!(t.rows, 2);
        assert_eq!(t.row(1), &[3.0, 4.0]);
        assert!(t.column("z").unwrap_err().contains("no column 'z'"));
    }

    #[test]
    fn missing_header_is_an_error() {
        let p = tmp("nohdr.txt");
        std::fs::write(&p, "1 2\n3 4\n").unwrap();
        assert!(Table::read(&p).unwrap_err().contains("name the columns"));
    }
}
