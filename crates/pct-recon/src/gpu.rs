//! The projections on the graphics card, through wgpu (Direct3D 12 on
//! Windows, Vulkan on Linux, Metal on macOS): no vendor SDK needs to be on
//! the machine, only its graphics driver.
//!
//! The tracks of a block are uploaded once, in chunks that each fit into
//! one storage buffer, and stay on the card for all iterations; each
//! projection is a pass of `project.wgsl` over every chunk. What the solver
//! needs in double precision - the dot products, the solution of the small
//! system of every iteration, the volume itself - stays on the processors.

use crate::grid::Grid;
use crate::project::{Projector, Weighting, fixed_scale};
use crate::tracks::{Tracks, UNIT_CM};
use bytemuck::{Pod, Zeroable};
use std::ops::Range;
use std::sync::mpsc;

/// Invocations per workgroup, as in the shader.
const WORKGROUP: u32 = 64;
/// Most bytes of points in one chunk, below the card's own limit.
const MAX_CHUNK_BYTES: u64 = 1 << 30;

/// The uniform block of `project.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Params {
    nx: i32,
    ny: i32,
    nz: i32,
    tracks: u32,
    pixel: f32,
    xlow: f32,
    ylow: f32,
    zlow: f32,
    uni: f32,
    scale: f32,
    unit: f32,
    flags: u32,
    groups_x: u32,
    pad: [u32; 3],
}

/// A graphics card, ready to run the shader: opened once per run.
pub struct Device {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    layout: wgpu::BindGroupLayout,
    count: wgpu::ComputePipeline,
    forward: wgpu::ComputePipeline,
    backward: wgpu::ComputePipeline,
    max_binding: u64,
    max_groups: u32,
}

/// Run `f` and report what the card said went wrong: running out of
/// memory, or anything it refused.
fn checked<T>(device: &wgpu::Device, what: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = f();
    let refused = pollster::block_on(validation.pop());
    let full = pollster::block_on(memory.pop());
    if let Some(e) = full {
        return Err(format!("{what}: the graphics card is out of memory ({e})"));
    }
    if let Some(e) = refused {
        return Err(format!("{what}: the graphics card refused it ({e})"));
    }
    Ok(value)
}

impl Device {
    /// The best graphics card of the machine; an error when there is none
    /// (or only a software renderer, which would be slower than the
    /// processors).
    pub fn open() -> Result<Device, String> {
        // Direct3D 12, Vulkan or Metal, unless WGPU_BACKEND says otherwise.
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        if std::env::var_os("WGPU_BACKEND").is_none() {
            desc.backends = wgpu::Backends::PRIMARY;
        }
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no graphics card found ({e})"))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return Err(format!(
                "the only graphics adapter is a software renderer ({})",
                info.name
            ));
        }
        let limits = adapter.limits();
        if limits.max_storage_buffers_per_shader_stage < 7 {
            return Err(format!(
                "the graphics card {} allows {} storage buffers per shader; 7 are needed",
                info.name, limits.max_storage_buffers_per_shader_stage
            ));
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("pct-recon"),
            required_features: wgpu::Features::empty(),
            required_limits: limits.clone(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| format!("the graphics card {} cannot be used ({e})", info.name))?;

        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(1, true),
            storage(2, true),
            storage(3, true),
            storage(4, true),
            storage(5, false),
            storage(6, false),
            storage(7, false),
        ];
        let (layout, count, forward, backward) = checked(&device, "the shader", || {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("projection"),
                entries: &entries,
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("projection"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("project.wgsl"),
                source: wgpu::ShaderSource::Wgsl(include_str!("project.wgsl").into()),
            });
            let pipeline = |entry: &str| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
            (
                layout,
                pipeline("count"),
                pipeline("forward"),
                pipeline("backward"),
            )
        })?;
        Ok(Device {
            name: format!("{} ({:?})", info.name, info.backend),
            device,
            queue,
            layout,
            count,
            forward,
            backward,
            max_binding: limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size),
            max_groups: limits.max_compute_workgroups_per_dimension,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn buffer(&self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            // A binding cannot be empty.
            size: size.max(16).next_multiple_of(4),
            usage,
            mapped_at_creation: false,
        })
    }

    fn upload(&self, label: &str, data: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let b = self.buffer(
            label,
            data.len() as u64,
            usage | wgpu::BufferUsages::COPY_DST,
        );
        if !data.is_empty() {
            let padded = data.len().next_multiple_of(4);
            if padded == data.len() {
                self.queue.write_buffer(&b, 0, data);
            } else {
                let mut v = data.to_vec();
                v.resize(padded, 0);
                self.queue.write_buffer(&b, 0, &v);
            }
        }
        b
    }

    /// Copy `bytes` of `src` back to the processors.
    fn read<T: Pod>(&self, src: &wgpu::Buffer, bytes: u64) -> Result<Vec<T>, String> {
        if bytes == 0 {
            return Ok(Vec::new());
        }
        let staging = self.buffer(
            "read back",
            bytes,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, bytes);
        self.queue.submit([enc.finish()]);
        let slice = staging.slice(0..bytes);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| format!("the graphics card stopped answering ({e})"))?;
        rx.recv()
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("reading back from the graphics card failed ({e})"))?;
        let data = {
            let view = slice
                .get_mapped_range()
                .map_err(|e| format!("reading back from the graphics card failed ({e})"))?;
            bytemuck::cast_slice::<u8, T>(&view).to_vec()
        };
        staging.unmap();
        Ok(data)
    }
}

