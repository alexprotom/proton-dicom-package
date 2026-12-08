# radiograph-mlp

Reconstructs proton radiographs from the list of measured particles that
WEPLator writes - a ROOT ntuple `E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t` - and
writes them as DICOM RT Images, PNG pictures, or both. Every particle is put
where its most likely path between the two trackers crosses the image
plane. One radiograph per file, or one per angle of a turning object. A
port of the ROOT macros `Radiograph_MLP.C` and `RotatingMovie.C` that needs
no ROOT and works on all processors.

```text
radiograph-mlp WEPLator.root --png
radiograph-mlp WEPLator.root --geometry Geometry.md -o dicom
radiograph-mlp scan.root --angle-step 10 --deg-per-time 10 --png
radiograph-mlp --init-config                    # commented radiograph-mlp.md
radiograph-mlp --convert-geometry Geometry.txt  # -> Geometry.md
```

`radiograph-mlp.md` in this folder is the commented default configuration,
a Markdown document whose values are in tables; it is compiled into the
executable as the built-in defaults.

`tests/data/` holds the small ROOT files the tests read, the ROOT macros
that wrote them (`make-fixtures.C`, `make-rotation-fixture.C`), and what the
original macros make of them: `RG_Output_macro.txt` from `Radiograph_MLP.C`,
`rotating-movie/` from `RotatingMovie.C`. The tests compare the tool with
them.

Full documentation: [docs/radiograph-mlp.md](../../docs/radiograph-mlp.md).
