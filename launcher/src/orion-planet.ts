// Orion backdrop: a neon ringed planet turning in space, drawn by one fragment
// shader. It runs at a capped frame rate, at reduced resolution, and stops while
// the window is hidden so it never competes with the game for the GPU.

const VERT = `attribute vec2 p; void main(){ gl_Position = vec4(p, 0., 1.); }`

const FRAG = `precision highp float;
uniform vec2 uRes; uniform float uT; uniform vec2 uC; uniform float uR;

float hash(vec3 p){ p = fract(p * .3183099 + .1); p *= 17.; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
float hash2(vec2 p){ return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise(vec3 x){
  vec3 i = floor(x), f = fract(x); f = f * f * (3. - 2. * f);
  return mix(mix(mix(hash(i), hash(i + vec3(1,0,0)), f.x), mix(hash(i + vec3(0,1,0)), hash(i + vec3(1,1,0)), f.x), f.y),
             mix(mix(hash(i + vec3(0,0,1)), hash(i + vec3(1,0,1)), f.x), mix(hash(i + vec3(0,1,1)), hash(i + vec3(1,1,1)), f.x), f.y), f.z);
}
float fbm(vec3 p){ float a = .5, s = 0.; for(int i = 0; i < 5; i++){ s += a * noise(p); p = p * 2.03 + 7.1; a *= .5; } return s; }

const vec3 NEON = vec3(.82, .22, 1.);
const vec3 HOT = vec3(1., .55, .98);
const vec3 CYAN = vec3(.35, .75, 1.);

void main(){
  vec2 frag = gl_FragCoord.xy;
  vec2 uv = frag / uRes;
  vec2 p = (frag - uC) / uR;
  float d = length(p);

  // Space: deep gradient, drifting nebula, twinkling stars.
  vec3 col = mix(vec3(.012, .006, .03), vec3(.06, .015, .13), uv.y * .8 + .1);
  float neb = fbm(vec3(uv * vec2(2.4, 1.6) + vec2(uT * .006, 0.), uT * .012));
  col += vec3(.36, .08, .62) * pow(neb, 3.) * 1.5;
  col += vec3(.1, .16, .5) * pow(fbm(vec3(uv * 3. + 9., uT * .01)), 4.) * 1.2;
  vec2 sg = frag / 3.2; vec2 si = floor(sg); float sr = hash2(si);
  if(sr > .985){
    vec2 sc = fract(sg) - .5 - (vec2(hash2(si + 3.1), hash2(si + 7.7)) - .5) * .6;
    float tw = .55 + .45 * sin(uT * (1. + sr * 5.) + sr * 90.);
    col += vec3(.9, .82, 1.) * smoothstep(.34, 0., length(sc)) * tw * (sr - .985) * 90.;
  }

  // Ring plane, seen at a shallow angle. Orthographic view down -z.
  vec3 n = normalize(vec3(-.30, .93, .21));
  vec3 u = normalize(cross(n, vec3(0., 0., 1.)));
  vec3 v = cross(n, u);
  float t = dot(vec3(p, 0.), n) / n.z;
  vec3 q = vec3(p, -t);
  float rr = length(q);
  float ang = atan(dot(q, v), dot(q, u));
  float band = smoothstep(1.32, 1.42, rr) * smoothstep(2.25, 2.0, rr);
  float grooves = .55 + .45 * sin(rr * 46.) * sin(rr * 17. + 1.3);
  float gap = smoothstep(.0, .035, abs(rr - 1.74));
  float flow = .7 + .3 * noise(vec3(ang * 5. - uT * .5, rr * 9., 0.));
  float ring = band * grooves * gap * flow;
  float comet = pow(max(0., cos(ang - uT * .42)), 60.) + .6 * pow(max(0., cos(ang + 2.1 - uT * .3)), 90.);
  vec3 ringCol = mix(NEON, HOT, smoothstep(1.4, 1.75, rr)) * ring * .8 + vec3(1., .85, 1.) * comet * band * .9;
  float ringGlow = smoothstep(2.5, 1.8, rr) * smoothstep(1.15, 1.45, rr) * .12;

  float sz = d < 1. ? sqrt(1. - d * d) : -9.;
  bool ringFront = q.z > sz;

  if(d >= 1.){
    // Atmosphere halo.
    float halo = exp(-(d - 1.) * 7.);
    col += NEON * halo * .55 + HOT * exp(-(d - 1.) * 30.) * .45;
    col += vec3(.3, .08, .55) * exp(-(d - 1.) * 1.8) * .22;
  } else {
    vec3 N = vec3(p, sz);
    float a = uT * .07;
    vec3 s = vec3(N.x * cos(a) + N.z * sin(a), N.y, -N.x * sin(a) + N.z * cos(a));
    s = vec3(s.x, s.y * .97 - s.z * .24, s.y * .24 + s.z * .97);
    float land = fbm(s * 2.3 + 3.);
    float mask = smoothstep(.46, .58, land);
    vec3 L = normalize(vec3(-.62, .5, .6));
    float diff = clamp(dot(N, L), 0., 1.);
    float night = smoothstep(.35, -.05, dot(N, L));
    vec3 sea = mix(vec3(.05, .015, .14), vec3(.2, .06, .46), fbm(s * 5.));
    vec3 rock = mix(vec3(.2, .06, .46), vec3(.5, .24, .86), fbm(s * 7. + 2.));
    vec3 surf = mix(sea * .7, rock, mask) * (.1 + .95 * diff);
    // Neon latitude and longitude lines, strongest on the night side.
    float lat = asin(clamp(s.y, -1., 1.)), lon = atan(s.z, s.x);
    float gl = smoothstep(.06, 0., abs(fract(lat * 5.73) - .5) - .44) + smoothstep(.05, 0., abs(fract(lon * 3.82) - .5) - .45);
    surf += mix(NEON, CYAN, .35 + .35 * sin(lon * 2. + uT * .3)) * gl * (.1 + .5 * night);
    // City lights along the coasts, and a pulse sweeping around the globe.
    float city = step(.72, noise(s * 42.)) * smoothstep(.44, .52, land) * smoothstep(.66, .54, land);
    surf += HOT * city * night * 1.4;
    float sweep = pow(max(0., cos(lon - uT * .5)), 40.);
    surf += NEON * sweep * (.12 + .3 * mask);
    // Ring shadow and rim light.
    surf *= 1. - .35 * band * step(q.z, sz) * 0.;
    float fres = pow(1. - sz, 2.6);
    surf += NEON * fres * .7 + HOT * pow(1. - sz, 8.) * .6;
    col = surf;
  }

  if(d >= 1. || ringFront){
    col = col * (1. - ring * .55) + ringCol + NEON * ringGlow;
  }

  // A small moon riding outside the ring.
  float ma = uT * .11 + 1.;
  vec3 m = 2.75 * (cos(ma) * u + sin(ma) * v);
  float md = length(p - m.xy) / .085;
  if(md < 1. && (d >= 1. || m.z > 0.)){
    float mz = sqrt(1. - md * md);
    float ml = clamp(dot(normalize(vec3((p - m.xy) / .085, mz)), normalize(vec3(-.62, .5, .6))), 0., 1.);
    col = mix(vec3(.05, .02, .12), vec3(.75, .55, 1.), ml) + NEON * pow(1. - mz, 3.) * .8;
  }

  float vig = smoothstep(1.25, .35, length(uv - .5));
  col *= .55 + .45 * vig;
  col = col * .86 / (1. + col * .4);
  gl_FragColor = vec4(pow(col, vec3(1.02)), 1.);
}`