/// A part of the tracks of a block, with its buffers on the card.
struct Chunk {
    first: usize,
    tracks: u32,
    params: wgpu::Buffer,
    vals: wgpu::Buffer,
    counts: wgpu::Buffer,
    bind: wgpu::BindGroup,
    groups: (u32, u32),
}

/// The tracks of one block on the card.
pub struct Gpu<'d> {
    dev: &'d Device,
    grid: &'d Grid,
    w: Weighting,
    voxels: usize,
    field: wgpu::Buffer,
    acc: wgpu::Buffer,
    chunks: Vec<Chunk>,
    tracks: usize,
    counts: Vec<u32>,
}

impl<'d> Gpu<'d> {
    /// Upload the tracks of a block. `parts` are the track numbers where
    /// the parts that are projected on their own begin (the subsets of
    /// OS-SART; none for the DV sequence): a chunk never spans two parts.
    pub fn new(
        dev: &'d Device,
        grid: &'d Grid,
        tracks: &Tracks,
        w: Weighting,
        parts: &[usize],
    ) -> Result<Gpu<'d>, String> {
        let voxels = grid.voxels();
        let use_storage = wgpu::BufferUsages::STORAGE;
        let mask: Vec<u32> = grid.inside.iter().map(|b| u32::from(*b)).collect();
        let field_bytes = 4 * voxels as u64;
        let acc_bytes = 8 * voxels as u64;
        if acc_bytes > dev.max_binding {
            return Err(format!(
                "the voxel grid is too large for the graphics card {} (use --device cpu)",
                dev.name
            ));
        }

        // Chunks: as many tracks as fit their points into one binding, and
        // their workgroups into one dispatch.
        let max_words = (dev.max_binding.min(MAX_CHUNK_BYTES) / 4) as usize;
        let max_tracks =
            (dev.max_groups as usize * dev.max_groups.min(65535) as usize * WORKGROUP as usize)
                .min((dev.max_binding / 4) as usize - 1);
        let mut bounds = vec![0usize];
        let mut first = 0usize;
        let mut starts = parts.iter().copied().filter(|p| *p > 0).peekable();
        for k in 0..tracks.len() {
            while starts.next_if(|p| *p < k).is_some() {}
            if k > first && starts.next_if_eq(&k).is_some() {
                bounds.push(k);
                first = k;
            }
            let points = (tracks.start[k + 1] - tracks.start[first]) as usize;
            if (3 * points).div_ceil(2) > max_words || k + 1 - first > max_tracks {
                if k == first {
                    return Err("a single track has more points than a buffer holds".into());
                }
                bounds.push(k);
                first = k;
            }
        }
        if *bounds.last().unwrap() != tracks.len() {
            bounds.push(tracks.len());
        }

