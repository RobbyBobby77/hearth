// GPU-accelerated living-fire animation for Firefellow's cutout illustration.
// Renders the exact artwork on a WebGL canvas with upward-scrolling multi-wave
// flame displacement masked strictly away from his face/eyes, real blinking
// eyelids matched to his exact eye coordinates, warm core flicker, and an
// interactive stoke flare on hover/click. Falls back cleanly to a static <img>
// if WebGL is unavailable or reduced motion is requested.

export interface FireShaderHandle {
  /** Temporarily stokes the flame higher (e.g., on hover or click). */
  stoke(boost?: number): void;
  /** Pauses or resumes the animation loop. */
  setPaused(paused: boolean): void;
  /** Releases WebGL resources and observers. */
  destroy(): void;
}

export interface FireShaderOptions {
  /** Base flame liveliness multiplier (default 1.0; use ~0.85 for tiny titlebar icon). */
  intensity?: number;
  /** Enable natural periodic eye blinks (default true). */
  blink?: boolean;
  /** Start paused (default false). */
  paused?: boolean;
}

// Padding fraction around the image inside the canvas so wild flame licks never clip.
const PAD_X = 0.16;
const PAD_TOP = 0.22;
const PAD_BOT = 0.05;

const VERT_SRC = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  v_uv = vec2(a_pos.x * 0.5 + 0.5, 0.5 - a_pos.y * 0.5);
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

