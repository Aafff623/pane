"use client";

import { useEffect, useRef, useState } from "react";

import styles from "./interactive-footer.module.css";

import type { Lang } from "@/components/i18n";

type Particle = {
  x: number;
  y: number;
  vx: number;
  vy: number;
  size: number;
  alpha: number;
  life: number;
  maxLife: number;
  shade: string;
};

type SampleCell = {
  x: number;
  y: number;
  baseAlpha: number;
  size: number;
};

const SHADES = ["#17191d", "#3a3d42", "#69706c", "#9da29f", "#c9cac4"];

// 4x4 ordered Bayer matrix (0..15) for crisp halftone dithering toward the bottom.
const BAYER = [
  [0, 8, 2, 10],
  [12, 4, 14, 6],
  [3, 11, 1, 9],
  [15, 7, 13, 5],
];

export function InteractiveFooter({ lang }: { lang: Lang }) {
  const isZh = lang === "zh";
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const cursorRef = useRef<HTMLDivElement | null>(null);
  const [revealed, setRevealed] = useState(false);
  const [hovering, setHovering] = useState(false);
  const [blowing, setBlowing] = useState(false);
  const [turns, setTurns] = useState(0);

  const stateRef = useRef({
    width: 1200,
    height: 300,
    dpr: 1,
    cells: [] as SampleCell[],
    starX: 900,
    starY: 70,
    starR: 34,
    starAngle: 0,
    starVel: 0,
    accumulatedAngle: 0,
    turns: 0,
    pointerActive: false,
    pointerX: 600,
    pointerY: 160,
    pressing: false,
    particles: [] as Particle[],
    reduceMotion: false,
    darkMode: false,
    revealProgress: 0,
    revealed: false,
    cursorAngleDeg: 0,
  });

  useEffect(() => {
    const wrap = wrapRef.current;
    const canvas = canvasRef.current;
    if (!wrap || !canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const st = stateRef.current;
    st.reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const syncTheme = () => { st.darkMode = document.documentElement.classList.contains("dark"); };
    syncTheme();
    const themes = new MutationObserver(syncTheme);
    themes.observe(document.documentElement,{attributes:true,attributeFilter:["class"]});
    if (st.reduceMotion) {
      st.revealProgress = 1;
      st.revealed = true;
      setRevealed(true);
    }

    function buildWordmark() {
      const rect = wrap!.getBoundingClientRect();
      const width = Math.max(300, Math.round(rect.width));
      const height = Math.round(Math.max(150, Math.min(310, width * 0.255)));
      const dpr = Math.min(window.devicePixelRatio || 1, 2);

      st.width = width;
      st.height = height;
      st.dpr = dpr;
      canvas!.width = Math.round(width * dpr);
      canvas!.height = Math.round(height * dpr);
      canvas!.style.height = `${height}px`;

      // Draw lowercase bold geometric "pane" offscreen to sample halftone pixels.
      const off = document.createElement("canvas");
      off.width = width;
      off.height = height;
      const octx = off.getContext("2d");
      if (!octx) return;

      const fontSize = Math.round(Math.min(height * 1.06, width * 0.34));
      octx.clearRect(0, 0, width, height);
      octx.fillStyle = "#000000";
      octx.textAlign = "center";
      octx.textBaseline = "alphabetic";
      octx.font = `700 ${fontSize}px Inter, "Helvetica Neue", Arial, sans-serif`;
      const baseline = Math.round(height * 0.94);
      octx.fillText("pane", width * 0.46, baseline);

      // Place the 8-ray geometric pinwheel above the right side ("e" shoulder).
      st.starR = Math.round(Math.max(20, Math.min(42, fontSize * 0.145)));
      const measured = octx.measureText("pane");
      const textRight = width * 0.46 + measured.width * 0.5;
      st.starX = Math.min(width - st.starR - 14, textRight + st.starR * 0.85);
      st.starY = Math.max(st.starR + 10, Math.round(height * 0.28));

      const data = octx.getImageData(0, 0, width, height).data;
      const step = width < 520 ? 4 : 5;
      const cells: SampleCell[] = [];
      const fadeStart = height * 0.46;
      const fadeEnd = height * 0.96;

      for (let y = 0; y < height; y += step) {
        const t = Math.max(0, Math.min(1, (y - fadeStart) / Math.max(1, fadeEnd - fadeStart)));
        const row = Math.floor(y / step) % 4;
        for (let x = 0; x < width; x += step) {
          const alpha = data[(y * width + x) * 4 + 3];
          if (alpha < 110) continue;
          const col = Math.floor(x / step) % 4;
          const threshold = (BAYER[row][col] + 0.5) / 16;
          // Solid top half, crisp ordered-dither halftone fade toward bottom.
          if (t > 0.08 && t * 0.94 > threshold) continue;
          const size = t > 0.55 ? step - 1.4 : step - 0.6;
          const baseAlpha = Math.max(0.28, 1 - t * 0.62);
          cells.push({ x, y, baseAlpha, size });
        }
      }
      st.cells = cells;
    }

    function drawStar(c: CanvasRenderingContext2D, x: number, y: number, r: number, angle: number, darken: number) {
      c.save();
      c.translate(x, y);
      c.rotate(angle);
      const base = st.darkMode ? 110 : 218;
      const target = st.darkMode ? 245 : 23;
      const ch = Math.round(base + darken * (target - base));
      const cg = Math.round(base + darken * (target - base));
      const cb = Math.round((st.darkMode ? 116 : 214) + darken * ((st.darkMode ? 250 : 29) - (st.darkMode ? 116 : 214)));
      c.fillStyle = `rgb(${ch}, ${cg}, ${cb})`;
      const rays = 8;
      for (let i = 0; i < rays; i++) {
        c.save();
        c.rotate((i * Math.PI * 2) / rays);
        const w = r * 0.25;
        const inner = r * 0.18;
        c.beginPath();
        c.roundRect(-w / 2, -r, w, r - inner * 0.4, w * 0.35);
        c.fill();
        c.restore();
      }
      c.beginPath();
      c.arc(0, 0, r * 0.28, 0, Math.PI * 2);
      c.fill();
      c.restore();
    }

    function emitAir(count: number, boost: number) {
      const dx = st.starX - st.pointerX;
      const dy = st.starY - st.pointerY;
      const dist = Math.max(1, Math.hypot(dx, dy));
      const nx = dx / dist;
      const ny = dy / dist;
      const nozzleX = st.pointerX + nx * 24;
      const nozzleY = st.pointerY + ny * 24;

      for (let i = 0; i < count; i++) {
        const spread = (Math.random() - 0.5) * 0.55;
        const cos = Math.cos(spread);
        const sin = Math.sin(spread);
        const dirX = nx * cos - ny * sin;
        const dirY = nx * sin + ny * cos;
        const speed = (2.8 + Math.random() * 4.2) * boost;
        st.particles.push({
          x: nozzleX + (Math.random() - 0.5) * 4,
          y: nozzleY + (Math.random() - 0.5) * 4,
          vx: dirX * speed,
          vy: dirY * speed,
          size: Math.random() < 0.35 ? 4 : 3,
          alpha: 0.72 + Math.random() * 0.28,
          life: 0,
          maxLife: 26 + Math.random() * 24,
          shade: SHADES[Math.floor(Math.random() * SHADES.length)],
        });
      }
      if (st.particles.length > 260) {
        st.particles.splice(0, st.particles.length - 260);
      }
    }

    buildWordmark();
    const ro = new ResizeObserver(buildWordmark);
    ro.observe(wrap);

    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          st.revealed = true;
          setRevealed(true);
          io.disconnect();
        }
      },
      { threshold: 0.12 },
    );
    io.observe(wrap);

    let rafId = 0;
    let lastTime = performance.now();

    function frame(now: number) {
      const dt = Math.min(0.05, (now - lastTime) / 1000);
      lastTime = now;

      if (st.revealed && st.revealProgress < 1) {
        st.revealProgress = Math.min(1, st.revealProgress + dt * 1.45);
      }
      const easeReveal = 1 - Math.pow(1 - st.revealProgress, 3);

      // Emit air stream when hovering or pressing
      if (st.pointerActive && !st.reduceMotion) {
        const boost = st.pressing ? 1.75 : 1;
        emitAir(st.pressing ? 4 : 2, boost);

        // Apply aerodynamic torque to the star based on distance to pointer
        const dx = st.starX - st.pointerX;
        const dy = st.starY - st.pointerY;
        const dist = Math.hypot(dx, dy);
        if (dist < Math.max(260, st.width * 0.42)) {
          const proximity = 1 - dist / Math.max(260, st.width * 0.42);
          st.starVel += proximity * (st.pressing ? 18 : 6.5) * dt;
        }
      }

      // Star angular momentum & damping
      if (!st.reduceMotion) {
        st.starAngle += st.starVel * dt;
        st.accumulatedAngle += Math.abs(st.starVel * dt);
        st.starVel *= Math.pow(0.28, dt);
        if (st.starVel < 0.01) st.starVel = 0;

        const nextTurns = Math.floor(st.accumulatedAngle / (Math.PI * 2));
        if (nextTurns > st.turns) {
          st.turns = nextTurns;
          setTurns(nextTurns);
        }
      }

      // Update cursor SVG transform cleanly without React re-renders
      const cursorEl = cursorRef.current;
      if (cursorEl && st.pointerActive) {
        const angle = Math.atan2(st.starY - st.pointerY, st.starX - st.pointerX) * (180 / Math.PI);
        st.cursorAngleDeg = angle;
        cursorEl.style.transform = `translate3d(${st.pointerX}px, ${st.pointerY}px, 0) translate(-28px, -15px) rotate(${angle.toFixed(1)}deg)`;
      }

      // Render canvas
      const { width, height, dpr, cells } = st;
      ctx!.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx!.clearRect(0, 0, width, height);

      const yOffset = (1 - easeReveal) * height * 0.55;
      const spotR = Math.max(150, width * 0.16);
      const spotR2 = spotR * spotR;

      ctx!.save();
      ctx!.translate(0, yOffset);

      // Draw halftone "pane" pixels with radial ink-black spotlight near cursor
      for (let i = 0; i < cells.length; i++) {
        const cell = cells[i];
        let dark = 0;
        if (st.pointerActive) {
          const dx = cell.x - st.pointerX;
          const dy = cell.y + yOffset - st.pointerY;
          const d2 = dx * dx + dy * dy;
          if (d2 < spotR2) {
            const k = 1 - Math.sqrt(d2) / spotR;
            dark = k * k * (st.pressing ? 1.0 : 0.92);
          }
        }
        const gray = Math.round((st.darkMode ? 118 : 222) + dark * ((st.darkMode ? 240 : 23) - (st.darkMode ? 118 : 222)));
        const alpha = cell.baseAlpha * (0.85 + dark * 0.15);
        ctx!.fillStyle = `rgba(${gray}, ${gray}, ${Math.max(0, gray - (dark > 0.15 ? 4 : 3))}, ${alpha.toFixed(3)})`;
        ctx!.fillRect(cell.x, cell.y, cell.size, cell.size);
      }

      // Draw 8-ray pinwheel star above wordmark
      const starDarken = st.pointerActive
        ? Math.max(0, Math.min(1, 1 - Math.hypot(st.starX - st.pointerX, st.starY - st.pointerY) / (spotR * 1.45)))
        : 0;
      drawStar(ctx!, st.starX, st.starY, st.starR, st.starAngle, starDarken);
      ctx!.restore();

      // Update & draw pixel airflow particles
      for (let i = st.particles.length - 1; i >= 0; i--) {
        const p = st.particles[i];
        p.life += 1;
        p.x += p.vx;
        p.y += p.vy;
        p.vx *= 0.985;
        p.vy *= 0.985;
        const progress = p.life / p.maxLife;
        if (progress >= 1) {
          st.particles.splice(i, 1);
          continue;
        }
        const a = p.alpha * (1 - progress);
        ctx!.globalAlpha = a;
        ctx!.fillStyle = p.shade;
        ctx!.fillRect(p.x, p.y, p.size, p.size);
      }
      ctx!.globalAlpha = 1;

      rafId = window.requestAnimationFrame(frame);
    }

    rafId = window.requestAnimationFrame(frame);

    return () => {
      window.cancelAnimationFrame(rafId);
      themes.disconnect();
      ro.disconnect();
      io.disconnect();
    };
  }, []);

  function updatePointer(clientX: number, clientY: number) {
    const wrap = wrapRef.current;
    if (!wrap) return;
    const rect = wrap.getBoundingClientRect();
    stateRef.current.pointerX = clientX - rect.left;
    stateRef.current.pointerY = clientY - rect.top;
  }

  function handlePointerEnter(e: React.PointerEvent<HTMLDivElement>) {
    if (e.pointerType !== "mouse") return;
    updatePointer(e.clientX, e.clientY);
    stateRef.current.pointerActive = true;
    setHovering(true);
  }

  function handlePointerMove(e: React.PointerEvent<HTMLDivElement>) {
    if (e.pointerType !== "mouse") return;
    updatePointer(e.clientX, e.clientY);
    stateRef.current.pointerActive = true;
    if (!hovering) setHovering(true);
  }

  function handlePointerLeave() {
    stateRef.current.pointerActive = false;
    stateRef.current.pressing = false;
    setHovering(false);
    setBlowing(false);
  }

  function handlePointerDown(e: React.PointerEvent<HTMLDivElement>) {
    updatePointer(e.clientX, e.clientY);
    stateRef.current.pressing = true;
    setBlowing(true);
    // Impulse spin on click / tap (especially nice on mobile touch)
    stateRef.current.starVel = Math.max(stateRef.current.starVel + 9.5, 11.5);
    if (e.pointerType === "touch") {
      // Quick burst of particles for touch feedback
      const st = stateRef.current;
      for (let i = 0; i < 18; i++) {
        const a = Math.random() * Math.PI * 2;
        const s = 1.6 + Math.random() * 4;
        st.particles.push({
          x: st.starX,
          y: st.starY,
          vx: Math.cos(a) * s,
          vy: Math.sin(a) * s,
          size: 3,
          alpha: 0.78,
          life: 0,
          maxLife: 24 + Math.random() * 16,
          shade: SHADES[i % SHADES.length],
        });
      }
    }
  }

  function handlePointerUp() {
    stateRef.current.pressing = false;
    setBlowing(false);
  }

  return (
    <div
      ref={wrapRef}
      data-interactive-footer
      data-revealed={revealed ? "true" : "false"}
      data-hovering={hovering ? "true" : "false"}
      className={`${styles.stage} ${hovering ? styles.hideCursor : ""}`}
      onPointerEnter={handlePointerEnter}
      onPointerMove={handlePointerMove}
      onPointerLeave={handlePointerLeave}
      onPointerDown={handlePointerDown}
      onPointerUp={handlePointerUp}
      aria-label={isZh ? "Pane 互动页脚画布：移动鼠标或点击吹转风车" : "Interactive Pane footer canvas: move or click to spin the wheel"}
    >
      <span className={`${styles.counter} ${turns > 0 || hovering ? styles.counterVisible : ""}`} data-fan-counter>
        {isZh
          ? `本次已吹转 ${turns.toLocaleString("en-US")} 圈`
          : `Spun ${turns.toLocaleString("en-US")} turns this session`}
      </span>

      <canvas ref={canvasRef} className={styles.canvas} />

      <div
        ref={cursorRef}
        data-blower-cursor
        className={`${styles.blowerCursor} ${hovering ? styles.blowerVisible : ""} ${blowing ? styles.blowerActive : ""}`}
        aria-hidden="true"
      >
        <svg viewBox="0 0 56 30" width="56" height="30" fill="none">
          <path
            d="M17 18.5 L12.5 28.5 L18.5 28.5 L22.5 18.5 Z"
            fill="currentColor"
          />
          <rect x="6" y="7" width="24" height="13" rx="6.5" fill="currentColor" />
          <path d="M29 10.5 L49 12 L49 15 L29 16.5 Z" fill="currentColor" />
          <circle cx="13" cy="13.5" r="2.6" fill="#464b52" />
          <path
            d="M50 11 L54.5 9.5 M50 13.5 L55.5 13.5 M50 16 L54.5 17.5"
            stroke="currentColor"
            strokeWidth="1.2"
            strokeLinecap="round"
            opacity={blowing ? "0.9" : "0.45"}
          />
        </svg>
      </div>
    </div>
  );
}