        checked(&dev.device, "uploading the tracks", || {
            let mask = dev.upload("mask", bytemuck::cast_slice(&mask), use_storage);
            let field = dev.buffer(
                "field",
                field_bytes,
                use_storage | wgpu::BufferUsages::COPY_DST,
            );
            let acc = dev.buffer(
                "sums",
                acc_bytes,
                use_storage | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            );
            let mut chunks = Vec::new();
            for w2 in bounds.windows(2) {
                let (a, b) = (w2[0], w2[1]);
                let n = (b - a) as u32;
                let base = tracks.start[a];
                let start: Vec<u32> = tracks.start[a..=b].iter().map(|s| s - base).collect();
                let pts = &tracks.points[tracks.start[a] as usize..tracks.start[b] as usize];
                let start = dev.upload("start", bytemuck::cast_slice(&start), use_storage);
                let pts = dev.upload("points", bytemuck::cast_slice(pts), use_storage);
                let vals = dev.buffer(
                    "values",
                    4 * u64::from(n),
                    use_storage | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                );
                let counts = dev.buffer(
                    "counts",
                    4 * u64::from(n),
                    use_storage | wgpu::BufferUsages::COPY_SRC,
                );
                let params = dev.buffer(
                    "params",
                    std::mem::size_of::<Params>() as u64,
                    wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                );
                let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("projection"),
                    layout: &dev.layout,
                    entries: &[
                        (0, &params),
                        (1, &start),
                        (2, &pts),
                        (3, &mask),
                        (4, &field),
                        (5, &vals),
                        (6, &counts),
                        (7, &acc),
                    ]
                    .map(|(binding, b)| wgpu::BindGroupEntry {
                        binding,
                        resource: b.as_entire_binding(),
                    }),
                });
                let groups = n.div_ceil(WORKGROUP).max(1);
                let x = groups.min(dev.max_groups.min(65535));
                chunks.push(Chunk {
                    first: a,
                    tracks: n,
                    params,
                    vals,
                    counts,
                    bind,
                    groups: (x, groups.div_ceil(x)),
                });
            }
            (field, acc, chunks)
        })
        .map(|(field, acc, chunks)| Gpu {
            dev,
            grid,
            w,
            voxels,
            field,
            acc,
            chunks,
            tracks: tracks.len(),
            counts: Vec::new(),
        })
        .map_err(|e| {
            format!(
                "{e}: a block of {} tracks does not fit; use more [mlp] blocks, or --device cpu",
                tracks.len()
            )
        })
    }

    fn params(&self, chunk: &Chunk, scale: f64, flags: u32) -> Params {
        let g = self.grid;
        Params {
            nx: g.nx,
            ny: g.ny,
            nz: g.nz,
            tracks: chunk.tracks,
            pixel: g.pixel,
            xlow: g.xlow,
            ylow: g.ylow,
            zlow: g.zlow,
            uni: self.w.uni as f32,
            scale: scale as f32,
            unit: UNIT_CM as f32,
            flags,
            groups_x: chunk.groups.0,
            pad: [0; 3],
        }
    }

    /// The chunks that make up `part`; an error when a chunk lies only
    /// partly in it (a part that was not named to [`Gpu::new`]).
    fn chunks_of(&self, part: &Range<usize>) -> Result<Vec<&Chunk>, String> {
        let mut out = Vec::new();
        let mut covered = 0usize;
        for c in &self.chunks {
            let end = c.first + c.tracks as usize;
            if c.first >= part.start && end <= part.end {
                out.push(c);
                covered += c.tracks as usize;
            } else if c.first < part.end && end > part.start {
                return Err(format!(
                    "tracks {}..{} are not a part the tracks were uploaded in",
                    part.start, part.end
                ));
            }
        }
        if covered != part.len() {
            return Err(format!(
                "tracks {}..{} are not on the card",
                part.start, part.end
            ));
        }
        Ok(out)
    }

    /// One pass of `pipeline` over the chunks of `part`.
    fn pass(
        &self,
        pipeline: &wgpu::ComputePipeline,
        scale: f64,
        flags: u32,
        part: &Range<usize>,
    ) -> Result<(), String> {
        let chunks = self.chunks_of(part)?;
        checked(&self.dev.device, "a projection", || {
            for chunk in &chunks {
                self.dev.queue.write_buffer(
                    &chunk.params,
                    0,
                    bytemuck::bytes_of(&self.params(chunk, scale, flags)),
                );
            }
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                for chunk in &chunks {
                    pass.set_bind_group(0, &chunk.bind, &[]);
                    pass.dispatch_workgroups(chunk.groups.0, chunk.groups.1, 1);
                }
            }
            self.dev.queue.submit([enc.finish()]);
        })
    }

    /// One value per track of `part` from the buffers `of` its chunks.
    fn read_tracks<T: Pod>(
        &self,
        part: &Range<usize>,
        of: impl Fn(&Chunk) -> &wgpu::Buffer,
    ) -> Result<Vec<T>, String> {
        let mut out = Vec::with_capacity(part.len());
        for chunk in self.chunks_of(part)? {
            out.extend(self.dev.read::<T>(of(chunk), 4 * u64::from(chunk.tracks))?);
        }
        Ok(out)
    }
}

