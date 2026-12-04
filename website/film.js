// The opening sequence: the Rendrix mark as a solid object, raymarched in WebGL.
// Scrolling takes it from outline to boxes to pixels to the finished surface.
// If WebGL is unavailable the flat SVG mark stays on screen.
(function () {
  "use strict";

  var film = document.querySelector("[data-film]");
  if (!film) return;
  var canvas = film.querySelector("canvas");
  var shots = Array.prototype.slice.call(film.querySelectorAll("[data-shot]"));
  var reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // Captions follow the scroll position whether or not the 3D scene runs.
  function progress() {
    var r = film.getBoundingClientRect();
    var span = r.height - window.innerHeight;
    return span > 0 ? Math.min(1, Math.max(0, -r.top / span)) : 0;
  }
  function caption() {
    var i = Math.min(shots.length - 1, Math.floor(progress() * shots.length));
    shots.forEach(function (shot, n) {
      shot.classList.toggle("is-on", n === i);
    });
  }
  film.classList.add("is-live");
  window.addEventListener("scroll", caption, { passive: true });
  caption();

  var gl = canvas.getContext("webgl", { antialias: false, alpha: false, powerPreference: "high-performance" });
  if (!gl) return;

  // The mark's outline, flattened to a polygon in the SVG's own coordinates.
  var pts = [[603, 304], [885, 304]];
  function curve(a, b, c) {
    var s = pts[pts.length - 1];
    for (var i = 1; i <= 16; i++) {
      var t = i / 16, u = 1 - t;
      pts.push([0, 1].map(function (k) {
        return u * u * u * s[k] + 3 * u * u * t * a[k] + 3 * u * t * t * b[k] + t * t * t * c[k];
      }));
    }
  }
  curve([965, 304], [1020, 358], [1020, 430]);
  curve([1020, 500], [962, 552], [877, 562]);
  pts.push([1013, 713], [870, 713], [679, 487], [836, 487]);
  curve([882, 487], [908, 464], [908, 436]);
  curve([908, 406], [884, 385], [852, 385]);
  pts.push([689, 385], [606, 687], [487, 687]);
  var poly = pts.map(function (p) {
    return [(p[0] - 753.5) / 272.5, (508.5 - p[1]) / 272.5];
  });

  // Bake a signed distance field of the outline into a texture (16 bits in R and G).
  var W = 416, H = 336, data = new Uint8Array(W * H * 4);
  for (var y = 0; y < H; y++) {
    var py = ((y + 0.5) / H) * 2.1 - 1.05;
    for (var x = 0; x < W; x++) {
      var px = ((x + 0.5) / W) * 2.6 - 1.3;
      var best = 1e9, inside = false;
      for (var i = 0, j = poly.length - 1; i < poly.length; j = i++) {
        var a = poly[i], b = poly[j];
        var ex = b[0] - a[0], ey = b[1] - a[1], wx = px - a[0], wy = py - a[1];
        var h = Math.min(1, Math.max(0, (wx * ex + wy * ey) / (ex * ex + ey * ey || 1)));
        var dx = wx - ex * h, dy = wy - ey * h;
        best = Math.min(best, dx * dx + dy * dy);
        if (a[1] > py !== b[1] > py && px < a[0] + ((py - a[1]) * ex) / ey) inside = !inside;
      }
      var d = (inside ? -1 : 1) * Math.sqrt(best);
      var v = Math.round(Math.min(1, Math.max(0, d / 2 + 0.5)) * 65535);
      var o = (y * W + x) * 4;
      data[o] = v >> 8;
      data[o + 1] = v & 255;
      data[o + 3] = 255;
    }
  }

  var VERT = "attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}";
  var FRAG = [
    "precision highp float;",
    "uniform sampler2D map;uniform vec2 res;uniform float time,scroll;uniform vec2 look;",
    "float sd2(vec2 p){",
    "  vec2 q=clamp(p,vec2(-1.29,-1.04),vec2(1.29,1.04));",
    "  vec2 t=texture2D(map,(q+vec2(1.3,1.05))/vec2(2.6,2.1)).rg;",
    "  return (t.r*255.*256.+t.g*255.)/65535.*2.-1.+length(p-q);}",
    "float sdf(vec3 p){",
    "  vec2 w=vec2(sd2(p.xy)+.018,abs(p.z)-.16);",
    "  return min(max(w.x,w.y),0.)+length(max(w,0.))-.018;}",
    "mat3 rot(float y,float x){float a=cos(y),b=sin(y),c=cos(x),d=sin(x);",
    "  return mat3(a,0.,-b, 0.,1.,0., b,0.,a)*mat3(1.,0.,0., 0.,c,d, 0.,-d,c);}",
    // A dark studio: two soft boxes and a floor glow, seen only in reflections.
    "vec3 studio(vec3 r){",
    "  vec3 c=vec3(.012,.014,.02);",
    "  c+=vec3(.75,.84,1.)*smoothstep(.55,.95,dot(r,normalize(vec3(-.7,.6,.45))))*1.5;",
    "  c+=vec3(1.,.46,.2)*smoothstep(.6,.98,dot(r,normalize(vec3(.95,-.15,.1))))*1.7;",
    "  c+=vec3(.9)*exp(-pow((r.y-.28)*9.,2.))*.55;",
    "  c+=vec3(.3,.36,.5)*exp(-pow((r.x+.25)*7.,2.))*.5;",
    "  return c;}",
    "void main(){",
    "  float shot=scroll*4.;",
    "  float boxes=smoothstep(1.7,2.,shot)*(1.-smoothstep(2.9,3.15,shot));",
    "  float wire=smoothstep(.75,1.05,shot)*(1.-smoothstep(2.9,3.15,shot));",
    "  float cell=mix(1.,max(7.,res.y/58.),boxes);",
    "  vec2 frag=boxes>.001?(floor(gl_FragCoord.xy/cell)+.5)*cell:gl_FragCoord.xy;",
    "  vec2 uv=(frag-.5*res)/res.y;",
    "  float wide=step(1.,res.x/res.y);",
    "  uv-=mix(vec2(0.,.17),vec2(.36,0.),wide);",
    "  float zoom=mix(min(1.,res.x/res.y*1.35),min(.92,res.x/res.y*.55),wide);",
    "  float turn=-.42+sin(time*.28)*.2+look.x*.35+sin(scroll*3.14159)*.75;",
    "  float tip=.08+sin(time*.21)*.04-look.y*.2;",
    "  mat3 m=rot(turn,tip);",
    "  vec3 ro=m*vec3(0.,0.,4.6),rd=m*normalize(vec3(uv/zoom,-1.55));",
    "  vec3 col=vec3(0.);",
    "  col+=vec3(.05,.075,.13)*exp(-dot(uv,uv)*4.);",
    "  float mid=-dot(ro,rd),off=dot(ro,ro)-mid*mid;",
    "  float t=max(0.,mid-1.7),near=1e3;bool hit=false;",
    "  if(off<2.9)for(int i=0;i<80;i++){vec3 p=ro+rd*t;float d=sdf(p);near=min(near,d);",
    "    if(d<.0012){hit=true;break;}t+=d*.85;if(t>mid+1.7)break;}",
    "  col+=vec3(.35,.5,.85)*exp(-max(near,0.)*22.)*.22;",
    "  if(hit){",
    "    vec3 p=ro+rd*t;vec2 e=vec2(.006,0.);",
    "    vec3 n=normalize(vec3(sdf(p+e.xyy)-sdf(p-e.xyy),sdf(p+e.yxy)-sdf(p-e.yxy),sdf(p+e.yyx)-sdf(p-e.yyx)));",
    "    vec3 r=reflect(rd,n);",
    // reflections are taken in view space so the lights stay put as the mark turns
    "    vec3 rv=r*m,nv=n*m;",
    "    float fres=pow(1.-max(dot(-rd,n),0.),4.);",
    "    float sweep=exp(-pow((p.x+p.y*.4-sin(time*.35)*2.2)*3.,2.));",
    "    vec3 metal=studio(rv)*.95+vec3(.055,.06,.075)*(.6+nv.y*.5)+fres*vec3(.5,.65,1.)+sweep*.16;",
    "    metal+=(p.y+.8)*.045;",
    "    float iso=1.-smoothstep(.0,.007,abs(fract(sd2(p.xy)*13.-time*.25)-.5)/13.);",
    "    float edge=1.-smoothstep(.006,.016,min(abs(sd2(p.xy)),abs(abs(p.z)-.16)+step(.02,abs(sd2(p.xy)))));",
    "    vec3 lines=vec3(.55,.72,1.)*(iso*.5+edge*1.3)+vec3(.008,.012,.025);",
    "    vec3 flat_=vec3(.12)+max(dot(nv,normalize(vec3(-.4,.6,.7))),0.)*vec3(.75,.82,1.);",
    "    col=mix(metal,lines,wire);",
    "    col=mix(col,flat_,boxes);",
    "  }",
    "  if(boxes>.001){vec2 g=fract(gl_FragCoord.xy/cell);col*=1.-boxes*.7*(1.-step(.1,g.x)*step(.1,g.y));}",
    "  col=col/(1.+col*.35);",
    "  col=pow(col,vec3(.9));",
    "  col+=(fract(sin(dot(gl_FragCoord.xy,vec2(12.9898,78.233)))*43758.5453)-.5)/160.;",
    "  gl_FragColor=vec4(col,1.);}"
  ].join("\n");

  function shader(type, source) {
    var s = gl.createShader(type);
    gl.shaderSource(s, source);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) console.error(gl.getShaderInfoLog(s));
    return s;
  }
  var program = gl.createProgram();
  gl.attachShader(program, shader(gl.VERTEX_SHADER, VERT));
  gl.attachShader(program, shader(gl.FRAGMENT_SHADER, FRAG));
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return;
  gl.useProgram(program);

  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  var loc = gl.getAttribLocation(program, "p");
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);

  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, W, H, 0, gl.RGBA, gl.UNSIGNED_BYTE, data);
  [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER].forEach(function (k) {
    gl.texParameteri(gl.TEXTURE_2D, k, gl.LINEAR);
  });
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

  var U = {};
  ["res", "time", "scroll", "look"].forEach(function (name) {
    U[name] = gl.getUniformLocation(program, name);
  });

  var quality = Math.min(window.devicePixelRatio || 1, 1.25);
  var look = [0, 0], aim = [0, 0], shown = progress(), visible = true, queued = false;
  var last = 0, slow = 0;

  function frame(now) {
    queued = false;
    var q = Math.min(quality, Math.sqrt(1600000 / (canvas.clientWidth * canvas.clientHeight || 1)));
    var w = Math.round(canvas.clientWidth * q), h = Math.round(canvas.clientHeight * q);
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
      gl.viewport(0, 0, w, h);
    }
    // Lower the resolution once frames are consistently late.
    if (last && now - last > 34 && now - last < 1000) slow++;
    else slow = Math.max(0, slow - 1);
    if (slow > 8 && quality > 0.55) {
      quality *= 0.8;
      slow = 0;
    }
    // Ease toward the scroll position at the same speed whatever the frame rate.
    var ease = last ? 1 - Math.exp(-(now - last) / 140) : 1;
    last = now;

    shown = reduce ? progress() : shown + (progress() - shown) * ease;
    look[0] += (aim[0] - look[0]) * 0.05;
    look[1] += (aim[1] - look[1]) * 0.05;
    gl.uniform2f(U.res, w, h);
    gl.uniform1f(U.time, reduce ? 0 : now / 1000);
    gl.uniform1f(U.scroll, shown);
    gl.uniform2f(U.look, look[0], look[1]);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    film.classList.add("has-scene");
    if (!reduce) request();
  }
  function request() {
    if (!queued && visible) {
      queued = true;
      window.requestAnimationFrame(frame);
    }
  }

  window.addEventListener("pointermove", function (event) {
    if (reduce) return;
    aim = [event.clientX / window.innerWidth - 0.5, event.clientY / window.innerHeight - 0.5];
  });
  window.addEventListener("scroll", request, { passive: true });
  window.addEventListener("resize", request);
  new IntersectionObserver(function (entries) {
    visible = entries[0].isIntersecting;
    last = 0;
    request();
  }).observe(film);
  request();
})();
