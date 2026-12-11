# rds-pct-gui

One window for the tools of the package: a tab per tool with its input
files, its options and every key of its configuration, and a Run button that
writes the settings to a configuration file, starts the tool with it and
shows what the tool prints.

```text
rds-pct-gui              # opens the window
rds-pct-gui --version
```

The settings of a tab are read from the template the tool itself has
compiled in (`crates/<tool>/<tool>.md`, `prad-rti-gen.toml`), so the window
always offers exactly the keys the tool reads, with the explanations of the
template as tooltips. The window checks no value itself: the tool does, as
it checks any configuration file.

Full documentation: [docs/rds-pct-gui.md](../../docs/rds-pct-gui.md).
