// Drives Firefellow's real-time WebGL living-fire shader on the website hero
// (rising multi-wave flame displacement, warm core flicker, natural blinking
// eyelids, interactive stoke/hop on hover & click) while honoring
// prefers-reduced-motion and the Pause/Play animation toggle.
(() => {
  const hero = document.querySelector(".hero-logo");
  const toggle = document.querySelector(".hero-logo-toggle");
  const img = hero?.querySelector("img.hero-guy");
  const stage = hero?.querySelector(".hero-guy-stage");
  if (!hero || !img || !stage) return;

  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let paused = false;
  let visible = true;
  let stokeBoost = 0;
  let raf = 0;
  let simTime = 1.2;
  let lastNow = performance.now();

  const PAD_X = 0.16;
  const PAD_TOP = 0.22;
  const PAD_BOT = 0.05;
  const scaleX = 1 / (1 + PAD_X * 2);
  const scaleY = 1 / (1 + PAD_TOP + PAD_BOT);
  const padLeft = PAD_X * scaleX;
  const padTop = PAD_TOP * scaleY;

  const VERT = `
    attribute vec2 a_pos;
    varying vec2 v_uv;
    void main() {
      v_uv = vec2(a_pos.x * 0.5 + 0.5, 0.5 - a_pos.y * 0.5);
      gl_Position = vec4(a_pos, 0.0, 1.0);
    }`;

  const FRAG = `
    precision mediump float;
    uniform sampler2D u_tex;
    uniform float u_time;
    uniform float u_intensity;
    uniform float u_blink;
    uniform vec4 u_pad;
    varying vec2 v_uv;
    void main() {
      vec2 p = vec2((v_uv.x - u_pad.x) / u_pad.z, (v_uv.y - u_pad.y) / u_pad.w);
      vec2 faceCenter = vec2(0.515, 0.755);
      float faceProtect = smoothstep(0.19, 0.43, length((p - faceCenter) * vec2(1.18, 1.42)));
      float heightFactor = smoothstep(0.92, 0.12, p.y);
      float sideBoost = 1.0 + 0.65 * smoothstep(0.17, 0.44, abs(p.x - 0.51));
      float tipBoost = 1.0 + 0.55 * smoothstep(0.45, 0.06, p.y);
      float t = u_time;
      float plume = sin(p.y * 5.0 - t * 4.8 + sin(p.x * 3.8 + t * 2.3) * 0.7) * 0.036;
      float lick  = sin(p.y * 12.2 - t * 8.6 + p.x * 7.8) * 0.017;
      float micro = sin(p.y * 23.0 - t * 14.2 - p.x * 11.5) * 0.008;
      float lift  = sin(p.x * 8.8 + t * 5.6) * 0.016 + cos(p.y * 9.0 - t * 7.4) * 0.012;
      float mask = faceProtect * heightFactor * u_intensity;
      vec2 sampleUv = p + vec2((plume + lick + micro) * sideBoost * tipBoost, lift * 0.9) * mask;
      if (sampleUv.x < 0.0 || sampleUv.x > 1.0 || sampleUv.y < 0.0 || sampleUv.y > 1.0) { gl_FragColor = vec4(0.0); return; }
      vec4 col = texture2D(u_tex, sampleUv);
      if (col.a < 0.01) { gl_FragColor = vec4(0.0); return; }
      vec3 rgb = col.rgb / col.a;
      float waveGlow = (0.065 * sin(t * 7.6 - p.y * 6.5) + 0.04 * sin(t * 13.4 + p.x * 5.2)) * heightFactor * u_intensity;
      rgb *= (1.0 + waveGlow);
      float coreWarmth = smoothstep(0.55, 0.96, rgb.r) * (0.055 * sin(t * 5.4) + 0.035) * u_intensity;
      rgb += vec3(0.14, 0.07, 0.01) * coreWarmth;
      if (u_blink > 0.01) {
        vec2 eyeL = vec2(106.0 / 297.0, 288.5 / 379.0);
        vec2 eyeR = vec2(203.0 / 297.0, 288.5 / 379.0);
        vec2 eyeRad = vec2(22.5 / 297.0, 33.0 / 379.0);
        vec2 dL = (sampleUv - eyeL) / eyeRad;
        vec2 dR = (sampleUv - eyeR) / eyeRad;
        float inL = 1.0 - smoothstep(0.88, 1.04, length(dL));
        float inR = 1.0 - smoothstep(0.88, 1.04, length(dR));
        float lidEdge = mix(-1.12, 0.86, u_blink);
        float cover = max(inL * (1.0 - smoothstep(lidEdge - 0.14, lidEdge + 0.06, dL.y)),
                          inR * (1.0 - smoothstep(lidEdge - 0.14, lidEdge + 0.06, dR.y)));
        float rim = max(inL * (1.0 - smoothstep(0.0, 0.22, abs(dL.y - lidEdge))),
                        inR * (1.0 - smoothstep(0.0, 0.22, abs(dR.y - lidEdge)))) * smoothstep(0.08, 0.35, u_blink);
        rgb = mix(rgb, vec3(0.996, 0.937, 0.706), cover * 0.96);
        rgb = mix(rgb, vec3(0.34, 0.21, 0.12), rim * 0.92);
      }
      rgb = clamp(rgb, 0.0, 1.0);
      gl_FragColor = vec4(rgb * col.a, col.a);
    }`;

  function blinkAmount(t) {
    const period = 4.1;
    const local = ((t % period) + period) % period;
    if (local >= 2.8 && local <= 2.98) return Math.sin(((local - 2.8) / 0.18) * Math.PI);
    if (Math.floor(t / period) % 3 === 1 && local >= 3.1 && local <= 3.26) return Math.sin(((local - 3.1) / 0.16) * Math.PI);
    return 0;
  }

  let gl = null;
  let canvas = null;
  let program = null;
  let buf = null;
  let tex = null;
  let ready = false;
  let posLoc = 0;
  let uTime = null, uIntensity = null, uBlink = null, uPad = null;

  function initWebGL() {
    canvas = document.createElement("canvas");
    canvas.className = "hero-guy-canvas";
    canvas.setAttribute("aria-hidden", "true");
    gl = canvas.getContext("webgl", { alpha: true, premultipliedAlpha: true, antialias: true });
    if (!gl) return false;

    const compile = (type, src) => {
      const s = gl.createShader(type);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      return gl.getShaderParameter(s, gl.COMPILE_STATUS) ? s : null;
    };
    const vs = compile(gl.VERTEX_SHADER, VERT);
    const fs = compile(gl.FRAGMENT_SHADER, FRAG);
    if (!vs || !fs) return false;
    program = gl.createProgram();
    gl.attachShader(program, vs);
    gl.attachShader(program, fs);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return false;

    buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    posLoc = gl.getAttribLocation(program, "a_pos");
    uTime = gl.getUniformLocation(program, "u_time");
    uIntensity = gl.getUniformLocation(program, "u_intensity");
    uBlink = gl.getUniformLocation(program, "u_blink");
    uPad = gl.getUniformLocation(program, "u_pad");

    tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);

    const upload = () => {
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, 1);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
      img.after(canvas);
      img.hidden = true;
      ready = true;
      renderFrame();
      schedule();
    };
    if (img.complete && img.naturalWidth > 0) upload();
    else img.addEventListener("load", upload, { once: true });
    if (typeof ResizeObserver !== "undefined") {
      new ResizeObserver(() => {
        if (!ready) return;
        renderFrame();
        schedule();
      }).observe(canvas);
    }
    return true;
  }

  function resize() {
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
  }

  function shouldAnimate() {
    return ready && !paused && !reduced.matches && visible;
  }

  function cancel() {
    if (raf) {
      cancelAnimationFrame(raf);
      raf = 0;
    }
  }

  function renderFrame() {
    if (!ready || !gl) return;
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
    gl.uniform1f(uIntensity, reduced.matches ? 0 : 1.22 + stokeBoost);
    gl.uniform1f(uBlink, reduced.matches ? 0 : blinkAmount(simTime));
    gl.uniform4f(uPad, padLeft, padTop, scaleX, scaleY);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  function onFrame(now) {
    raf = 0;
    const dt = Math.min(0.05, Math.max(0, (now - lastNow) / 1000));
    lastNow = now;
    if (shouldAnimate()) {
      simTime += dt;
      stokeBoost = Math.max(0, stokeBoost - dt * 1.45);
    }
    renderFrame();
    if (shouldAnimate()) raf = requestAnimationFrame(onFrame);
  }

  function schedule() {
    if (!shouldAnimate() || raf) return;
    lastNow = performance.now();
    raf = requestAnimationFrame(onFrame);
  }

  function sync() {
    const still = paused || reduced.matches;
    hero.classList.toggle("is-paused", still);
    if (toggle) {
      toggle.hidden = reduced.matches;
      toggle.textContent = paused ? "Play animation" : "Pause animation";
    }
    if (still) cancel();
    else schedule();
  }

  function stoke() {
    if (paused || reduced.matches) return;
    stokeBoost = 0.95;
    stage.classList.remove("is-hopping");
    void stage.offsetWidth;
    stage.classList.add("is-hopping");
    schedule();
  }

  stage.addEventListener("mouseenter", stoke);
  stage.addEventListener("pointerdown", stoke);
  toggle?.addEventListener("click", () => { paused = !paused; sync(); });
  reduced.addEventListener("change", sync);
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    if (visible) schedule();
    else cancel();
  }).observe(hero);

  if (!reduced.matches) initWebGL();
  sync();
})();
