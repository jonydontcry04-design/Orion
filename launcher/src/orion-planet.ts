// The Orion planet, alive: the terrain painted in Photoshop (public/brand/art/mapa.jpg)
// wrapped on a globe and lit by one fragment shader. It keeps the light, the ring and the
// colours of the still in planeta.webp. Capped at 30 frames a second and stopped while the
// window is hidden or the game runs, so it never competes with the game for the GPU.

const VERT = `attribute vec2 p; void main(){ gl_Position = vec4(p, 0., 1.); }`

const FRAG = `precision highp float;
uniform vec2 uRes; uniform float uT; uniform vec2 uC; uniform float uR; uniform float uDawn; uniform sampler2D uMap;

float hash(float n){ return fract(sin(n * 91.345) * 47453.5453); }
float grain(float r){ float i = floor(r), f = fract(r); f = f * f * (3. - 2. * f); return mix(hash(i), hash(i + 1.), f) * 2. - 1.; }

void main(){
  vec2 p = (gl_FragCoord.xy - uC) / uR;
  float d = length(p), px = 1.5 / uR;
  // At dawn the sun comes from behind the globe to its place.
  vec3 L = normalize(mix(vec3(.62, .78, -.55), vec3(.52, .74, .42), uDawn));
  vec4 o = vec4(0.);

  // The ring: a plane 24 degrees over, seen at a shallow angle.
  float c = .9135, s = .4067;
  vec2 q = vec2(p.x * c + p.y * s, (-p.x * s + p.y * c) / .235);
  float r = length(q);
  float soft = 1.2 * px / .235;
  float dust = smoothstep(1.24, 1.30, r) * smoothstep(1.545, 1.51, r) * .5
    + smoothstep(1.575 - soft, 1.585, r) * smoothstep(1.625 + soft, 1.61, r)
    + smoothstep(1.65, 1.67, r) * smoothstep(1.86, 1.72, r) * .4;
  dust *= .74 + .22 * grain(r * 64.) + .24 * grain(r * 23. + 40.);
  float ringLight = .42 + .58 * smoothstep(-1., .9, q.x / max(r, .001));
  vec3 ringCol = mix(vec3(.23, .075, .565), vec3(.66, .33, .97), smoothstep(1.26, 1.56, r));
  ringCol = mix(ringCol, vec3(.97, .93, 1.), smoothstep(1.565, 1.6, r) * smoothstep(1.64, 1.61, r)) * ringLight * 1.15;
  ringCol *= mix(.35, 1., uDawn);
  vec4 ring = vec4(ringCol, 1.) * clamp(dust, 0., 1.);
  bool front = q.y < 0.;

  // Air around the globe, brighter towards the sun.
  float towards = dot(normalize(p + .0001), normalize(L.xy));
  float air = exp(-max(d - 1., 0.) * 5.5) * (.16 + .3 * smoothstep(-.6, 1., towards)) + exp(-max(d - 1., 0.) * 34.) * .5 * smoothstep(-.5, .9, towards);
  o = vec4(vec3(.475, .145, .91) * air, air * .5);
  if(!front) o = ring + o * (1. - ring.a);

  if(d < 1. + px){
    float z = sqrt(max(0., 1. - d * d));
    vec3 n = normalize(vec3(p, z));
    // Lean 20 degrees, then turn.
    float a = 2.35 + uT * .022, ca = cos(a), sa = sin(a);
    vec3 m = vec3(n.x * .9397 + n.y * .342, -n.x * .342 + n.y * .9397, n.z);
    vec3 g = vec3(ca * m.x + sa * m.z, m.y, -sa * m.x + ca * m.z);
    float lon = atan(g.z, g.x) / 6.28318, lat = .5 - asin(clamp(g.y, -1., 1.)) / 3.14159;
    vec2 uv = vec2(lon, lat);
    vec3 alb = texture2D(uMap, uv).rgb;
    vec3 k = vec3(.4, .3, .3);
    float h = dot(alb, k), e = .0011;
    float gx = dot(texture2D(uMap, uv + vec2(e, 0.)).rgb, k) - h, gy = dot(texture2D(uMap, uv - vec2(0., e * 2.)).rgb, k) - h;
    // The slope of the terrain, back on the screen.
    vec3 east = normalize(vec3(-g.z, 0., g.x) + 1e-4), north = cross(east, g);
    vec3 slope = east * gx + north * gy;
    vec3 back = vec3(ca * slope.x - sa * slope.z, slope.y, sa * slope.x + ca * slope.z);
    back = vec3(back.x * .9397 - back.y * .342, back.x * .342 + back.y * .9397, back.z);
    vec3 nn = normalize(n - back * 5.5);
    float geo = dot(n, L), light = clamp(dot(nn, L), 0., 1.) * smoothstep(-.18, .35, geo);
    alb = mix(alb * alb * 1.25, alb, .35) * vec3(.92, .94, 1.);
    vec3 col = alb * (light * 1.75 + .06) + alb * clamp(dot(nn, normalize(vec3(-.8, -.25, .5))), 0., 1.) * vec3(.12, .05, .22);
    float edge = 1. - z;
    col += vec3(.62, .3, 1.) * pow(edge, 2.3) * smoothstep(-.35, .75, geo) * 1.1 + vec3(1., .93, 1.) * pow(edge, 7.) * smoothstep(0., .8, geo) * .9;
    col += vec3(.18, .07, .42) * pow(edge, 3.) * smoothstep(.2, -.8, geo);
    // The ring's shadow on the ground.
    float rs = length(vec2(q.x - .05, q.y + .72));
    col *= 1. - .5 * smoothstep(1.2, 1.34, rs) * smoothstep(1.75, 1.6, rs) * step(q.y, 0.);
    float cover = clamp((1. - d) / px + .5, 0., 1.);
    o = mix(o, vec4(col, 1.), cover);
  }
  if(front) o = ring + o * (1. - ring.a);
  gl_FragColor = vec4(min(o.rgb, vec3(1.)), clamp(o.a, 0., 1.)) * smoothstep(0., .25, uDawn + .02);
}`

