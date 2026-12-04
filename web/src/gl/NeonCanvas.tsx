// One R3F canvas with the Hertzscape HDR pipeline: scene → HalfFloat target (postprocessing
// EffectComposer + RenderPass) → GridlineBloomPass (generated bloom programs) → canvas.
import { Canvas, useFrame, useThree } from "@react-three/fiber";
import { EffectComposer, RenderPass } from "postprocessing";
import { createContext, useContext, useEffect, useMemo, type ReactNode } from "react";
import * as THREE from "three";
import { hexToLinear, TRON } from "../theme/tron";
import { GridlineBloomPass, type BloomSettings } from "./bloomPass";
import { StructBuffer } from "./struct";

export interface NeonRig {
  globals: StructBuffer;
  bloom: GridlineBloomPass | null;
}

const RigContext = createContext<NeonRig | null>(null);

export function useRig(): NeonRig {
  const r = useContext(RigContext);
  if (!r) throw new Error("useRig outside NeonCanvas");
  return r;
}

export const DEFAULT_BLOOM: BloomSettings = {
  threshold: TRON.bloom.threshold,
  knee: 0.35,
  intensity: TRON.bloom.intensity,
  radius: TRON.bloom.radius,
  scanline: TRON.scanline.opacity,
  grain: TRON.scanline.grain * 0.6,
  aberration: 1.2,
  vignette: 0.3,
};

export interface NeonCanvasProps {
  /** Accessible name of the canvas element (W-04). */
  label: string;
  children?: ReactNode;
  bloom?: Partial<BloomSettings>;
  exposure?: number;
  glow?: number;
  fogDensity?: number;
  /** Virtual time source (seconds). */
  time: () => number;
  /** 0..1 grid pulse energy. */
  energy?: () => number;
  camera?: { position: [number, number, number]; fov?: number };
  /** Fixed DPR (deterministic screenshots use 1). */
  dpr?: number;
}

export function NeonCanvas(p: NeonCanvasProps) {
  const rig = useMemo<NeonRig>(() => ({ globals: new StructBuffer("Globals"), bloom: null }), []);
  return (
    <Canvas
      flat
      linear
      dpr={p.dpr ?? [1, 2]}
      frameloop="always"
      gl={{ antialias: false, alpha: false, preserveDrawingBuffer: true, powerPreference: "high-performance" }}
      camera={{ position: p.camera?.position ?? [0, 0, 5], fov: p.camera?.fov ?? 45, near: 0.05, far: 400 }}
      style={{ display: "block", width: "100%", height: "100%" }}
    >
      <RigContext.Provider value={rig}>
        <Pipeline {...p} rig={rig} />
        {p.children}
      </RigContext.Provider>
    </Canvas>
  );
}

const _vp = new THREE.Matrix4();
const _size = new THREE.Vector2();

function Pipeline(p: NeonCanvasProps & { rig: NeonRig }) {
  const { gl, scene, camera, size } = useThree();
  const { rig } = p;

  useEffect(() => {
    gl.domElement.setAttribute("role", "img");
    gl.domElement.setAttribute("aria-label", p.label);
  }, [gl, p.label]);

  const composer = useMemo(() => {
    gl.setClearColor(new THREE.Color(TRON.fog.color), 1);
    gl.autoClear = true;
    const c = new EffectComposer(gl, { frameBufferType: THREE.HalfFloatType, multisampling: 0 });
    c.addPass(new RenderPass(scene, camera));
    const bloom = new GridlineBloomPass(rig.globals, { ...DEFAULT_BLOOM, ...p.bloom });
    bloom.renderToScreen = true;
    c.addPass(bloom);
    rig.bloom = bloom;
    return c;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [gl, scene, camera]);

  useEffect(() => () => composer.dispose(), [composer]);
  useEffect(() => composer.setSize(size.width, size.height), [composer, size.width, size.height]);
  useEffect(() => {
    rig.bloom?.apply({ ...DEFAULT_BLOOM, ...p.bloom });
  }, [rig, p.bloom]);

  const fog = useMemo(() => hexToLinear(TRON.fog.color), []);

  useFrame((_s, dt) => {
    camera.updateMatrixWorld();
    _vp.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    gl.getDrawingBufferSize(_size);
    rig.globals
      .setMat4("view_proj", _vp)
      .set("camera_pos", [camera.position.x, camera.position.y, camera.position.z, 1])
      .set("fog_color", fog)
      .set("fog_density", p.fogDensity ?? TRON.fog.density)
      .set("resolution", [_size.x, _size.y])
      .set("time", p.time())
      .set("glow", p.glow ?? TRON.grid.glow)
      .set("energy", p.energy?.() ?? 0)
      .set("exposure", p.exposure ?? 1)
      .set("uv_flip", -1);
    composer.render(dt);
  }, 1);

  return null;
}
