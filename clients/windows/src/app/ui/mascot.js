/* ==========================================================================
   WINGSUIT FLOATING BUBBLE MASCOT ENGINE v2.1 (60 FPS GPU-Composited Edition)
   Architecture:
     - Static pre-cached SVG core sphere/visor/eyes/badges (zero per-frame SVG repaint!)
     - Dual DPR-scaled <canvas> layers (back + front) for 3D depth-sorted comet,
       holographic cubes, listening sound waves, permission radar ring & confetti burst.
     - Pure GPU CSS transform (translate3d / rotate / scale) on the character rig,
       floor reflection pool, speaking mouth & equalizer bars.
     - Visibility-aware rAF & timer pausing (document.hidden + setActive()).
   Standalone glossy iridescent bubble — NO feet, NO hands, NO body, NO laptop.
   ========================================================================== */
(() => {
  const STATES = [
    { id: "idle", label: "Idle", sub: "Ready & watching", eyes: "pill", mouth: "smile", accent: "#2de8ff", orbitSpeed: 0.72, floatAmp: 7.5, floatFreq: 1.55, cubeCount: 2, cubeAlpha: 0.36 },
    { id: "listening", label: "Listening", sub: "Hearing you...", eyes: "arc", mouth: "none", accent: "#2de8ff", orbitSpeed: 1.15, floatAmp: 6.5, floatFreq: 2.35, cubeCount: 2, cubeAlpha: 0.28 },
    { id: "thinking", label: "Thinking", sub: "Planning next step...", eyes: "slit", mouth: "none", accent: "#a78bfa", orbitSpeed: 2.05, floatAmp: 6.0, floatFreq: 1.9, cubeCount: 5, cubeAlpha: 0.94 },
    { id: "speaking", label: "Speaking", sub: "Responding...", eyes: "arc", mouth: "speak", accent: "#38bdf8", orbitSpeed: 1.35, floatAmp: 5.5, floatFreq: 2.8, cubeCount: 3, cubeAlpha: 0.48 },
    { id: "executing", label: "Executing", sub: "Working on task...", eyes: "focus", mouth: "none", accent: "#e879f9", orbitSpeed: 3.15, floatAmp: 8.5, floatFreq: 3.7, cubeCount: 6, cubeAlpha: 0.98 },
    { id: "success", label: "Success", sub: "Task completed!", eyes: "arc", mouth: "smile", accent: "#2dd4bf", orbitSpeed: 2.1, floatAmp: 9.0, floatFreq: 3.6, cubeCount: 4, cubeAlpha: 0.88 },
    { id: "error", label: "Error", sub: "Needs attention", eyes: "sad", mouth: "frown", accent: "#fb7185", orbitSpeed: 0.42, floatAmp: 3.2, floatFreq: 1.4, cubeCount: 0, cubeAlpha: 0 },
    { id: "permission", label: "Permission", sub: "Confirm action", eyes: "pill", mouth: "none", accent: "#3b82ff", orbitSpeed: 1.05, floatAmp: 5.2, floatFreq: 2.0, cubeCount: 2, cubeAlpha: 0.48 },
    { id: "happy", label: "Happy", sub: "Glad to help!", eyes: "arc", mouth: "smile", accent: "#2de8ff", orbitSpeed: 1.9, floatAmp: 8.5, floatFreq: 3.4, cubeCount: 3, cubeAlpha: 0.68 },
    { id: "excited", label: "Excited", sub: "All set!", eyes: "star", mouth: "smile", accent: "#f0abfc", orbitSpeed: 2.85, floatAmp: 10.5, floatFreq: 4.1, cubeCount: 5, cubeAlpha: 0.92 },
    { id: "minimized", label: "Minimized", sub: "Standing by", eyes: "pill", mouth: "none", accent: "#38bdf8", orbitSpeed: 0.55, floatAmp: 4.0, floatFreq: 1.2, cubeCount: 0, cubeAlpha: 0 },
    { id: "returning", label: "Idle", sub: "Returning to idle", eyes: "pill", mouth: "smile", accent: "#2de8ff", orbitSpeed: 0.85, floatAmp: 6.5, floatFreq: 1.6, cubeCount: 2, cubeAlpha: 0.36 },
  ];

  const TRANSITION_IMPULSES = {
    idle:       { vy: 18,   vsx: 0.0,  vsy: 0.0,  vtilt: 0.0 },
    listening:  { vy: -85,  vsx: -0.9, vsy: 1.0,  vtilt: -12 },
    thinking:   { vy: -45,  vsx: 0.5,  vsy: -0.5, vtilt: -26 },
    speaking:   { vy: -55,  vsx: 0.7,  vsy: -0.4, vtilt: 14 },
    executing:  { vy: -95,  vsx: -1.1, vsy: 1.2,  vtilt: 24 },
    success:    { vy: -210, vsx: -1.9, vsy: 2.3,  vtilt: -18 },
    error:      { vy: 55,   vsx: 1.6,  vsy: -1.4, vtilt: 0, shake: 1.0 },
    permission: { vy: -120, vsx: -0.8, vsy: 1.1,  vtilt: 0 },
    happy:      { vy: -165, vsx: -1.5, vsy: 1.8,  vtilt: 18 },
    excited:    { vy: -225, vsx: -2.0, vsy: 2.4,  vtilt: -26 },
    minimized:  { vy: 90,   vsx: 0.8,  vsy: -0.9, vtilt: 0 },
    returning:  { vy: 25,   vsx: 0.2,  vsy: -0.2, vtilt: 0 },
  };

  const STATE_MAP = Object.fromEntries(STATES.map((s) => [s.id, s]));
  const CONFETTI_COLORS = ["#2de8ff", "#2dd4bf", "#a78bfa", "#f0abfc", "#7df5ff", "#fde047"];
  const CUBE_PALETTES = [
    ["rgba(45,232,255,0.42)", "#a5f3fc", "rgba(45,232,255,0.22)"],
    ["rgba(139,92,246,0.46)", "#e9d5ff", "rgba(139,92,246,0.24)"],
    ["rgba(232,121,249,0.44)", "#fae8ff", "rgba(232,121,249,0.22)"],
    ["rgba(56,189,248,0.44)", "#bae6fd", "rgba(56,189,248,0.22)"],
    ["rgba(45,212,191,0.42)", "#99f6e4", "rgba(45,212,191,0.22)"],
    ["rgba(99,102,241,0.44)", "#c7d2fe", "rgba(99,102,241,0.22)"],
  ];
  const ORBIT_TILT_RAD = (-12 * Math.PI) / 180;
  const COS_T = Math.cos(ORBIT_TILT_RAD);
  const SIN_T = Math.sin(ORBIT_TILT_RAD);
  const VW = 240, VH = 232;

  let instanceCounter = 0;

  function buildMarkup(uid) {
    return `
      <div class="wb-floor-div" aria-hidden="true"></div>
      <div class="wb-aura-div wb-aura-main" aria-hidden="true"></div>
      <div class="wb-aura-div wb-aura-think" aria-hidden="true"></div>
      <div class="wb-aura-div wb-aura-err" aria-hidden="true"></div>
      <div class="wb-aura-div wb-aura-ok" aria-hidden="true"></div>

      <div class="wb-gpu-rig">
        <canvas class="wb-fx-canvas wb-fx-back" aria-hidden="true"></canvas>

        <!-- Static cached iridescent bubble sphere, visor, eyes & badges -->
        <svg class="wb-core-svg" viewBox="0 0 240 232" role="img" aria-label="Wingsuit AI bubble companion" xmlns="http://www.w3.org/2000/svg">
          <defs>
            <radialGradient id="${uid}-shell" cx="34%" cy="26%" r="76%" fx="28%" fy="20%">
              <stop offset="0%" stop-color="#fae8ff" stop-opacity="0.95"/>
              <stop offset="18%" stop-color="#c084fc" stop-opacity="0.90"/>
              <stop offset="42%" stop-color="#4f86ff" stop-opacity="0.92"/>
              <stop offset="72%" stop-color="#19c8ff" stop-opacity="0.95"/>
              <stop offset="92%" stop-color="#0284c7" stop-opacity="0.98"/>
              <stop offset="100%" stop-color="#7df5ff" stop-opacity="1"/>
            </radialGradient>
            <radialGradient id="${uid}-irid-left" cx="18%" cy="42%" r="54%">
              <stop offset="0%" stop-color="#f472b6" stop-opacity="0.68"/>
              <stop offset="48%" stop-color="#a855f7" stop-opacity="0.30"/>
              <stop offset="100%" stop-color="#3b82ff" stop-opacity="0"/>
            </radialGradient>
            <radialGradient id="${uid}-irid-right" cx="84%" cy="74%" r="50%">
              <stop offset="0%" stop-color="#7df5ff" stop-opacity="0.82"/>
              <stop offset="48%" stop-color="#22d3ee" stop-opacity="0.30"/>
              <stop offset="100%" stop-color="#2563eb" stop-opacity="0"/>
            </radialGradient>
            <radialGradient id="${uid}-visor" cx="50%" cy="32%" r="72%">
              <stop offset="0%" stop-color="#162863"/>
              <stop offset="56%" stop-color="#070e29"/>
              <stop offset="100%" stop-color="#030716"/>
            </radialGradient>
            <linearGradient id="${uid}-visor-rim" x1="0%" y1="0%" x2="100%" y2="100%">
              <stop offset="0%" stop-color="#e879f9" stop-opacity="0.66"/>
              <stop offset="50%" stop-color="#60a5fa" stop-opacity="0.34"/>
              <stop offset="100%" stop-color="#2de8ff" stop-opacity="0.90"/>
            </linearGradient>
            <linearGradient id="${uid}-spec" x1="0%" y1="0%" x2="100%" y2="100%">
              <stop offset="0%" stop-color="#ffffff" stop-opacity="0.95"/>
              <stop offset="100%" stop-color="#e0f2fe" stop-opacity="0.06"/>
            </linearGradient>
            <linearGradient id="${uid}-orbit" x1="0%" y1="50%" x2="100%" y2="50%">
              <stop offset="0%" stop-color="#2de8ff" stop-opacity="0.16"/>
              <stop offset="28%" stop-color="#38f3ff" stop-opacity="0.96"/>
              <stop offset="65%" stop-color="#60a5fa" stop-opacity="0.94"/>
              <stop offset="86%" stop-color="#e879f9" stop-opacity="0.88"/>
              <stop offset="100%" stop-color="#2de8ff" stop-opacity="0.16"/>
            </linearGradient>
            <clipPath id="${uid}-clip-front"><rect x="-16" y="114" width="272" height="128"/></clipPath>
            <clipPath id="${uid}-clip-back"><rect x="-16" y="-12" width="272" height="126"/></clipPath>
          </defs>

          <!-- BACK half of tilted orbital ellipse -->
          <g clip-path="url(#${uid}-clip-back)">
            <g transform="rotate(-12 120 116)">
              <ellipse cx="120" cy="116" rx="95" ry="26" fill="none" stroke="url(#${uid}-orbit)" stroke-width="1.8" opacity="0.54"/>
            </g>
          </g>

          <!-- Standalone Iridescent Bubble Sphere -->
          <circle cx="120" cy="112" r="64" fill="url(#${uid}-shell)"/>
          <circle cx="120" cy="112" r="64" fill="url(#${uid}-irid-left)"/>
          <circle cx="120" cy="112" r="64" fill="url(#${uid}-irid-right)"/>
          <circle class="wb-orb-rim" cx="120" cy="112" r="63.2" fill="none" stroke="rgba(205,244,255,0.84)" stroke-width="1.7"/>

          <!-- Specular Glass Highlights -->
          <path d="M74 88 A52 52 0 0 1 116 56" fill="none" stroke="url(#${uid}-spec)" stroke-width="7.8" stroke-linecap="round" opacity="0.66"/>
          <ellipse cx="83" cy="75" rx="7.6" ry="4.3" transform="rotate(-38 83 75)" fill="#ffffff" opacity="0.86"/>
          <path d="M96 164 A54 54 0 0 0 156 154" fill="none" stroke="#9ef8ff" stroke-width="3.2" stroke-linecap="round" opacity="0.42"/>

          <!-- Glossy Deep Midnight-Navy Visor -->
          <rect x="74" y="76" width="92" height="72" rx="34" fill="url(#${uid}-visor)" stroke="url(#${uid}-visor-rim)" stroke-width="1.9"/>
          <path d="M90 88 A48 22 0 0 1 150 88" fill="none" stroke="rgba(160,224,255,0.22)" stroke-width="2.2" stroke-linecap="round"/>

          <!-- FRONT half of tilted orbital ellipse -->
          <g clip-path="url(#${uid}-clip-front)">
            <g transform="rotate(-12 120 116)">
              <ellipse cx="120" cy="116" rx="95" ry="26" fill="none" stroke="url(#${uid}-orbit)" stroke-width="2.4" opacity="0.88"/>
            </g>
          </g>

          <!-- Static state badges (pure CSS opacity/transform transitions, zero filter cost!) -->
          <g class="wb-badge wb-badge-success">
            <circle cx="194" cy="146" r="23" fill="#2dd4bf" opacity="0.22"/>
            <circle cx="194" cy="146" r="19" fill="rgba(7,34,42,0.95)" stroke="#2dd4bf" stroke-width="3"/>
            <path d="M185.5 146.5 L191.5 152.5 L203 139.5" fill="none" stroke="#5eead4" stroke-width="3.6" stroke-linecap="round" stroke-linejoin="round"/>
          </g>
          <g class="wb-badge wb-badge-error">
            <circle cx="198" cy="146" r="22" fill="#fb7185" opacity="0.16"/>
            <path d="M198 124 L217 157 Q218.5 159.5 215.5 159.5 H180.5 Q177.5 159.5 179 157 Z"
              fill="rgba(54,10,24,0.95)" stroke="#fb7185" stroke-width="2.9" stroke-linejoin="round"/>
            <line x1="198" y1="135" x2="198" y2="147" stroke="#ffe4e6" stroke-width="3.2" stroke-linecap="round"/>
            <circle cx="198" cy="153" r="1.9" fill="#ffe4e6"/>
          </g>
          <g class="wb-badge wb-badge-permission">
            <circle cx="196" cy="144" r="24" fill="#38bdf8" opacity="0.20"/>
            <path d="M196 122 L214 129 V143 C214 154.5 206 162.5 196 166.5 C186 162.5 178 154.5 178 143 V129 Z"
              fill="rgba(8,28,72,0.95)" stroke="#38bdf8" stroke-width="2.8" stroke-linejoin="round"/>
            <path d="M188.5 144 L193.8 149.2 L204 138.2" fill="none" stroke="#7df5ff" stroke-width="3.1" stroke-linecap="round" stroke-linejoin="round"/>
          </g>
          <g class="wb-badge wb-badge-happy" stroke="#7df5ff" stroke-width="3.5" stroke-linecap="round">
            <line x1="48" y1="68" x2="34" y2="54"/>
            <line x1="60" y1="54" x2="53" y2="38"/>
            <line x1="40" y1="84" x2="23" y2="79"/>
          </g>
          <g class="wb-badge wb-badge-excited" fill="#e0f9ff">
            <path d="M52 46 L56 56 L66 58 L56 62 L52 72 L48 62 L38 58 L48 56 Z"/>
            <path d="M194 40 L197 48 L205 50 L197 53 L194 61 L191 53 L183 50 L191 48 Z" fill="#f0abfc"/>
          </g>
          <g class="wb-badge wb-badge-min" stroke="#7df5ff" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round" fill="none">
            <path d="M111 190 L120 198 L129 190"/>
          </g>
        </svg>

        <!-- GPU-Composited Expressive Face Layer (pure CSS transform gaze/blink/mouth!) -->
        <div class="wb-face-overlay" aria-hidden="true">
          <div class="wb-face-gaze">
            <div class="wb-face-blink">
              <svg viewBox="0 0 240 232">
                <g class="wb-eyes-layer wb-eyes-pill active">
                  <rect x="94.5" y="96.5" width="17.5" height="29.5" rx="8.75" fill="#2de8ff" opacity="0.28"/>
                  <rect x="128" y="96.5" width="17.5" height="29.5" rx="8.75" fill="#2de8ff" opacity="0.28"/>
                  <rect x="97" y="99" width="12.5" height="24.5" rx="6.25" fill="#e8fdff"/>
                  <rect x="130.5" y="99" width="12.5" height="24.5" rx="6.25" fill="#e8fdff"/>
                </g>
                <g class="wb-eyes-layer wb-eyes-arc">
                  <path d="M92 112 Q103 97 114 112" fill="none" stroke="#2de8ff" stroke-width="10.5" stroke-linecap="round" opacity="0.30"/>
                  <path d="M126 112 Q137 97 148 112" fill="none" stroke="#2de8ff" stroke-width="10.5" stroke-linecap="round" opacity="0.30"/>
                  <path d="M92 112 Q103 97 114 112" fill="none" stroke="#e8fdff" stroke-width="5.6" stroke-linecap="round"/>
                  <path d="M126 112 Q137 97 148 112" fill="none" stroke="#e8fdff" stroke-width="5.6" stroke-linecap="round"/>
                </g>
                <g class="wb-eyes-layer wb-eyes-slit">
                  <line x1="94" y1="111" x2="112" y2="113" stroke="#2de8ff" stroke-width="9.5" stroke-linecap="round" opacity="0.30"/>
                  <line x1="128" y1="113" x2="146" y2="109" stroke="#2de8ff" stroke-width="9.5" stroke-linecap="round" opacity="0.30"/>
                  <line x1="94" y1="111" x2="112" y2="113" stroke="#e8fdff" stroke-width="5.0" stroke-linecap="round"/>
                  <line x1="128" y1="113" x2="146" y2="109" stroke="#e8fdff" stroke-width="5.0" stroke-linecap="round"/>
                </g>
                <g class="wb-eyes-layer wb-eyes-squint">
                  <path d="M96 104 L110 111 L96 118" fill="none" stroke="#2de8ff" stroke-width="9.0" stroke-linecap="round" stroke-linejoin="round" opacity="0.30"/>
                  <path d="M144 104 L130 111 L144 118" fill="none" stroke="#2de8ff" stroke-width="9.0" stroke-linecap="round" stroke-linejoin="round" opacity="0.30"/>
                  <path d="M96 104 L110 111 L96 118" fill="none" stroke="#e8fdff" stroke-width="4.6" stroke-linecap="round" stroke-linejoin="round"/>
                  <path d="M144 104 L130 111 L144 118" fill="none" stroke="#e8fdff" stroke-width="4.6" stroke-linecap="round" stroke-linejoin="round"/>
                </g>
                <g class="wb-eyes-layer wb-eyes-focus">
                  <rect x="94.5" y="97.5" width="17.5" height="26" rx="8.5" transform="rotate(8 103 110)" fill="#2de8ff" opacity="0.32"/>
                  <rect x="128" y="97.5" width="17.5" height="26" rx="8.5" transform="rotate(-8 137 110)" fill="#2de8ff" opacity="0.32"/>
                  <rect x="97" y="100" width="12.5" height="21" rx="6" transform="rotate(8 103 110)" fill="#e8fdff"/>
                  <rect x="130.5" y="100" width="12.5" height="21" rx="6" transform="rotate(-8 137 110)" fill="#e8fdff"/>
                </g>
                <g class="wb-eyes-layer wb-eyes-sad">
                  <line x1="93" y1="116" x2="112" y2="106" stroke="#fb7185" stroke-width="9.5" stroke-linecap="round" opacity="0.32"/>
                  <line x1="128" y1="106" x2="147" y2="116" stroke="#fb7185" stroke-width="9.5" stroke-linecap="round" opacity="0.32"/>
                  <line x1="93" y1="116" x2="112" y2="106" stroke="#ffe4ea" stroke-width="5.2" stroke-linecap="round"/>
                  <line x1="128" y1="106" x2="147" y2="116" stroke="#ffe4ea" stroke-width="5.2" stroke-linecap="round"/>
                </g>
                <g class="wb-eyes-layer wb-eyes-star">
                  <circle cx="103" cy="109" r="13" fill="#2de8ff" opacity="0.26"/>
                  <circle cx="137" cy="109" r="13" fill="#2de8ff" opacity="0.26"/>
                  <path d="M103 97 L106.2 104.8 L114.6 105.6 L108.2 111.1 L110.1 119.3 L103 114.8 L95.9 119.3 L97.8 111.1 L91.4 105.6 L99.8 104.8 Z" fill="#e8fdff"/>
                  <path d="M137 97 L140.2 104.8 L148.6 105.6 L142.2 111.1 L144.1 119.3 L137 114.8 L129.9 119.3 L131.8 111.1 L125.4 105.6 L133.8 104.8 Z" fill="#e8fdff"/>
                </g>
              </svg>
            </div>
            <div class="wb-mouth-smile-el"></div>
            <div class="wb-mouth-speak-el"><i></i></div>
            <div class="wb-mouth-frown-el"></div>
          </div>
        </div>

        <canvas class="wb-fx-canvas wb-fx-front" aria-hidden="true"></canvas>
      </div>
    `;
  }

  function injectStylesOnce() {
    if (document.getElementById("wb-v21-styles")) return;
    const style = document.createElement("style");
    style.id = "wb-v21-styles";
    style.textContent = `
      .wb-mascot {
        position: relative;
        width: var(--wb-size, 220px);
        height: var(--wb-size, 220px);
        display: inline-block;
        contain: layout style;
      }
      .wb-mascot {
        background: transparent;
        border: none;
        box-shadow: none;
        pointer-events: none;
        user-select: none;
      }
      .wb-gpu-rig {
        position: absolute;
        inset: 0;
        transform-origin: 50% 48%;
        will-change: transform;
      }
      .wb-core-svg, .wb-fx-canvas, .wb-face-overlay {
        position: absolute;
        inset: 0;
        width: 100%;
        height: 100%;
        pointer-events: none;
        display: block;
      }
      .wb-core-svg { overflow: visible; }
      .wb-fx-back { z-index: 1; }
      .wb-core-svg { z-index: 2; }
      .wb-face-overlay { z-index: 3; }
      .wb-fx-front { z-index: 4; }

      /* Pure GPU radial aura divs (feathered cleanly to 0 before edge — ZERO hard circular rim!) */
      .wb-aura-div {
        position: absolute;
        left: 50%;
        top: 48%;
        width: 100%;
        height: 100%;
        transform: translate(-50%, -50%);
        pointer-events: none;
        transition: opacity 320ms ease;
        z-index: 0;
      }
      .wb-aura-main { background: radial-gradient(circle closest-side, rgba(45,232,255,0.40) 0%, rgba(59,130,255,0.18) 38%, rgba(139,92,246,0.06) 64%, rgba(5,11,31,0) 94%); opacity: 1; }
      .wb-aura-think { background: radial-gradient(circle closest-side, rgba(167,139,250,0.44) 0%, rgba(59,130,255,0.18) 42%, rgba(5,11,31,0) 92%); opacity: 0; }
      .wb-aura-err { background: radial-gradient(circle closest-side, rgba(251,113,133,0.44) 0%, rgba(225,29,72,0.14) 44%, rgba(5,11,31,0) 92%); opacity: 0; }
      .wb-aura-ok { background: radial-gradient(circle closest-side, rgba(45,212,191,0.48) 0%, rgba(45,232,255,0.18) 44%, rgba(5,11,31,0) 92%); opacity: 0; }

      .wb-floor-div {
        position: absolute;
        left: 50%;
        bottom: 6%;
        width: 64%;
        height: 11%;
        transform: translateX(-50%);
        border-radius: 50%;
        background: radial-gradient(ellipse, rgba(109,247,255,0.88) 0%, rgba(37,99,235,0.44) 40%, rgba(29,78,216,0.12) 72%, transparent 100%);
        pointer-events: none;
        will-change: transform, opacity;
        z-index: 0;
      }

      /* GPU Face Gaze / Blink / Mouth */
      .wb-face-gaze { position: absolute; inset: 0; will-change: transform; }
      .wb-face-blink {
        position: absolute;
        inset: 0;
        transform-origin: 50% 48%;
        transition: transform 80ms ease-out;
      }
      .wb-face-blink.blinking { transform: scaleY(0.10); }
      .wb-face-blink svg { width: 100%; height: 100%; display: block; overflow: visible; }

      .wb-mouth-smile-el {
        position: absolute;
        left: 50%;
        top: 56%;
        width: 7.2%;
        height: 3.4%;
        border-bottom: 3px solid #9ff8ff;
        border-radius: 0 0 99px 99px;
        transform: translate(-50%, -50%);
        box-shadow: 0 3px 8px -2px rgba(45,232,255,0.65);
        transition: opacity 180ms ease;
      }
      .wb-mouth-frown-el {
        position: absolute;
        left: 50%;
        top: 57.5%;
        width: 7.0%;
        height: 3.0%;
        border-top: 2.8px solid #fecdd3;
        border-radius: 99px 99px 0 0;
        transform: translate(-50%, -50%);
        opacity: 0;
        transition: opacity 180ms ease;
      }
      .wb-mouth-speak-el {
        position: absolute;
        left: 50%;
        top: 56.5%;
        width: 6.2%;
        height: 4.8%;
        border-radius: 50%;
        background: #06122c;
        border: 2.2px solid #c8fcff;
        box-shadow: 0 0 10px rgba(45,232,255,0.65);
        transform: translate(-50%, -50%) scale(1, 0.55);
        opacity: 0;
        overflow: hidden;
        will-change: transform, opacity;
        transition: opacity 110ms ease;
      }
      .wb-mouth-speak-el i {
        position: absolute;
        left: 20%; right: 20%; bottom: 6%; height: 42%;
        border-radius: 50%;
        background: rgba(56,189,248,0.72);
        display: block;
      }

      /* Self-contained badge & eye-layer rules (work standalone without design-system.css) */
      .wb-badge {
        opacity: 0;
        transform: scale(0.72) translateX(-6px);
        transform-box: fill-box;
        transform-origin: center;
        transition: opacity 240ms cubic-bezier(0.22, 1, 0.36, 1), transform 300ms cubic-bezier(0.34, 1.56, 0.64, 1);
      }
      .wb-mascot[data-state="speaking"] .wb-badge-speaking,
      .wb-mascot[data-state="success"] .wb-badge-success,
      .wb-mascot[data-state="error"] .wb-badge-error,
      .wb-mascot[data-state="permission"] .wb-badge-permission,
      .wb-mascot[data-state="happy"] .wb-badge-happy,
      .wb-mascot[data-state="excited"] .wb-badge-excited,
      .wb-mascot[data-state="minimized"] .wb-badge-min {
        opacity: 1;
        transform: scale(1) translateX(0);
      }
      .wb-eyes-layer {
        opacity: 0;
        transform: scale(0.86);
        transform-box: fill-box;
        transform-origin: center;
        transition: opacity 160ms ease, transform 200ms ease;
      }
      .wb-eyes-layer.active {
        opacity: 1;
        transform: scale(1);
      }
    `;
    document.head.appendChild(style);
  }

  function create(container, opts = {}) {
    injectStylesOnce();
    const uid = `wbm${++instanceCounter}`;
    const root = document.createElement("div");
    root.className = "wb-mascot";
    root.dataset.state = opts.initialState || "idle";
    root.style.setProperty("--wb-size", `${opts.size || 220}px`);
    root.innerHTML = buildMarkup(uid);
    container.innerHTML = "";
    container.appendChild(root);

    const rigEl = root.querySelector(".wb-gpu-rig");
    const floorEl = root.querySelector(".wb-floor-div");
    const auraMain = root.querySelector(".wb-aura-main");
    const auraThink = root.querySelector(".wb-aura-think");
    const auraErr = root.querySelector(".wb-aura-err");
    const auraOk = root.querySelector(".wb-aura-ok");
    const orbRim = root.querySelector(".wb-orb-rim");
    const cBack = root.querySelector(".wb-fx-back");
    const cFront = root.querySelector(".wb-fx-front");
    const ctxB = cBack.getContext("2d", { alpha: true });
    const ctxF = cFront.getContext("2d", { alpha: true });
    const gazeEl = root.querySelector(".wb-face-gaze");
    const blinkEl = root.querySelector(".wb-face-blink");
    const mouthSmile = root.querySelector(".wb-mouth-smile-el");
    const mouthSpeak = root.querySelector(".wb-mouth-speak-el");
    const mouthFrown = root.querySelector(".wb-mouth-frown-el");
    const eyeLayers = {
      pill: root.querySelector(".wb-eyes-pill"),
      arc: root.querySelector(".wb-eyes-arc"),
      slit: root.querySelector(".wb-eyes-slit"),
      squint: root.querySelector(".wb-eyes-squint"),
      focus: root.querySelector(".wb-eyes-focus"),
      sad: root.querySelector(".wb-eyes-sad"),
      star: root.querySelector(".wb-eyes-star"),
    };

    const cubes = Array.from({ length: 6 }, (_, i) => ({
      angle: (i / 6) * Math.PI * 2,
      yOff: (i % 2 === 0 ? -1 : 1) * (12 + (i % 3) * 9),
      size: 9.2 + (i % 3) * 1.4,
      pal: CUBE_PALETTES[i],
    }));

    const burstParticles = [];
    let currentState = STATE_MAP[opts.initialState] ? opts.initialState : "idle";
    let reducedMotion = !!opts.reducedMotion;
    let micLevel = 0;
    let ttsLevel = 0;
    let syntheticCadence = false;
    let orbitAngle = 0.6;
    let lastTs = performance.now();
    let startTs = lastTs;
    let animRaf = null;
    let blinkTimer = null;
    let idleGlanceTimer = null;
    let squintTimer = null;
    let gazeTimer = null;
    let destroyed = false;
    let pointerOffset = { x: 0, y: 0, active: false };
    let idleGlance = { x: 0, y: 0 };
    let transitionCount = 0;
    let instanceActive = opts.active !== false;
    let paused = false;
    let canvasScale = 1;
    let cachedSz = Number(opts.size) || 220;
    const cometSprites = {};

    function getCometSprite(color) {
      if (cometSprites[color]) return cometSprites[color];
      const sc = document.createElement("canvas");
      sc.width = 48; sc.height = 48;
      const g = sc.getContext("2d");
      const gr = g.createRadialGradient(24, 24, 0, 24, 24, 24);
      gr.addColorStop(0, "#ffffff");
      gr.addColorStop(0.32, color);
      gr.addColorStop(1, "rgba(45,232,255,0)");
      g.fillStyle = gr;
      g.beginPath(); g.arc(24, 24, 24, 0, Math.PI * 2); g.fill();
      cometSprites[color] = sc;
      return sc;
    }

    const spring = { y: 0, vy: 0, sx: 1, vsx: 0, sy: 1, vsy: 0, tilt: 0, vtilt: 0, shake: 0 };

    function resizeCanvases(explicitSz) {
      if (explicitSz) cachedSz = explicitSz;
      const sz = Math.max(80, cachedSz);
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      const pxW = Math.round(sz * dpr);
      const pxH = Math.round((sz * VH / VW) * dpr);
      if (cBack.width !== pxW || cBack.height !== pxH) {
        cBack.width = pxW; cBack.height = pxH;
        cFront.width = pxW; cFront.height = pxH;
      }
      canvasScale = pxW / VW;
    }
    // Pre-size once cleanly (no per-frame getBoundingClientRect forced reflow!)
    resizeCanvases(Number(opts.size) || 220);

    function spawnCelebrationBurst() {
      if (reducedMotion) return;
      burstParticles.length = 0;
      for (let i = 0; i < 12; i++) {
        const ang = (i / 12) * Math.PI * 2 + (Math.random() - 0.5) * 0.25;
        const speed = 78 + Math.random() * 56;
        burstParticles.push({
          x: 120 + Math.cos(ang) * 54,
          y: 112 + Math.sin(ang) * 44,
          vx: Math.cos(ang) * speed,
          vy: Math.sin(ang) * speed - 36,
          life: 1.0,
          rot: Math.random() * Math.PI,
          color: CONFETTI_COLORS[i % CONFETTI_COLORS.length],
          isRect: i % 2 !== 0,
        });
      }
    }

    function setEyesVisible(eyeKey) {
      for (const [k, el] of Object.entries(eyeLayers)) {
        if (el) el.classList.toggle("active", k === eyeKey);
      }
    }

    function applyStateVisuals(stateId, isTransition = true) {
      const def = STATE_MAP[stateId] || STATE_MAP.idle;
      root.dataset.state = def.id;
      setEyesVisible(def.eyes);
      if (mouthSmile) mouthSmile.style.opacity = def.mouth === "smile" ? "0.94" : "0";
      if (mouthSpeak) mouthSpeak.style.opacity = def.mouth === "speak" ? "1" : "0";
      if (mouthFrown) mouthFrown.style.opacity = def.mouth === "frown" ? "0.92" : "0";

      if (auraMain) auraMain.style.opacity = def.id === "error" ? "0" : def.id === "success" ? "0.28" : "1";
      if (auraThink) auraThink.style.opacity = def.id === "thinking" || def.id === "executing" ? "0.95" : "0";
      if (auraErr) auraErr.style.opacity = def.id === "error" ? "1" : "0";
      if (auraOk) auraOk.style.opacity = def.id === "success" ? "1" : "0";
      if (orbRim) {
        orbRim.setAttribute(
          "stroke",
          def.id === "error" ? "rgba(251,113,133,0.92)"
          : def.id === "success" ? "rgba(94,234,212,0.95)"
          : def.id === "thinking" ? "rgba(196,181,253,0.92)"
          : def.id === "executing" ? "rgba(240,171,252,0.92)"
          : def.id === "listening" ? "rgba(109,247,255,0.98)"
          : "rgba(205,244,255,0.84)"
        );
      }
      if (isTransition && !reducedMotion) {
        const imp = TRANSITION_IMPULSES[def.id] || TRANSITION_IMPULSES.idle;
        spring.vy += imp.vy;
        spring.vsx += imp.vsx;
        spring.vsy += imp.vsy;
        spring.vtilt += imp.vtilt;
        if (imp.shake) spring.shake = imp.shake;
        if (def.id === "success" || def.id === "excited") spawnCelebrationBurst();
      }
      if (def.id === "thinking") scheduleThinkingSquint();
      else clearTimeout(squintTimer);
    }

    function projectOrbit(theta, yOffset = 0) {
      const lx = Math.cos(theta) * 95;
      const ly = Math.sin(theta) * 26 + yOffset;
      return {
        x: 120 + lx * COS_T - ly * SIN_T,
        y: 116 + lx * SIN_T + ly * COS_T,
        z: Math.sin(theta),
      };
    }

    function drawRoundedRect(ctx, x, y, w, h, r) {
      ctx.beginPath();
      ctx.roundRect(x, y, w, h, r);
    }

    function drawSparkleStar(ctx, cx, cy, r, color, alpha) {
      ctx.save();
      ctx.globalAlpha = alpha;
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.moveTo(cx, cy - r);
      ctx.lineTo(cx + r * 0.28, cy - r * 0.28);
      ctx.lineTo(cx + r, cy);
      ctx.lineTo(cx + r * 0.28, cy + r * 0.28);
      ctx.lineTo(cx, cy + r);
      ctx.lineTo(cx - r * 0.28, cy + r * 0.28);
      ctx.lineTo(cx - r, cy);
      ctx.lineTo(cx - r * 0.28, cy - r * 0.28);
      ctx.closePath();
      ctx.fill();
      ctx.restore();
    }

    function drawFx(t, dt, def, speakLvl) {
      const sy = cBack.height / VH;
      ctxB.setTransform(canvasScale, 0, 0, sy, 0, 0);
      ctxF.setTransform(canvasScale, 0, 0, sy, 0, 0);
      ctxB.clearRect(0, 0, VW, VH);
      ctxF.clearRect(0, 0, VW, VH);

      // 1. Expanding Permission Radar Confirmation Ring (behind orb)
      if (def.id === "permission" && !reducedMotion) {
        const phase = (t * 0.82) % 1;
        ctxB.save();
        ctxB.strokeStyle = "#38bdf8";
        ctxB.lineWidth = 2.4;
        ctxB.globalAlpha = (1 - phase) * 0.72;
        ctxB.beginPath();
        ctxB.arc(120, 112, 64 + phase * 38, 0, Math.PI * 2);
        ctxB.stroke();
        ctxB.restore();
      }

      // 2. Ambient sparkles
      const spSpeed = def.id === "success" || def.id === "excited" ? 5.2 : 2.1;
      drawSparkleStar(ctxB, 44, 66, 7.5, "#7df5ff", 0.30 + 0.70 * Math.abs(Math.sin(t * spSpeed)));
      drawSparkleStar(ctxB, 192, 57, 6.5, "#f0abfc", 0.30 + 0.70 * Math.abs(Math.sin(t * spSpeed + 1.4)));
      ctxB.save();
      ctxB.globalAlpha = 0.28 + 0.72 * Math.abs(Math.sin(t * spSpeed + 2.6));
      ctxB.fillStyle = "#2de8ff";
      ctxB.beginPath(); ctxB.arc(182, 154, 2.5, 0, Math.PI * 2); ctxB.fill();
      ctxB.restore();

      // 3. Listening concentric sound-wave arcs (live mic RMS reactive!)
      if (def.id === "listening") {
        const amp = Math.max(0.20, Math.min(1, micLevel > 0.02 ? micLevel : 0.34 + 0.24 * Math.sin(t * 4.5)));
        const rings = [
          { r: 80, a0: 0.45 + amp * 0.55, lw: 3.1, color: "#6df7ff", halo: 0.24 },
          { r: 94, a0: 0.25 + Math.max(0, Math.sin(t * 6.5 - 0.8)) * amp * 0.80, lw: 2.4, color: "#2de8ff", halo: 0.14 },
          { r: 108, a0: 0.14 + Math.max(0, Math.sin(t * 6.5 - 1.6)) * amp * 0.65, lw: 1.8, color: "#38bdf8", halo: 0.08 },
        ];
        ctxB.lineCap = "round";
        for (const rg of rings) {
          // Soft outer glow stroke
          ctxB.save();
          ctxB.strokeStyle = "#22d3ee";
          ctxB.globalAlpha = rg.a0 * rg.halo;
          ctxB.lineWidth = rg.lw + 4.5;
          ctxB.beginPath(); ctxB.arc(120, 112, rg.r, Math.PI - 0.36, Math.PI + 0.36); ctxB.stroke();
          ctxB.beginPath(); ctxB.arc(120, 112, rg.r, -0.36, 0.36); ctxB.stroke();
          ctxB.restore();
          // Crisp bright arc
          ctxB.save();
          ctxB.strokeStyle = rg.color;
          ctxB.globalAlpha = rg.a0;
          ctxB.lineWidth = rg.lw;
          ctxB.beginPath(); ctxB.arc(120, 112, rg.r, Math.PI - 0.36, Math.PI + 0.36); ctxB.stroke();
          ctxB.beginPath(); ctxB.arc(120, 112, rg.r, -0.36, 0.36); ctxB.stroke();
          ctxB.restore();
        }
      }

      // 4. Real 3D orbital comet using pre-rendered offscreen sprite (zero per-frame gradient allocation!)
      const cometCore = def.id === "error" ? "#fb7185" : def.id === "success" ? "#5eead4" : def.id === "executing" ? "#f0abfc" : "#7df5ff";
      const cometSprite = getCometSprite(cometCore);
      const cometSpecs = [
        { off: -0.36, r: 4.5, op: 0.42 },
        { off: -0.18, r: 7.0, op: 0.68 },
        { off: 0, r: def.id === "executing" ? 12.2 : 10.5, op: 0.98 },
      ];
      for (const cs of cometSpecs) {
        const p = projectOrbit(orbitAngle + cs.off, 0);
        const overlapsVisor = p.x > 74 && p.x < 166 && p.y > 76 && p.y < 146;
        if (overlapsVisor) continue;
        const ctx = p.z < 0 ? ctxB : ctxF;
        const rad = cs.r * (0.72 + (p.z + 1) * 0.28);
        ctx.globalAlpha = cs.op * (0.48 + (p.z + 1) * 0.26);
        ctx.drawImage(cometSprite, p.x - rad, p.y - rad, rad * 2, rad * 2);
      }
      ctxB.globalAlpha = 1;
      ctxF.globalAlpha = 1;

      // 5. Real 3D beveled soft-glow holographic cubes (visor-cleared!)
      for (let i = 0; i < def.cubeCount; i++) {
        const cube = cubes[i];
        const ang = cube.angle + orbitAngle * (i % 2 === 0 ? 0.78 : -0.62);
        const yBob = cube.yOff + Math.sin(t * 2.2 + i * 1.4) * 5;
        const p = projectOrbit(ang, yBob);
        const overlapsVisor = p.x > 68 && p.x < 172 && p.y > 72 && p.y < 150;
        if (overlapsVisor) continue;
        const ctx = p.z < 0 ? ctxB : ctxF;
        const sc = 0.68 + (p.z + 1) * 0.26;
        const sz = cube.size * sc;
        const rot = t * 0.85 * (i % 2 === 0 ? 1 : -1) + i * 0.6;
        const op = def.cubeAlpha * (0.46 + (p.z + 1) * 0.28);
        ctx.save();
        ctx.translate(p.x, p.y);
        ctx.rotate(rot);
        ctx.globalAlpha = op;
        // Soft outer halo
        ctx.fillStyle = cube.pal[2];
        drawRoundedRect(ctx, -sz * 0.78, -sz * 0.78, sz * 1.56, sz * 1.56, sz * 0.42);
        ctx.fill();
        // Translucent cube body
        ctx.fillStyle = cube.pal[0];
        ctx.strokeStyle = cube.pal[1];
        ctx.lineWidth = 1.2;
        drawRoundedRect(ctx, -sz / 2, -sz / 2, sz, sz, sz * 0.26);
        ctx.fill();
        ctx.stroke();
        // Specular highlight dot
        ctx.fillStyle = "rgba(255,255,255,0.62)";
        drawRoundedRect(ctx, -sz * 0.30, -sz * 0.30, sz * 0.42, sz * 0.22, sz * 0.10);
        ctx.fill();
        ctx.restore();
      }

      // 6. Speaking 5-bar neon equalizer (live TTS RMS synchronized!)
      if (def.id === "speaking") {
        const eqGrad = ctxF.createLinearGradient(0, 84, 0, 142);
        eqGrad.addColorStop(0, "#2de8ff");
        eqGrad.addColorStop(0.55, "#60a5fa");
        eqGrad.addColorStop(1, "#d946ef");
        ctxF.save();
        ctxF.fillStyle = eqGrad;
        for (let i = 0; i < 5; i++) {
          const env = 0.52 + 0.48 * Math.sin(t * 9.6 + i * 1.12);
          const h = reducedMotion ? 22 : Math.max(10, Math.min(58, 12 + speakLvl * 46 * env));
          drawRoundedRect(ctxF, 191 + i * 8, 112 - h / 2, 4.8, h, 2.4);
          ctxF.fill();
        }
        ctxF.restore();
      }

      // 7. Celebratory burst particles (Success & Excited)
      for (let i = burstParticles.length - 1; i >= 0; i--) {
        const bp = burstParticles[i];
        bp.life -= dt * 0.95;
        if (bp.life <= 0) { burstParticles.splice(i, 1); continue; }
        bp.vy += 120 * dt;
        bp.x += bp.vx * dt;
        bp.y += bp.vy * dt;
        bp.vx *= 0.96;
        bp.rot += 2.8 * dt;
        ctxF.save();
        ctxF.globalAlpha = Math.max(0, bp.life);
        ctxF.fillStyle = bp.color;
        ctxF.translate(bp.x, bp.y);
        ctxF.rotate(bp.rot);
        if (bp.isRect) ctxF.fillRect(-3, -3, 6, 6);
        else { ctxF.beginPath(); ctxF.arc(0, 0, 3.2, 0, Math.PI * 2); ctxF.fill(); }
        ctxF.restore();
      }
    }

    function stepFrame(now) {
      if (destroyed || paused) return;
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;
      const t = (now - startTs) / 1000;
      const def = STATE_MAP[currentState] || STATE_MAP.idle;

      // Damped harmonic spring physics
      const K = 155, D = 12.5;
      spring.vy += (-K * spring.y - D * spring.vy) * dt;
      spring.y += spring.vy * dt;
      spring.vsx += (-K * (spring.sx - 1) - D * spring.vsx) * dt;
      spring.sx = Math.max(0.84, Math.min(1.18, spring.sx + spring.vsx * dt));
      spring.vsy += (-K * (spring.sy - 1) - D * spring.vsy) * dt;
      spring.sy = Math.max(0.84, Math.min(1.18, spring.sy + spring.vsy * dt));
      spring.vtilt += (-90 * spring.tilt - 10 * spring.vtilt) * dt;
      spring.tilt += spring.vtilt * dt;
      if (spring.shake > 0) spring.shake = Math.max(0, spring.shake - dt * 1.4);

      const floatY = reducedMotion ? 0 : Math.sin(t * def.floatFreq) * def.floatAmp;
      const floatX = reducedMotion ? 0 : (currentState === "executing" ? Math.sin(t * 2.4) * 5.2 : Math.sin(t * 0.72) * 1.8);
      const breathe = reducedMotion ? 1 : 1 + Math.sin(t * 1.65) * 0.018;
      const stateScale = currentState === "minimized" ? 0.76 : 1.0;
      const shakeX = reducedMotion || spring.shake <= 0 ? 0 : Math.sin(t * 38) * 6.5 * spring.shake;

      let speakLvl = ttsLevel;
      if (currentState === "speaking") {
        if (syntheticCadence && speakLvl < 0.04) {
          speakLvl = 0.20 + 0.62 * Math.abs(Math.sin(t * 8.4) * Math.cos(t * 3.3 + 0.5));
        }
        speakLvl = Math.max(0.06, Math.min(1, speakLvl));
        if (mouthSpeak) {
          const sx = reducedMotion ? 1 : 0.86 + speakLvl * 0.52;
          const sy = reducedMotion ? 0.8 : 0.45 + speakLvl * 1.35;
          mouthSpeak.style.transform = `translate(-50%, -50%) scale(${sx.toFixed(3)}, ${sy.toFixed(3)})`;
        }
        ttsLevel = Math.max(0, ttsLevel * 0.86);
      }

      const speakNod = reducedMotion || currentState !== "speaking" ? 0 : Math.sin(t * 9.2) * (speakLvl + 0.15) * 3.2;
      const listenLean = currentState === "listening" && !reducedMotion ? 1 + Math.min(0.08, micLevel * 0.12) : 1;
      const thinkTilt = currentState === "thinking" && !reducedMotion ? Math.sin(t * 1.35) * 4.5 : 0;

      const totalX = floatX + shakeX;
      const totalY = floatY + spring.y + speakNod + (currentState === "minimized" ? 10 : 0);
      const totalSX = spring.sx * breathe * stateScale * listenLean;
      const totalSY = spring.sy * breathe * stateScale * listenLean;
      const totalRot = spring.tilt + thinkTilt;

      if (rigEl) {
        rigEl.style.transform = `translate3d(${totalX.toFixed(1)}px, ${totalY.toFixed(1)}px, 0) rotate(${totalRot.toFixed(2)}deg) scale(${totalSX.toFixed(3)}, ${totalSY.toFixed(3)})`;
      }
      if (floorEl) {
        const hNorm = Math.max(-1.6, Math.min(1.8, -totalY / 16));
        const fScale = Math.max(0.62, 1 - hNorm * 0.14);
        floorEl.style.transform = `translateX(-50%) scaleX(${fScale.toFixed(3)})`;
        floorEl.style.opacity = Math.max(0.32, Math.min(1, 0.90 - hNorm * 0.22)).toFixed(2);
      }
      if (gazeEl) {
        let gx = 0, gy = 0;
        if (currentState === "thinking" && !reducedMotion) {
          gx = Math.sin(t * 1.9) * 3.1;
          gy = Math.cos(t * 1.1) * 1.1 - 0.6;
        } else if (pointerOffset.active && (currentState === "idle" || currentState === "permission" || currentState === "happy")) {
          gx = pointerOffset.x;
          gy = pointerOffset.y;
        } else if (currentState === "idle") {
          gx = idleGlance.x;
          gy = idleGlance.y;
        }
        gazeEl.style.transform = `translate3d(${gx.toFixed(2)}%, ${gy.toFixed(2)}%, 0)`;
      }

      orbitAngle += dt * (reducedMotion ? 0 : def.orbitSpeed);
      drawFx(t, dt, def, speakLvl);

      animRaf = requestAnimationFrame(stepFrame);
    }

    function scheduleBlink() {
      clearTimeout(blinkTimer);
      if (destroyed || paused) return;
      blinkTimer = setTimeout(() => {
        if (destroyed || paused) return;
        const eyes = (STATE_MAP[currentState] || STATE_MAP.idle).eyes;
        if (!reducedMotion && (eyes === "pill" || eyes === "focus") && blinkEl) {
          blinkEl.classList.add("blinking");
          setTimeout(() => {
            if (destroyed || paused || !blinkEl) return;
            blinkEl.classList.remove("blinking");
            if (Math.random() < 0.28 && (currentState === "idle" || currentState === "permission")) {
              setTimeout(() => {
                if (destroyed || paused || !blinkEl) return;
                blinkEl.classList.add("blinking");
                setTimeout(() => !destroyed && blinkEl?.classList.remove("blinking"), 105);
              }, 115);
            }
          }, 115);
        }
        scheduleBlink();
      }, 2200 + Math.random() * 2900);
    }

    function scheduleIdleGlance() {
      clearTimeout(idleGlanceTimer);
      if (destroyed || paused) return;
      idleGlanceTimer = setTimeout(() => {
        if (destroyed || paused) return;
        if (currentState === "idle" && !pointerOffset.active && !reducedMotion) {
          idleGlance.x = (Math.random() - 0.5) * 3.8;
          idleGlance.y = (Math.random() - 0.5) * 1.8;
          setTimeout(() => { idleGlance.x = 0; idleGlance.y = 0; }, 1100);
        }
        scheduleIdleGlance();
      }, 3600 + Math.random() * 3400);
    }

    function scheduleThinkingSquint() {
      clearTimeout(squintTimer);
      if (destroyed || paused || currentState !== "thinking") return;
      squintTimer = setTimeout(() => {
        if (destroyed || paused || currentState !== "thinking") return;
        if (!reducedMotion) {
          setEyesVisible("squint");
          setTimeout(() => { if (!destroyed && currentState === "thinking") setEyesVisible("slit"); }, 820);
        }
        scheduleThinkingSquint();
      }, 2100);
    }

    function stopTimersAndRaf() {
      cancelAnimationFrame(animRaf); animRaf = null;
      clearTimeout(blinkTimer); blinkTimer = null;
      clearTimeout(idleGlanceTimer); idleGlanceTimer = null;
      clearTimeout(squintTimer); squintTimer = null;
      clearTimeout(gazeTimer); gazeTimer = null;
    }

    function syncRunState() {
      const shouldRun = !destroyed && instanceActive && !document.hidden;
      if (shouldRun && paused) {
        paused = false;
        lastTs = performance.now();
        scheduleBlink();
        scheduleIdleGlance();
        if (currentState === "thinking") scheduleThinkingSquint();
        animRaf = requestAnimationFrame(stepFrame);
      } else if (!shouldRun && !paused) {
        paused = true;
        stopTimersAndRaf();
      }
    }

    const onPointerMove = (e) => {
      if (reducedMotion || destroyed || paused || opts.interactive === false) return;
      const rect = root.getBoundingClientRect();
      if (!rect.width || !rect.height) return;
      const dx = Math.max(-1, Math.min(1, (e.clientX - (rect.left + rect.width / 2)) / 260));
      const dy = Math.max(-1, Math.min(1, (e.clientY - (rect.top + rect.height / 2)) / 220));
      pointerOffset = { x: dx * 2.5, y: dy * 1.9, active: true };
      clearTimeout(gazeTimer);
      gazeTimer = setTimeout(() => { pointerOffset.active = false; }, 1300);
    };

    const onVisibilityChange = () => syncRunState();
    document.addEventListener("visibilitychange", onVisibilityChange);
    if (opts.interactive !== false) {
      document.addEventListener("pointermove", onPointerMove, { passive: true });
    }

    applyStateVisuals(currentState, false);
    if (instanceActive && !document.hidden) {
      paused = false;
      scheduleBlink();
      scheduleIdleGlance();
      animRaf = requestAnimationFrame(stepFrame);
    } else {
      paused = true;
    }

    return {
      setState(nextState, meta = {}) {
        const normalized = STATE_MAP[nextState] ? nextState : "idle";
        const changed = normalized !== currentState;
        currentState = normalized;
        syntheticCadence = !!meta.syntheticCadence;
        transitionCount += changed ? 1 : 0;
        applyStateVisuals(normalized, changed || !!meta.forceImpulse);
      },
      setActive(flag) { instanceActive = !!flag; syncRunState(); },
      pause() { instanceActive = false; syncRunState(); },
      resume() { instanceActive = true; syncRunState(); },
      isPaused() { return paused; },
      getState() { return currentState; },
      getTransitionCount() { return transitionCount; },
      setAudioLevel(rms) { micLevel = Math.max(0, Math.min(1, Number(rms) || 0)); },
      setTtsAmplitude(rms) {
        ttsLevel = Math.max(0, Math.min(1, Number(rms) || 0));
        if (ttsLevel > 0.03) syntheticCadence = false;
      },
      setSize(px) {
        const s = Math.max(64, Math.min(360, Number(px) || 220));
        root.style.setProperty("--wb-size", `${s}px`);
        resizeCanvases(s);
      },
      setReducedMotion(flag) { reducedMotion = !!flag; },
      destroy() {
        destroyed = true;
        stopTimersAndRaf();
        document.removeEventListener("visibilitychange", onVisibilityChange);
        if (opts.interactive !== false) document.removeEventListener("pointermove", onPointerMove);
      },
    };
  }

  /* ========================================================================
     REPLACEABLE BUILT-IN MASCOT RENDERER REGISTRY (safe, zero external plugins)
     Contract: { state, audioLevel, speakingLevel, size, theme, reducedMotion }
     ======================================================================== */
  const REGISTRY = {
    "wingsuit-orb": {
      id: "wingsuit-orb",
      label: "Wingsuit Orb",
      description: "Expressive cyan holographic bubble with spring physics",
      create,
    },
    "aurora-prism": {
      id: "aurora-prism",
      label: "Aurora Prism",
      description: "Minimalist frosted geometric prism with orbital pulse ring",
      create: createMinimalRenderer("aurora-prism"),
    },
    "ember-spark": {
      id: "ember-spark",
      label: "Ember Spark",
      description: "Warm tactile glowing core with crisp eye & pulse cues",
      create: createMinimalRenderer("ember-spark"),
    },
  };

  function injectAltStylesOnce() {
    if (document.getElementById("wb-alt-mascots-css")) return;
    const st = document.createElement("style");
    st.id = "wb-alt-mascots-css";
    st.textContent = `
      .wb-alt {
        position: relative;
        width: var(--wb-size, 144px);
        height: var(--wb-size, 144px);
        display: flex;
        align-items: center;
        justify-content: center;
        pointer-events: none;
        user-select: none;
      }
      .wb-alt-ring {
        position: absolute;
        inset: 10%;
        border-radius: 50%;
        border: 2px solid var(--alt-accent, #38bdf8);
        opacity: 0.42;
        transition: transform 180ms ease, opacity 220ms ease, border-color 220ms ease;
      }
      .wb-alt-core {
        position: relative;
        width: 62%;
        height: 62%;
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 18%;
        background: var(--alt-bg);
        box-shadow: 0 0 28px var(--alt-glow), inset 0 1px 18px rgba(255,255,255,0.45);
        transition: transform 160ms cubic-bezier(0.22,1,0.36,1), border-radius 220ms ease, box-shadow 220ms ease;
        will-change: transform;
      }
      .wb-alt.aurora-prism .wb-alt-core { border-radius: 28%; transform: rotate(45deg); }
      .wb-alt.ember-spark .wb-alt-core { border-radius: 50%; }
      .wb-alt-eyes {
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 14px;
      }
      .wb-alt.aurora-prism .wb-alt-eyes { transform: rotate(-45deg); }
      .wb-alt-eye {
        width: 11px;
        height: 20px;
        border-radius: 99px;
        background: #f8fdff;
        box-shadow: 0 0 12px var(--alt-accent, #38bdf8);
        transition: transform 140ms ease, height 140ms ease, background 180ms ease;
      }
      .wb-alt[data-state="listening"] .wb-alt-eye { height: 12px; transform: scaleX(1.2) translateY(-2px); }
      .wb-alt[data-state="thinking"] .wb-alt-eye { height: 6px; transform: scaleX(1.35); }
      .wb-alt[data-state="speaking"] .wb-alt-eye { height: 14px; border-radius: 99px; }
      .wb-alt[data-state="error"] .wb-alt-eye { height: 7px; background: #ffe4e6; transform: rotate(16deg); }
      .wb-alt[data-state="error"] .wb-alt-eye:last-child { transform: rotate(-16deg); }
      .wb-alt[data-state="success"] .wb-alt-eye { height: 10px; border-radius: 99px 99px 0 0; }
      .wb-alt[data-state="permission"] .wb-alt-ring { border-style: dashed; opacity: 0.9; }
    `;
    document.head.appendChild(st);
  }

  function createMinimalRenderer(kind) {
    const palettes = {
      "aurora-prism": {
        idle: ["#38bdf8", "linear-gradient(135deg, rgba(14,165,233,0.92), rgba(139,92,246,0.88))", "rgba(56,189,248,0.48)"],
        listening: ["#22d3ee", "linear-gradient(135deg, #06b6d4, #3b82f6)", "rgba(34,211,238,0.68)"],
        thinking: ["#a78bfa", "linear-gradient(135deg, #6366f1, #a855f7)", "rgba(167,139,250,0.65)"],
        speaking: ["#67e8f9", "linear-gradient(135deg, #0ea5e9, #ec4899)", "rgba(103,232,249,0.62)"],
        executing: ["#e879f9", "linear-gradient(135deg, #8b5cf6, #f43f5e)", "rgba(232,121,249,0.65)"],
        success: ["#2dd4bf", "linear-gradient(135deg, #0d9488, #22d3ee)", "rgba(45,212,191,0.65)"],
        error: ["#fb7185", "linear-gradient(135deg, #be123c, #f97316)", "rgba(251,113,133,0.62)"],
        permission: ["#60a5fa", "linear-gradient(135deg, #2563eb, #38bdf8)", "rgba(96,165,250,0.66)"],
      },
      "ember-spark": {
        idle: ["#fb923c", "radial-gradient(circle at 32% 28%, #fde68a, #f97316 58%, #be123c)", "rgba(251,146,60,0.52)"],
        listening: ["#fbbf24", "radial-gradient(circle at 32% 28%, #fef08a, #f59e0b 55%, #ea580c)", "rgba(251,191,36,0.72)"],
        thinking: ["#c084fc", "radial-gradient(circle at 32% 28%, #fae8ff, #a855f7 58%, #4c1d95)", "rgba(192,132,252,0.62)"],
        speaking: ["#fdba74", "radial-gradient(circle at 32% 28%, #fff7ed, #fb923c 55%, #e11d48)", "rgba(253,186,116,0.68)"],
        executing: ["#f472b6", "radial-gradient(circle at 32% 28%, #fde68a, #ec4899 58%, #7c3aed)", "rgba(244,114,182,0.66)"],
        success: ["#34d399", "radial-gradient(circle at 32% 28%, #d1fae5, #10b981 58%, #047857)", "rgba(52,211,153,0.68)"],
        error: ["#fb7185", "radial-gradient(circle at 32% 28%, #ffe4e6, #e11d48 62%, #881337)", "rgba(251,113,133,0.66)"],
        permission: ["#60a5fa", "radial-gradient(circle at 32% 28%, #e0f2fe, #3b82f6 58%, #1d4ed8)", "rgba(96,165,250,0.66)"],
      },
    };
    return (container, opts = {}) => {
      injectAltStylesOnce();
      const root = document.createElement("div");
      root.className = `wb-alt ${kind}`;
      root.style.setProperty("--wb-size", `${opts.size || 144}px`);
      root.innerHTML = `<div class="wb-alt-ring"></div><div class="wb-alt-core"><div class="wb-alt-eyes"><span class="wb-alt-eye"></span><span class="wb-alt-eye"></span></div></div>`;
      container.innerHTML = "";
      container.appendChild(root);
      const ring = root.querySelector(".wb-alt-ring");
      const core = root.querySelector(".wb-alt-core");
      let curState = opts.initialState || "idle";
      let micLevel = 0;
      let ttsLevel = 0;
      let reducedMotion = !!opts.reducedMotion;
      let active = opts.active !== false;
      let destroyed = false;
      let raf = null;
      const t0 = performance.now();

      function applyPalette() {
        const pal = palettes[kind][curState] || palettes[kind].idle;
        root.dataset.state = curState;
        root.style.setProperty("--alt-accent", pal[0]);
        root.style.setProperty("--alt-bg", pal[1]);
        root.style.setProperty("--alt-glow", pal[2]);
      }

      function tick(now) {
        if (destroyed || !active || document.hidden) { raf = null; return; }
        const t = (now - t0) / 1000;
        const energy = Math.max(micLevel * 2.2, ttsLevel * 2.4);
        const speed = curState === "executing" ? 3.4 : curState === "thinking" ? 2.1 : 1.3;
        const bob = reducedMotion ? 0 : Math.sin(t * speed) * 4.5;
        const scale = reducedMotion ? 1 : 1 + Math.min(0.16, energy * 0.14) + Math.sin(t * speed * 1.4) * 0.02;
        const rot = kind === "aurora-prism" ? 45 + (reducedMotion ? 0 : (curState === "executing" ? t * 48 : Math.sin(t * 0.8) * 6)) : 0;
        core.style.transform = `translate3d(0, ${bob.toFixed(2)}px, 0) scale(${scale.toFixed(3)}) rotate(${rot.toFixed(1)}deg)`;
        ring.style.transform = `scale(${(1 + Math.min(0.24, energy * 0.22) + (reducedMotion ? 0 : Math.sin(t * speed) * 0.04)).toFixed(3)}) rotate(${reducedMotion ? 0 : (t * (curState === "thinking" ? 65 : 18)).toFixed(1)}deg)`;
        raf = requestAnimationFrame(tick);
      }

      function syncRun() {
        if (!destroyed && active && !document.hidden && !reducedMotion) {
          if (!raf) raf = requestAnimationFrame(tick);
        } else if (raf) {
          cancelAnimationFrame(raf);
          raf = null;
        }
      }
      const onVis = () => syncRun();
      document.addEventListener("visibilitychange", onVis);
      applyPalette();
      syncRun();

      return {
        setState(next) { curState = STATE_MAP[next] ? next : "idle"; applyPalette(); syncRun(); },
        setActive(flag) { active = !!flag; syncRun(); },
        pause() { active = false; syncRun(); },
        resume() { active = true; syncRun(); },
        isPaused() { return !active || document.hidden; },
        getState() { return curState; },
        setAudioLevel(rms) { micLevel = Math.max(0, Math.min(1, Number(rms) || 0)); },
        setTtsAmplitude(rms) { ttsLevel = Math.max(0, Math.min(1, Number(rms) || 0)); },
        setSize(px) { root.style.setProperty("--wb-size", `${Math.max(64, Math.min(360, Number(px) || 144))}px`); },
        setReducedMotion(flag) { reducedMotion = !!flag; syncRun(); },
        destroy() { destroyed = true; if (raf) cancelAnimationFrame(raf); document.removeEventListener("visibilitychange", onVis); },
      };
    };
  }

  function listRenderers() {
    return Object.values(REGISTRY).map(({ id, label, description }) => ({ id, label, description }));
  }

  function createById(mascotId, container, opts = {}) {
    const entry = REGISTRY[mascotId] || REGISTRY["wingsuit-orb"];
    return entry.create(container, opts);
  }

  window.WingsuitMascot = { STATES, STATE_MAP, REGISTRY, listRenderers, create, createById };
})();
