//! The volumes of a run - one per iteration, or one per step of every
//! iteration - as the mean of the blocks (what `Read_RSP.C` reads with its
//! `nBlocks`), and their DICOM CT series, each in a folder of its own.

use crate::config::{Algorithm, Config};
use rds_pct_core::ctimage::{self, Volume};
use rds_pct_core::dicom::{Identity, Product, SeriesContext, ds};
use std::path::{Path, PathBuf};

/// Most bytes the sums of the volumes may take.
const MAX_SUM_BYTES: u64 = 32 << 30;

/// The running sums of the volumes over the blocks.
pub struct Volumes {
    steps: usize,
    iterations: usize,
    every_step: bool,
    voxels: usize,
    sums: Vec<Vec<f64>>,
    blocks: Vec<u32>,
}

/// One volume: its iteration and step, from 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub iteration: usize,
    pub step: usize,
}

impl Key {
    /// Name of the series' folder and of its files: `RSP_it03_step2`, or
    /// `RSP_it03` when only the last step of each iteration is written.
    pub fn name(&self, every_step: bool, iterations: usize) -> String {
        let width = iterations.to_string().len().max(2);
        if every_step {
            format!("RSP_it{:0width$}_step{}", self.iteration, self.step)
        } else {
            format!("RSP_it{:0width$}", self.iteration)
        }
    }
}

/// A series that was written, for the report.
#[derive(Debug, Clone)]
pub struct Written {
    pub key: Key,
    pub dir: PathBuf,
    pub series_number: i32,
    pub summary: ctimage::Summary,
}

impl Volumes {
    pub fn new(cfg: &Config) -> Result<Volumes, String> {
        let r = &cfg.reconstruction;
        let voxels = r.voxels.iter().map(|n| *n as usize).product();
        // OS-SART has no steps: one volume per iteration.
        let (steps, every_step) = match r.algorithm {
            Algorithm::Dv => (r.steps as usize, cfg.output.every_step),
            Algorithm::Sart => (1, false),
        };
        let mut v = Volumes {
            steps,
            iterations: r.iterations as usize,
            every_step,
            voxels,
            sums: Vec::new(),
            blocks: Vec::new(),
        };
        let count = v.keys().len();
        if (count as u64) * (voxels as u64) * 8 > MAX_SUM_BYTES {
            return Err(format!(
                "{count} volumes of {voxels} voxels are more than this tool keeps in memory: \
                 set [output] every_step = false, or fewer iterations"
            ));
        }
        v.sums = vec![Vec::new(); count];
        v.blocks = vec![0; count];
        Ok(v)
    }

    /// Every volume that is written, in order.
    pub fn keys(&self) -> Vec<Key> {
        let mut keys = Vec::new();
        for iteration in 1..=self.iterations {
            for step in 1..=self.steps {
                if self.every_step || step == self.steps {
                    keys.push(Key { iteration, step });
                }
            }
        }
        keys
    }

    fn slot(&self, key: Key) -> Option<usize> {
        if self.every_step {
            Some((key.iteration - 1) * self.steps + key.step - 1)
        } else {
            (key.step == self.steps).then_some(key.iteration - 1)
        }
    }

    /// Add a block's volume after `step` of `iteration`.
    pub fn add(&mut self, key: Key, rsp: &[f64]) {
        let Some(slot) = self.slot(key) else {
            return;
        };
        let sum = &mut self.sums[slot];
        if sum.is_empty() {
            *sum = vec![0.0; self.voxels];
        }
        for (s, v) in sum.iter_mut().zip(rsp) {
            *s += v;
        }
        self.blocks[slot] += 1;
    }

    pub fn every_step(&self) -> bool {
        self.every_step
    }

    /// The keys of the last step of every iteration.
    pub fn iteration_keys(&self) -> Vec<Key> {
        (1..=self.iterations)
            .map(|iteration| Key {
                iteration,
                step: self.steps,
            })
            .collect()
    }

    /// The mean of the blocks added so far for `key`; `None` before the
    /// first.
    pub fn mean_so_far(&self, key: Key) -> Option<Vec<f64>> {
        let slot = self.slot(key)?;
        let n = f64::from(self.blocks[slot]);
        (n > 0.0).then(|| self.sums[slot].iter().map(|s| s / n).collect())
    }

    pub fn iterations(&self) -> usize {
        self.iterations
    }

    /// The mean volume of `key`, as the CT writer takes it.
    fn mean(&self, key: Key, cfg: &Config) -> Option<Volume> {
        let slot = self.slot(key)?;
        let n = self.blocks[slot];
        if n == 0 {
            return None;
        }
        let r = &cfg.reconstruction;
        let (low, _) = cfg.box_cm();
        Some(Volume {
            dims: r.voxels.map(|n| n as usize),
            voxel_mm: 10.0 * r.voxel_size_cm,
            edge_mm: low.map(|v| 10.0 * v),
            data: self.sums[slot]
                .iter()
                .map(|s| (s / f64::from(n)) as f32)
                .collect(),
        })
    }

