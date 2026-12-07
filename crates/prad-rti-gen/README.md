# prad-rti-gen

Converts proton radiography WEPL maps - ROOT `TTree::Scan()` text output
(`Row | x.x | y.y | WEPL.WEPL`) - into DICOM RT Image files, and
reconstructed proton CT volumes - ROOT ntuples with the relative stopping
power (`It:X:Y:Z:RSP:dev`) - into DICOM CT Image series with the slice
thickness you choose.

```text
prad-rti-gen RG_Output_*.txt -o dicom
prad-rti-gen RSP_7.root --slice-thickness 3
prad-rti-gen --init-config        # commented prad-rti-gen.toml
```

`prad-rti-gen.toml` in this folder is the commented default configuration;
it is compiled into the executable as the built-in defaults.

`tests/data/` holds the small ROOT files the tests read, and the ROOT macro
that wrote them.

Full documentation: [docs/prad-rti-gen.md](../../docs/prad-rti-gen.md).
