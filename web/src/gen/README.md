# web/src/gen — generated shaders, palettes and theme

Everything here except this README is written by `cargo run -p sa-shaders --bin shadergen`
from `shaders/*.wgsl` and `theme/tron.json`. Do not edit those files by hand; edit the WGSL or
the theme and regenerate. `scripts/check_generated.sh` and the `sa-shaders` test
`r03_generated_files_up_to_date` fail on drift.

## Files

| File | Contents |
|------|----------|
| `<module>.vert.glsl` / `<module>.frag.glsl` | GLSL ES 3.00 for a module with one entry point per stage |
| `<module>.<entry>.<stage>.glsl` | used when a module has several entry points for that stage (`bloom`, `points`) |
| `shaders.json` | reflection per entry point: file, uniform blocks (GLSL block name, WGSL group/binding, struct size, member offsets), textures (GLSL sampler name, WGSL texture/sampler), vertex attributes (WGSL name, location) |
| `palettes.json` | `order` (row order for a stacked 256 x N texture) and `rgba8_hex[name]`: 256 RGBA8 sRGB entries as 2048 hex chars |
| `theme.json` | normalized `theme/tron.json` |

## Binding the GLSL in three.js

naga generates GLSL that differs from WGSL in a few ways. Look names up in `shaders.json`
instead of hard-coding them:

1. **Version line.** Line 1 is `#version 300 es` (WebGL2 requires it to be the first line). Use
   `THREE.RawShaderMaterial` with `glslVersion` left `null` and no `defines`, so three.js passes
   the source through unchanged. If you set `glslVersion: THREE.GLSL3`, remove line 1 first,
   because three.js adds its own.
2. **Uniforms are std140 uniform blocks, one per stage.** Each WGSL `var<uniform>` becomes
   `layout(std140) uniform <Struct>_block_<N><Stage> { <Struct> _group_G_binding_B_<vs|fs>; }`.
   The vertex and fragment blocks have different names but the same layout, so bind one buffer
   to both. Struct sizes and member offsets are in `shaders.json` (`uniform_blocks[].members`).
   They match the WGSL layout, so the same packed bytes work for wgpu and WebGL. `Globals` is 128 B.
   - Recommended: build one `ArrayBuffer` per WGSL struct from the offsets and upload it with raw
     WebGL2 in `material.onBeforeRender`: `gl.getUniformBlockIndex(program, glsl_block)`,
     `gl.uniformBlockBinding`, then `gl.bindBufferBase(gl.UNIFORM_BUFFER, …)`.
   - Or use `THREE.UniformsGroup`: create one group per GLSL block name (a vertex group and a
     fragment group) with `setName(glsl_block)`, add uniforms in member order, and keep the
     explicit `_pad*` members so three's std140 packing matches the offsets.
3. **Textures.** WGSL keeps textures and samplers separate. In GLSL each texture becomes one
   combined `sampler2D` named `_group_G_binding_B_<vs|fs>` (`textures[].glsl`). Pass a
   `THREE.Texture` uniform under that name. Sampler state comes from the texture:
   - `history`: `THREE.DataTexture`, `FloatType`, `RedFormat`, `NearestFilter`, no mipmaps,
     `flipY = false`. It is read with `texelFetch`, so no float-linear extension is needed.
   - `palette`: a 256 x N `RGBA8` `DataTexture` built from `palettes.json` in `order`,
     `SRGBColorSpace`, `LinearFilter`, clamp to edge. Set `palette_v = (row + 0.5) / N`.
   - `bloom` `src_tex` / `bloom_tex`: render-target textures, `LinearFilter`, clamp to edge.
4. **Attributes.** Vertex inputs are named `_p2vs_location<N>`. Register geometry attributes
   under those names, for example `geometry.setAttribute('_p2vs_location0', …)`. For instanced
   inputs (`trace` p0/p1, `points` point) use `InstancedBufferAttribute` on an
   `InstancedBufferGeometry`. Varyings (`_vs2fs_location<N>`) and the fragment output
   (`_fs2p_location0`) link on their own.
5. **Coordinate conventions.** The GLSL is emitted *without* naga's coordinate-space
   adjustment. Pass three.js camera matrices (GL clip space, z in [-1, 1]) as
   `Globals.view_proj`, and set `Globals.uv_flip = -1.0`: GL render targets store row 0 at the
   bottom, while wgpu uses `uv_flip = +1.0`. Data textures need no flip.
6. **Output encoding.** `bloom` `fs_composite` writes tone-mapped (ACES) color. Set
   `BloomParams.encode_srgb = 1.0` when drawing straight to the WebGL canvas, and `0.0` when the
   target is an sRGB format that encodes on write.

Blend modes per pass are documented in the header comment of each `shaders/*.wgsl`.
