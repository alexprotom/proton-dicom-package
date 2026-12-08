# radiograph-mlp

Reconstructs a proton radiograph from the list of measured particles that
WEPLator writes - a ROOT ntuple `E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t` - and
writes it as a DICOM RT Image, a PNG picture, or both. Every particle is put
where its most likely path between the two trackers crosses the image
plane. A port of the ROOT macro `Radiograph_MLP.C` that needs no ROOT and
uses every processor.

```text
radiograph-mlp WEPLator.root --png
radiograph-mlp WEPLator.root --geometry Geometry.txt -o dicom
radiograph-mlp --init-config        # commented radiograph-mlp.toml
```

`radiograph-mlp.toml` in this folder is the commented default configuration;
it is compiled into the executable as the built-in defaults.

`tests/data/` holds the small ROOT file the tests read, the ROOT macro that
wrote it, and `RG_Output_macro.txt`: what the original `Radiograph_MLP.C`
makes of that file, which the tests compare the tool with.

Full documentation: [docs/radiograph-mlp.md](../../docs/radiograph-mlp.md).