impl Projector for Gpu<'_> {
    fn describe(&self) -> String {
        format!("GPU, {}", self.dev.name)
    }

    fn len(&self) -> usize {
        self.tracks
    }

    fn counts(&mut self) -> Result<Vec<u32>, String> {
        let all = 0..self.tracks;
        self.pass(&self.dev.count, 1.0, 0, &all)?;
        self.counts = self.read_tracks(&all, |c| &c.counts)?;
        Ok(self.counts.clone())
    }

    fn forward_part(&mut self, field: &[f64], part: Range<usize>) -> Result<Vec<f64>, String> {
        let f: Vec<f32> = field.iter().map(|v| *v as f32).collect();
        self.dev
            .queue
            .write_buffer(&self.field, 0, bytemuck::cast_slice(&f));
        self.pass(&self.dev.forward, 1.0, 0, &part)?;
        let p: Vec<f32> = self.read_tracks(&part, |c| &c.vals)?;
        Ok(p.into_iter().map(f64::from).collect())
    }

    fn backward_part(
        &mut self,
        values: Option<&[f64]>,
        part: Range<usize>,
    ) -> Result<Vec<f64>, String> {
        let counts = &self.counts[part.clone()];
        let sum_abs: f64 = match values {
            Some(v) => (0..part.len())
                .filter(|k| counts[*k] > 0)
                .map(|k| f64::from(v[k] as f32).abs())
                .sum(),
            None => counts.iter().filter(|c| **c > 0).count() as f64,
        };
        // The GPU rounds each contribution in single precision first; a
        // little headroom for that.
        let scale = fixed_scale(self.w.uni, f64::from(self.grid.pixel), 2.0 * sum_abs);
        if let Some(v) = values {
            for chunk in self.chunks_of(&part)? {
                let from = chunk.first - part.start;
                let mine: Vec<f32> = v[from..from + chunk.tracks as usize]
                    .iter()
                    .map(|x| *x as f32)
                    .collect();
                self.dev
                    .queue
                    .write_buffer(&chunk.vals, 0, bytemuck::cast_slice(&mine));
            }
        }
        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.acc, 0, None);
        self.dev.queue.submit([enc.finish()]);
        let flags = u32::from(self.w.along_track) | if values.is_none() { 2 } else { 0 };
        self.pass(&self.dev.backward, scale, flags, &part)?;
        let words: Vec<u32> = self.dev.read(&self.acc, 8 * self.voxels as u64)?;
        Ok(words
            .chunks_exact(2)
            .map(|w| {
                let fixed = (i64::from(w[1] as i32) << 32) | i64::from(w[0]);
                fixed as f64 / scale
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Region};
    use crate::project::Cpu;

    /// A grid of 24 x 10 x 24 voxels of 0.5 cm and slanted, bent tracks
    /// through it, some of them leaving at the top.
    fn setup(region: Region) -> (Grid, Tracks) {
        let mut cfg = Config::default_config();
        cfg.reconstruction.voxels = [24, 10, 24];
        cfg.reconstruction.voxel_size_cm = 0.5;
        cfg.reconstruction.region = region;
        let grid = Grid::new(&cfg);
        let mut tracks = Tracks::default();
        tracks.start.push(0);
        let mut state = 11u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) as f64) / (1u64 << 31) as f64
        };
        for _ in 0..20_000 {
            let angle = next() * std::f64::consts::TAU;
            let (sin, cos) = angle.sin_cos();
            let (x, y) = (next() * 12.0 - 6.0, next() * 5.6 - 2.8);
            let bend = next() * 0.4 - 0.2;
            for k in 0..9 {
                let z = -6.1 + 12.2 * k as f64 / 8.0;
                let along = x + bend * (z / 6.1).powi(2);
                let p = [along * cos - z * sin, y + 0.02 * z, along * sin + z * cos];
                tracks.points.push(p.map(|v| (v / UNIT_CM).round() as i16));
            }
            tracks.start.push(tracks.points.len() as u32);
            tracks.wepl.push((8.0 + next()) as f32);
        }
        (grid, tracks)
    }

    #[test]
    fn the_gpu_projects_as_the_processors_do() {
        let dev = match Device::open() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("skipped: {e}");
                return;
            }
        };
        for (region, along_track) in [(Region::Cylinder, false), (Region::All, true)] {
            let (grid, tracks) = setup(region);
            let w = Weighting {
                uni: 1.0 / 12.0,
                along_track,
            };
            let mut gpu = Gpu::new(&dev, &grid, &tracks, w, &[]).unwrap();
            let mut cpu = Cpu::new(&grid, &tracks, w, 4);
            let (cg, cc) = (gpu.counts().unwrap(), cpu.counts().unwrap());
            let same = cg.iter().zip(&cc).filter(|(a, b)| a == b).count();
            assert!(same >= cc.len() - 2, "{same} of {} counts agree", cc.len());
            assert!(cc.iter().filter(|c| **c > 0).count() > 10_000);

            let field: Vec<f64> = (0..grid.voxels())
                .map(|v| 1.0 + (v % 13) as f64 * 0.1)
                .collect();
            let (fg, fc) = (gpu.forward(&field).unwrap(), cpu.forward(&field).unwrap());
            for (k, (a, b)) in fg.iter().zip(&fc).enumerate() {
                if cg[k] == cc[k] {
                    assert!(
                        (a - b).abs() <= 1e-5 * b.abs().max(1e-3),
                        "track {k}: {a} {b}"
                    );
                }
            }
            let values: Vec<f64> = (0..tracks.len()).map(|k| (k as f64 * 0.37).sin()).collect();
            for v in [None, Some(&values[..])] {
                let (bg, bc) = (gpu.backward(v).unwrap(), cpu.backward(v).unwrap());
                let size = bc.iter().fold(0.0f64, |m, x| m.max(x.abs()));
                let worst = bg
                    .iter()
                    .zip(&bc)
                    .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
                assert!(worst <= 1e-4 * size, "{worst} of {size}");
            }
            // Run to run, the GPU gives the same sums to the last bit.
            assert_eq!(
                gpu.backward(Some(&values)).unwrap(),
                gpu.backward(Some(&values)).unwrap()
            );
        }
    }

    #[test]
    fn a_subset_of_the_tracks_is_projected_on_its_own() {
        let dev = match Device::open() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("skipped: {e}");
                return;
            }
        };
        let (grid, tracks) = setup(Region::All);
        let w = Weighting {
            uni: 1.0 / 12.0,
            along_track: false,
        };
        let n = tracks.len();
        let parts = [0..7000, 7000..12345, 12345..n];
        let starts: Vec<usize> = parts.iter().map(|p| p.start).collect();
        let mut gpu = Gpu::new(&dev, &grid, &tracks, w, &starts).unwrap();
        let mut cpu = Cpu::new(&grid, &tracks, w, 4);
        gpu.counts().unwrap();
        cpu.counts().unwrap();
        let field: Vec<f64> = (0..grid.voxels()).map(|v| (v % 7) as f64 * 0.2).collect();
        let whole = gpu.forward(&field).unwrap();
        for part in &parts {
            let fg = gpu.forward_part(&field, part.clone()).unwrap();
            assert_eq!(fg, whole[part.clone()]);
            let values: Vec<f64> = (0..part.len()).map(|k| (k as f64 * 0.11).cos()).collect();
            let bg = gpu.backward_part(Some(&values), part.clone()).unwrap();
            let bc = cpu.backward_part(Some(&values), part.clone()).unwrap();
            let size = bc.iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let worst = bg
                .iter()
                .zip(&bc)
                .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
            assert!(worst <= 1e-4 * size, "{worst} of {size}");
        }
        // A range that cuts through a part is refused, not half done.
        let err = gpu.forward_part(&field, 100..9000).unwrap_err();
        assert!(err.contains("not a part"), "{err}");
    }
}