const FRAG_SRC = `
precision mediump float;
uniform sampler2D u_tex;
uniform float u_time;
uniform float u_intensity;
uniform float u_blink;
uniform vec4 u_pad; // (left, top, scaleX, scaleY)
varying vec2 v_uv;

void main() {
  // Map padded canvas UV into [0,1] image space.
  vec2 p = vec2((v_uv.x - u_pad.x) / u_pad.z, (v_uv.y - u_pad.y) / u_pad.w);

  // Protect the glowing face & oval eyes so they stay razor-sharp while flames dance.
  vec2 faceCenter = vec2(0.515, 0.755);
  float faceDist = length((p - faceCenter) * vec2(1.18, 1.42));
  float faceProtect = smoothstep(0.19, 0.43, faceDist);

  // Stronger motion toward upper flame tips & outer side tongues.
  float heightFactor = smoothstep(0.92, 0.12, p.y);
  float sideBoost = 1.0 + 0.65 * smoothstep(0.17, 0.44, abs(p.x - 0.51));
  float tipBoost = 1.0 + 0.55 * smoothstep(0.45, 0.06, p.y);

  float t = u_time;
  // Multi-octave upward-traveling fire waves (sinuous plume + licking tongues + fast tip shimmer).
  float plume = sin(p.y * 5.0 - t * 4.8 + sin(p.x * 3.8 + t * 2.3) * 0.7) * 0.036;
  float lick  = sin(p.y * 12.2 - t * 8.6 + p.x * 7.8) * 0.017;
  float micro = sin(p.y * 23.0 - t * 14.2 - p.x * 11.5) * 0.008;
  float lift  = (sin(p.x * 8.8 + t * 5.6) * 0.016 + cos(p.y * 9.0 - t * 7.4) * 0.012);

  float mask = faceProtect * heightFactor * u_intensity;
  vec2 sampleUv = p + vec2((plume + lick + micro) * sideBoost * tipBoost, lift * 0.9) * mask;

  if (sampleUv.x < 0.0 || sampleUv.x > 1.0 || sampleUv.y < 0.0 || sampleUv.y > 1.0) {
    gl_FragColor = vec4(0.0);
    return;
  }

  vec4 col = texture2D(u_tex, sampleUv);
  if (col.a < 0.01) {
    gl_FragColor = vec4(0.0);
    return;
  }

  // Un-premultiply for clean color math, then re-premultiply on output.
  vec3 rgb = col.rgb / col.a;

  // Living upward firelight surge & subtle golden ember pulse.
  float waveGlow = (0.065 * sin(t * 7.6 - p.y * 6.5) + 0.04 * sin(t * 13.4 + p.x * 5.2)) * heightFactor * u_intensity;
  rgb *= (1.0 + waveGlow);
  float coreWarmth = smoothstep(0.55, 0.96, rgb.r) * (0.055 * sin(t * 5.4) + 0.035) * u_intensity;
  rgb += vec3(0.14, 0.07, 0.01) * coreWarmth;

  // Real blinking eyelids aligned to exact eye centers in firefellow-guy.png (297x379):
  // Left eye (106, 288.5), Right eye (203, 288.5), radii (21.5, 32).
  if (u_blink > 0.01) {
    vec2 eyeL = vec2(106.0 / 297.0, 288.5 / 379.0);
    vec2 eyeR = vec2(203.0 / 297.0, 288.5 / 379.0);
    vec2 eyeRad = vec2(22.5 / 297.0, 33.0 / 379.0);

    vec2 dL = (sampleUv - eyeL) / eyeRad;
    vec2 dR = (sampleUv - eyeR) / eyeRad;
    float inL = 1.0 - smoothstep(0.88, 1.04, length(dL));
    float inR = 1.0 - smoothstep(0.88, 1.04, length(dR));

    // Lid descends from top (-1) down to closed (+0.85) based on u_blink.
    float lidEdge = mix(-1.12, 0.86, u_blink);
    float coverL = inL * (1.0 - smoothstep(lidEdge - 0.14, lidEdge + 0.06, dL.y));
    float coverR = inR * (1.0 - smoothstep(lidEdge - 0.14, lidEdge + 0.06, dR.y));
    float cover = max(coverL, coverR);

    // Subtle dark amber curved lash line right along the descending eyelid rim.
    float rimL = inL * (1.0 - smoothstep(0.0, 0.22, abs(dL.y - lidEdge)));
    float rimR = inR * (1.0 - smoothstep(0.0, 0.22, abs(dR.y - lidEdge)));
    float rim = max(rimL, rimR) * smoothstep(0.08, 0.35, u_blink);

    vec3 bellyCream = vec3(0.996, 0.937, 0.706); // #FEEFB4 measured between eyes
    vec3 lashBrown  = vec3(0.34, 0.21, 0.12);
    rgb = mix(rgb, bellyCream, cover * 0.96);
    rgb = mix(rgb, lashBrown, rim * 0.92);
  }

  rgb = clamp(rgb, 0.0, 1.0);
  gl_FragColor = vec4(rgb * col.a, col.a);
}
`;

function compile(gl: WebGLRenderingContext, type: number, src: string): WebGLShader | null {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, src);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

/** Evaluates a natural blink curve (0 = open, 1 = closed) at time `t` seconds. */
export function blinkAmount(t: number): number {
  const period = 4.1;
  const local = ((t % period) + period) % period;
  // Primary blink at 2.80s..2.98s
  if (local >= 2.8 && local <= 2.98) {
    const p = (local - 2.8) / 0.18;
    return Math.sin(p * Math.PI);
  }
  // Occasional cute double-blink every third cycle
  const cycle = Math.floor(t / period);
  if (cycle % 3 === 1 && local >= 3.1 && local <= 3.26) {
    const p = (local - 3.1) / 0.16;
    return Math.sin(p * Math.PI);
  }
  return 0;
}

