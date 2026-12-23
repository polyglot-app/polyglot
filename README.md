<p align="center">
  <img src="icons/logo.png" alt="Polyglot logo" width="256" height="256" /><br />
  <a href="https://polyglotstudio.app">Website</a> &middot;
  <a href="https://polyglotstudio.app/#features">Features</a> &middot;
  <a href="https://polyglotstudio.app/#formats">Formats</a> &middot;
  <a href="https://polyglotstudio.app/docs">Documentation</a>
</p>

Polyglot is a modern AI-assisted translation studio; the free community edition is available as a beta preview for early feedback and the pro version will add peer to peer collaboration and is a commercial offering. The community edition is free forever and includes all the [features](https://polyglotstudio.app/#features) on the website.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://staging.polyglotstudio.app/screenshots/studio-overview-dark.webp" />
  <source media="(prefers-color-scheme: light)" srcset="https://staging.polyglotstudio.app/screenshots/studio-overview-light.webp" />
  <img alt="Polyglot desktop app showing the workspace project tree, syntax-highlighted .mf2 editor, live diagnostics panel, and AI translation sidebar." src="https://staging.polyglotstudio.app/screenshots/studio-overview-dark.webp" />
</picture>

## Development

All Cargo tasks run via [`just`](https://github.com/casey/just) with `--locked` dependencies (see [`AGENTS.md`](AGENTS.md) for workspace rules):

```bash
just verify            # Run check, tests, and clippy
just run-gui           # Launch the desktop app
just run-cli -- --help # Run the CLI
```

## Contributing

External contributions to Polyglot Community Edition are welcome. Before a pull request can be merged, contributors must sign our [Contributor License Agreement](CLA.md) via the automated CLA check on the pull request.

## License

Polyglot is available under a dual-licensing model:

- **Polyglot Community Edition** (this repository) is licensed under the [GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later)](LICENSE).
- **Polyglot Pro** is licensed under the [Polyglot Pro Commercial License](LICENSE-PRO).

We are standing on the shoulders of giants see the [third party licenses](/THIRD_PARTY_LICENSES) for all the open-source contributions we depend upon.
