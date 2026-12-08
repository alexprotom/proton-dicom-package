# pct-recon

Reconstructs a proton CT volume from the list of measured particles that
WEPLator writes (a ROOT ntuple, one entry per particle), in one run of the
three steps of the ROOT macros of the reconstruction:

1. `Filter.C` - entry and exit points of every particle, statistical cuts
   per projection;
2. `Save_MLP_steps.C` - the most likely path of every particle through the
   object, in the frame of the object;
3. `DV_Sequence.C` / `DV_Optimize.C` - the iterative least-squares solution
   for the relative stopping power (RSP) of every voxel.

The projections of step 3 run on the graphics card (wgpu: Direct3D 12,
Vulkan or Metal) or on all processors. The volume is written as DICOM CT
series, one per step of every iteration.

```text
pct-recon scan.root                     # config/pct-recon.md, GPU -> scan\RSP_it01_step1\ ...
pct-recon scan.root --device cpu -o out
pct-recon --init-config                 # the commented pct-recon.md
```

`pct-recon.md` in this folder is the commented default configuration; it is
compiled into the executable as the built-in defaults. `src/project.wgsl` is
the GPU shader.

Full documentation: [docs/pct-recon.md](../../docs/pct-recon.md).