    /// The folder of every series, inside `root`.
    pub fn dirs(&self, root: &Path) -> Vec<(Key, PathBuf)> {
        self.keys()
            .into_iter()
            .map(|k| (k, root.join(k.name(self.every_step, self.iterations))))
            .collect()
    }

    /// Write every volume as a CT series into a folder of its own inside
    /// `root`, replacing the slices of an earlier run there.
    pub fn write(
        &self,
        cfg: &Config,
        root: &Path,
        source: &Path,
        product: Product,
    ) -> Result<Vec<Written>, String> {
        let v = &cfg.volume;
        let r = &cfg.reconstruction;
        let ctx = SeriesContext::new(&cfg.study);
        let who = Identity {
            patient: &cfg.patient,
            study: &cfg.study,
            product,
        };
        let source_name = source
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut written = Vec::new();
        let mut series_number = v.series_number;
        for (key, dir) in self.dirs(root) {
            let Some(volume) = self.mean(key, cfg) else {
                continue;
            };
            let stem = key.name(self.every_step, self.iterations);
            let slices = ctimage::slice(&volume, &v.layout(), v.slice_thickness_mm)?;
            for old in ctimage::existing_slices(&dir, &stem)? {
                std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
            }
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let step_text = if self.every_step {
                format!(", step {} of {}", key.step, r.steps)
            } else {
                String::new()
            };
            let description = format!(
                "{} it {}{}",
                v.series_description,
                key.iteration,
                if self.every_step {
                    format!(" step {}", key.step)
                } else {
                    String::new()
                }
            );
            let derivation = format!(
                "RSP reconstructed by pct-recon from '{source_name}': iteration {} of {}{}, \
                 mean of {} blocks; {} x {} x {} voxels of {} mm; slices of {} mm along {}",
                key.iteration,
                r.iterations,
                step_text,
                cfg.mlp.blocks,
                r.voxels[0],
                r.voxels[1],
                r.voxels[2],
                ds(volume.voxel_mm),
                ds(slices.thickness_mm),
                v.slice_axis.name(),
            );
            let summary = ctimage::write_ct_series(
                &slices,
                &ctimage::Series {
                    output: v.output,
                    hu_to_rsp: &v.hu_to_rsp,
                    rescale_slope: v.rescale_slope,
                    rescale_type: &v.rescale_type,
                    window: &v.window,
                    patient_position: &v.patient_position,
                    series_number,
                    series_description: &description,
                    derivation: &derivation,
                },
                &who,
                &ctx,
                &dir,
                &stem,
            )?;
            written.push(Written {
                key,
                dir,
                series_number,
                summary,
            });
            series_number = series_number.saturating_add(1);
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_every_iteration_has_a_volume_of_its_own() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.algorithm = Algorithm::Dv;
        cfg.reconstruction.steps = 5;
        cfg.reconstruction.iterations = 7;
        let v = Volumes::new(&cfg).unwrap();
        let keys = v.keys();
        assert_eq!(keys.len(), 35);
        assert_eq!(
            keys[6],
            Key {
                iteration: 2,
                step: 2
            }
        );
        assert_eq!(keys[6].name(true, 7), "RSP_it02_step2");
        assert_eq!(
            Key {
                iteration: 12,
                step: 1
            }
            .name(true, 100),
            "RSP_it012_step1"
        );

        cfg.output.every_step = false;
        let v = Volumes::new(&cfg).unwrap();
        assert_eq!(v.keys().len(), 7);
        assert!(v.keys().iter().all(|k| k.step == 5));
        assert_eq!(v.keys()[0].name(false, 7), "RSP_it01");
    }

    #[test]
    fn os_sart_has_one_volume_per_iteration() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.algorithm = Algorithm::Sart;
        cfg.reconstruction.iterations = 16;
        cfg.output.every_step = true;
        let v = Volumes::new(&cfg).unwrap();
        let keys = v.keys();
        assert_eq!(keys.len(), 16);
        assert!(!v.every_step());
        assert_eq!(keys[15].name(v.every_step(), 16), "RSP_it16");
        assert_eq!(v.iteration_keys(), keys);
    }

    #[test]
    fn the_volume_is_the_mean_of_the_blocks() {
        let mut cfg = Config::default_config();
        cfg.reconstruction.voxels = [2, 1, 2];
        cfg.reconstruction.steps = 1;
        cfg.reconstruction.iterations = 1;
        let mut v = Volumes::new(&cfg).unwrap();
        let key = Key {
            iteration: 1,
            step: 1,
        };
        v.add(key, &[1.0, 2.0, 3.0, 4.0]);
        v.add(key, &[3.0, 2.0, 1.0, 0.0]);
        let mean = v.mean(key, &cfg).unwrap();
        assert_eq!(mean.data, [2.0; 4]);
        assert_eq!(mean.edge_mm, [-1.0, -0.5, -1.0]);
        assert_eq!(mean.voxel_mm, 1.0);
    }
}
