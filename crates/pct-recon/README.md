# pct-recon

Proton CT and proton radiography reconstruction: single-event WEPL data
(one row per proton, as produced by the WEPLator of
[pCT_sim](https://github.com/alexprotom/pCT_sim)) to WEPL radiographs and,
through most-likely-path tracking and an iterative least-squares solver, to
a volume of relative stopping power. Output as text, PNG and DICOM (RT
Image for the radiographs, a CT series for the volume).

```text
root -l -b -q 'root/export_ntuple.C("WEPLator.root", "WEPLator.bin")'
pct-recon --init-config                # commented pct-recon.toml
pct-recon radiograph WEPLator.bin -o run
pct-recon run WEPLator.bin -o run      # filter, mlp, reconstruct, export
```

`pct-recon.toml` in this folder is the commented default configuration; it
is compiled into the executable as the built-in defaults. `data/` holds the
built-in range-energy table, `root/` the ROOT macro that exports ntuples.

Full documentation: [docs/pct-recon.md](../../docs/pct-recon.md).