export function startOrionPlanet(canvas: HTMLCanvasElement, at = { x: 0.56, y: 0.56, r: 0.3 }): void {
  const gl = canvas.getContext('webgl', { antialias: false, alpha: false, powerPreference: 'low-power' })
  if (!gl) return
  const compile = (type: number, source: string) => {
    const shader = gl.createShader(type)!
    gl.shaderSource(shader, source)
    gl.compileShader(shader)
    return shader
  }
  const program = gl.createProgram()!
  gl.attachShader(program, compile(gl.VERTEX_SHADER, VERT))
  gl.attachShader(program, compile(gl.FRAGMENT_SHADER, FRAG))
  gl.linkProgram(program)
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return
  gl.useProgram(program)
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW)
  const loc = gl.getAttribLocation(program, 'p')
  gl.enableVertexAttribArray(loc)
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0)
  const uRes = gl.getUniformLocation(program, 'uRes')
  const uT = gl.getUniformLocation(program, 'uT')
  const uC = gl.getUniformLocation(program, 'uC')
  const uR = gl.getUniformLocation(program, 'uR')
  canvas.classList.add('is-live')

  const still = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  const start = performance.now()
  let last = 0
  // The loop stops outright while the window is hidden or the game runs,
  // so the launcher costs the GPU nothing during play.
  const idle = () => document.hidden || document.documentElement.classList.contains('orion-quiet')
    || document.documentElement.classList.contains('orion-away')
  let running = false
  const wake = () => {
    if (running || idle() || !canvas.isConnected) return
    running = true
    requestAnimationFrame(frame)
  }
  document.addEventListener('visibilitychange', wake)
  window.addEventListener('orion-wake', wake)
  const frame = (now: number) => {
    if (!canvas.isConnected || idle()) {
      running = false
      return
    }
    requestAnimationFrame(frame)
    if (now - last < 32) return
    last = now
    const scale = 0.8
    const w = Math.max(2, Math.round(canvas.clientWidth * scale))
    const h = Math.max(2, Math.round(canvas.clientHeight * scale))
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w
      canvas.height = h
      gl.viewport(0, 0, w, h)
    }
    gl.uniform2f(uRes, w, h)
    gl.uniform1f(uT, still ? 12 : (now - start) / 1000 + 12)
    gl.uniform2f(uC, w * at.x, h * at.y)
    gl.uniform1f(uR, Math.min(w, h) * at.r)
    gl.drawArrays(gl.TRIANGLES, 0, 3)
  }
  wake()
}