export function attachFireShader(
  canvas: HTMLCanvasElement,
  imageSrc: string,
  options: FireShaderOptions = {},
): FireShaderHandle | null {
  if (typeof window === "undefined") return null;
  const gl = canvas.getContext("webgl", { alpha: true, premultipliedAlpha: true, antialias: true });
  if (!gl) return null;

  const vert = compile(gl, gl.VERTEX_SHADER, VERT_SRC);
  const frag = compile(gl, gl.FRAGMENT_SHADER, FRAG_SRC);
  if (!vert || !frag) {
    if (vert) gl.deleteShader(vert);
    if (frag) gl.deleteShader(frag);
    return null;
  }

  const program = gl.createProgram();
  if (!program) return null;
  gl.attachShader(program, vert);
  gl.attachShader(program, frag);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    gl.deleteProgram(program);
    gl.deleteShader(vert);
    gl.deleteShader(frag);
    return null;
  }

  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const posLoc = gl.getAttribLocation(program, "a_pos");
  const uTime = gl.getUniformLocation(program, "u_time");
  const uIntensity = gl.getUniformLocation(program, "u_intensity");
  const uBlink = gl.getUniformLocation(program, "u_blink");
  const uPad = gl.getUniformLocation(program, "u_pad");

  const tex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);

  const baseIntensity = options.intensity ?? 1.0;
  const doBlink = options.blink ?? true;
  let paused = options.paused ?? false;
  let visible = true;
  let ready = false;
  let destroyed = false;
  let raf = 0;
  let stokeBoost = 0;
  let simTime = Math.random() * 10;
  let lastNow = performance.now();

  const scaleX = 1 / (1 + PAD_X * 2);
  const scaleY = 1 / (1 + PAD_TOP + PAD_BOT);
  const padLeft = PAD_X * scaleX;
  const padTop = PAD_TOP * scaleY;

  function resize() {
    const rect = canvas.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
  }

  function shouldAnimate() {
    return !destroyed && ready && !paused && visible;
  }

  function cancel() {
    if (raf) {
      cancelAnimationFrame(raf);
      raf = 0;
    }
  }

  function renderFrame() {
    if (destroyed || !ready || !gl) return;
    resize();
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.enableVertexAttribArray(posLoc);
    gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 0, 0);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.uniform1f(uTime, simTime);
    gl.uniform1f(uIntensity, baseIntensity + stokeBoost);
    gl.uniform1f(uBlink, doBlink ? blinkAmount(simTime) : 0);
    gl.uniform4f(uPad, padLeft, padTop, scaleX, scaleY);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  function onFrame(now: number) {
    raf = 0;
    if (destroyed) return;
    const dt = Math.min(0.05, Math.max(0, (now - lastNow) / 1000));
    lastNow = now;

    if (!paused && visible) {
      simTime += dt;
      stokeBoost = Math.max(0, stokeBoost - dt * 1.45);
    }

    renderFrame();
    if (shouldAnimate()) {
      raf = requestAnimationFrame(onFrame);
    }
  }

  function schedule() {
    if (!shouldAnimate() || raf) return;
    lastNow = performance.now();
    raf = requestAnimationFrame(onFrame);
  }

  const img = new Image();
  img.onload = () => {
    if (destroyed) return;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, 1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
    ready = true;
    renderFrame();
    schedule();
  };
  img.src = imageSrc;

  const ro =
    typeof ResizeObserver !== "undefined"
      ? new ResizeObserver(() => {
          if (destroyed || !ready) return;
          renderFrame();
          schedule();
        })
      : null;
  ro?.observe(canvas);

  const io =
    typeof IntersectionObserver !== "undefined"
      ? new IntersectionObserver(([entry]) => {
          visible = entry.isIntersecting;
          if (visible) schedule();
          else cancel();
        })
      : null;
  io?.observe(canvas);

  return {
    stoke(boost = 0.85) {
      if (destroyed) return;
      stokeBoost = Math.min(1.15, Math.max(stokeBoost, boost));
      schedule();
    },
    setPaused(next: boolean) {
      paused = next;
      if (paused) cancel();
      else schedule();
    },
    destroy() {
      destroyed = true;
      cancel();
      ro?.disconnect();
      io?.disconnect();
      gl.deleteTexture(tex);
      gl.deleteBuffer(buf);
      gl.deleteProgram(program);
      gl.deleteShader(vert);
      gl.deleteShader(frag);
    },
  };
}
