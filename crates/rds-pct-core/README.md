# rds-pct-core

What the tools of Rust DICOM Station: pCT package share. A library, not a
tool: it builds no executable, so neither the Windows installer nor the
snap lists it.

| module | |
|---|---|
| `rootfile` | reads the columns of a ROOT `TNtuple` (ROOT 6, zlib or uncompressed) without ROOT |
| `inputs` | the input files of a run: files, folders, wildcards, natural order |
| `dicom` | UIDs, Decimal Strings, the patient / study / equipment modules, the file meta information |
| `rtimage` | the DICOM RT Image writer for a WEPL map |
| `config` | the `[patient]`, `[study]` and `[geometry]` sections; configuration files in TOML or in Markdown (values in tables, `parse_markdown`), and how a file is laid over the built-in defaults |

A tool says who it is with a `dicom::Product` (name, version, and the tag
of its Implementation Version Name).

The tests of `rootfile` read the ROOT files in
`../prad-rti-gen/tests/data/`, which ROOT itself wrote.