type Place = { x: number; y: number; r: number; dawn?: boolean }

export function startOrionPlanet(canvas: HTMLCanvasElement, at: Place = { x: 0.56, y: 0.56, r: 0.3 }): void {
  const gl = canvas.getContext('webgl', { antialias: false, alpha: true, premultipliedAlpha: true, powerPreference: 'low-power' })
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
  const [uRes, uT, uC, uR, uDawn] = ['uRes', 'uT', 'uC', 'uR', 'uDawn'].map(name => gl.getUniformLocation(program, name))

  const still = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  let start = 0
  let last = 0
  let ready = false
  // The loop stops outright while the window is hidden or the game runs,
  // so the launcher costs the GPU nothing during play.
  const idle = () => document.hidden || document.documentElement.classList.contains('orion-quiet')
    || document.documentElement.classList.contains('orion-away')
  let running = false
  const wake = () => {
    if (running || !ready || idle() || !canvas.isConnected) return
    running = true
    requestAnimationFrame(frame)
  }
  document.addEventListener('visibilitychange', wake)
  window.addEventListener('orion-wake', wake)
  const frame = (now: number) => {
    // A page that hides the planet stops it too.
    if (!canvas.isConnected || idle()) {
      running = false
      return
    }
    requestAnimationFrame(frame)
    if (now - last < 32 || !canvas.clientWidth) return
    last = now
    const scale = Math.min(window.devicePixelRatio || 1, 1.25)
    const w = Math.max(2, Math.round(canvas.clientWidth * scale))
    const h = Math.max(2, Math.round(canvas.clientHeight * scale))
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w
      canvas.height = h
      gl.viewport(0, 0, w, h)
    }
    const time = (now - start) / 1000
    const dawn = !at.dawn || still ? 1 : 1 - (1 - Math.min(1, time / 1.7)) ** 3
    gl.uniform2f(uRes, w, h)
    gl.uniform1f(uT, still ? 0 : time)
    gl.uniform2f(uC, w * at.x, h * at.y)
    gl.uniform1f(uR, Math.min(w, h) * at.r)
    gl.uniform1f(uDawn, dawn)
    gl.drawArrays(gl.TRIANGLES, 0, 3)
  }

  const map = new Image()
  map.onload = () => {
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture())
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, map)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE)
    start = performance.now()
    ready = true
    canvas.classList.add('is-live')
    canvas.parentElement?.classList.add('is-live')
    wake()
  }
  map.src = '/brand/art/mapa.jpg'
}
