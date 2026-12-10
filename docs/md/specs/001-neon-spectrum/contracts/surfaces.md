# Capability × surface matrix (designing-uniform-surfaces). X-01 checks every ✓ has a test.
| Capability | CLI | REST/WS | Web | Rust client | Electron | GPUI | Keyboard |
|---|---|---|---|---|---|---|---|
| Open source by URI | `--source` | `open` | URL bar + drop | `--source` | menu + drop | picker | `o` |
| List sources/devices | `sources` | `list_sources` | ✓ | ✓ | ✓ | ✓ | — |
| Configure FFT/window/avg | flags | `configure` | panel | Iced panel | panel | panel | `[ ]` fft size, `w` window |
| Zoom FFT band (T14) | `--zoom CENTER:SPAN` | `configure` `zoom` | Zoom input, `z`/`Z` | `--zoom`, `z`/`Z`, ±peak | n/a: web UI | `--zoom`, `z`/`Z` | `z` in / `Z` out |
| Add/remove view (mesh, waterfall, strip, scope, constellation, tunnel) | `--view` | n/a (client side) | ✓ | ✓ | ✓ | ✓ | `1-7`, `x` remove |
| Multiple meshes bound to streams/bands | `--view mesh3d:stream=1` | `subscribe` | ✓ | ✓ | ✓ | ✓ | `m` add mesh |
| Pause/resume/seek | `--start/--end` | `pause/resume/seek` | ✓ | ✓ | ✓ | ✓ | `space`, `←/→` |
| Export PNG/JSON/CSV | `analyze --png/--json/--csv` | `GET /api/snapshot` | ✓ | ✓ | ✓ | ✓ | `s` |
| Emit pipeline diagram (d2) | `pipeline --emit d2` | `GET /api/pipeline.d2` | ✓ (render svg) | — | ✓ | — | — |
| Record raw stream | `record` | `POST /api/record` | ✓ | ✓ | ✓ | ✓ | `r` |
