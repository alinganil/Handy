/**
 * Renders the tray's motion frames (wake, sleep and blink) from SVG.
 *
 *   bun scripts/render-tray-frames.ts               # write src-tauri/resources/*.png
 *   bun scripts/render-tray-frames.ts --sheet out.png  # also write a contact sheet
 *
 * The geometry matches the hand-drawn tray icons: a 24-unit "h" with a round
 * dot, drawn at 64px. Only the in-between frames come from here; the rest and
 * breathing poses stay as they are. Rendering goes through headless Chromium
 * (Playwright), so the output is stable on one machine but may differ by a
 * few edge pixels across Chromium versions.
 */
import { chromium } from "playwright";
import { mkdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";

const SIZE = 64;
const RESOURCES = join(import.meta.dir, "..", "src-tauri", "resources");

/** One pose of the mark, relative to its resting shape. */
interface Pose {
  /** Vertical scale of the arch around its baseline. 1 is at rest. */
  arch: number;
  /** Dot radius scale, per axis. */
  dot: number | [number, number];
  /** Dot offset in mark units (positive is down). */
  dy?: number;
  /** Keep the dot's bottom on its resting baseline while it squashes. */
  grounded?: boolean;
  /** The dot shows the recording color instead of the ink. */
  lit: boolean;
}

/** Crouch, spring up with the dot tucked, pop it out, settle. */
const WAKE: Pose[] = [
  { arch: 0.8, dot: 0.8, lit: false },
  { arch: 1.14, dot: 0.4, dy: -2.2, lit: true },
  { arch: 1.04, dot: 1.25, dy: 0.3, lit: true },
  { arch: 0.98, dot: 0.92, lit: true },
];

/** Breathe in, pull the dot back up, curl low, uncurl to rest. */
const SLEEP: Pose[] = [
  { arch: 1.06, dot: 1.1, lit: true },
  { arch: 0.9, dot: 0.6, dy: -1.6, lit: true },
  { arch: 0.78, dot: 0.55, dy: -0.6, lit: false },
  { arch: 0.95, dot: 0.9, lit: false },
];

/** The dot squashes onto its baseline and springs back. */
const BLINK: Pose[] = [
  { arch: 1, dot: [1.3, 0.5], grounded: true, lit: false },
  { arch: 1, dot: [0.85, 1.18], grounded: true, lit: false },
];

interface Theme {
  /** Appended to the file name, after the frame number. */
  suffix: string;
  ink: string;
  rec: string;
  /** Prefixes for the motion files: wake/sleep, then blink. */
  busy: string;
  idle: string;
  tile?: { fill: string; dot: string };
}

const THEMES: Theme[] = [
  // Light icons for a dark menu bar.
  {
    suffix: "",
    ink: "#fbfaf8",
    rec: "#ff6b52",
    busy: "tray_recording",
    idle: "tray_idle",
  },
  // Dark icons for a light menu bar.
  {
    suffix: "_dark",
    ink: "#1c1b19",
    rec: "#e04a2f",
    busy: "tray_recording",
    idle: "tray_idle",
  },
  // The ink tile, used where the tray isn't a template image (Linux).
  {
    suffix: "",
    ink: "#fbfaf8",
    rec: "#ff6b52",
    busy: "recording",
    idle: "heed",
    tile: { fill: "#1c1b19", dot: "#a3a1f2" },
  },
];

const f = (n: number) => Number(n.toFixed(3)).toString();

/** The tray mark: thick stroke, arch ends at its baseline. */
function trayMark(pose: Pose, ink: string, dot: string): string {
  const [sx, sy] = Array.isArray(pose.dot) ? pose.dot : [pose.dot, pose.dot];
  const r = 2.5;
  const cy = 19 + (pose.dy ?? 0) + (pose.grounded ? r * (1 - sy) : 0);
  return `
    <path d="M7 3.5V20.5M7 13a5 ${f(5 * pose.arch)} 0 0 1 10 0"
      stroke="${ink}" stroke-width="3" stroke-linecap="round" fill="none"/>
    <ellipse cx="17" cy="${f(cy)}" rx="${f(r * sx)}" ry="${f(r * sy)}" fill="${dot}"/>`;
}

/** The app-icon mark (HeedMark): thinner stroke, arch with a short leg. */
function tileMark(pose: Pose, ink: string, dot: string): string {
  const [sx, sy] = Array.isArray(pose.dot) ? pose.dot : [pose.dot, pose.dot];
  const r = 2;
  const cy = 19.25 + (pose.dy ?? 0) + (pose.grounded ? r * (1 - sy) : 0);
  return `
    <path d="M7 3.5V20.5M7 13a5 ${f(5 * pose.arch)} 0 0 1 10 0v1.5"
      stroke="${ink}" stroke-width="2.5" stroke-linecap="round" fill="none"/>
    <ellipse cx="17" cy="${f(cy)}" rx="${f(r * sx)}" ry="${f(r * sy)}" fill="${dot}"/>`;
}

function svg(theme: Theme, pose: Pose): string {
  if (theme.tile) {
    const dot = pose.lit ? theme.rec : theme.tile.dot;
    // Mark at 54% of the tile, centered, as in heed.png.
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="0 0 64 64">
      <rect x="1.25" y="1.25" width="61.5" height="61.5" rx="14" fill="${theme.tile.fill}"/>
      <g transform="translate(14.72 14.72) scale(1.44)">${tileMark(pose, theme.ink, dot)}</g>
    </svg>`;
  }
  const dot = pose.lit ? theme.rec : theme.ink;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="0 0 24 24">
    ${trayMark(pose, theme.ink, dot)}
  </svg>`;
}

interface Frame {
  file: string;
  svg: string;
}

function frames(): Frame[] {
  const out: Frame[] = [];
  for (const theme of THEMES) {
    const add = (prefix: string, kind: string, poses: Pose[]) =>
      poses.forEach((pose, i) =>
        out.push({
          file: `${prefix}_${kind}_${i + 1}${theme.suffix}.png`,
          svg: svg(theme, pose),
        }),
      );
    add(theme.busy, "wake", WAKE);
    add(theme.busy, "sleep", SLEEP);
    add(theme.idle, "blink", BLINK);
  }
  return out;
}

/** Rows of each sequence with its resting ends, on both menu bar colors. */
function sheetHtml(): string {
  const src = (file: string) =>
    `data:image/png;base64,${readFileSync(join(RESOURCES, file)).toString("base64")}`;
  const img = (file: string) =>
    `<img src="${src(file)}" width="64" height="64">`;
  const small = (file: string) =>
    `<img src="${src(file)}" width="22" height="22">`;
  const rows: [string, string[]][] = [];
  for (const [label, theme] of [
    ["dark bar", THEMES[0]],
    ["light bar", THEMES[1]],
    ["tile", THEMES[2]],
  ] as const) {
    const s = theme.suffix;
    const idle = `${theme.idle}${s}.png`;
    const rec = `${theme.busy}${s}.png`;
    const n = (k: string, c: number) =>
      Array.from(
        { length: c },
        (_, i) =>
          `${k === "blink" ? theme.idle : theme.busy}_${k}_${i + 1}${s}.png`,
      );
    rows.push([`${label} wake`, [idle, ...n("wake", 4), rec]]);
    rows.push([`${label} sleep`, [rec, ...n("sleep", 4), idle]]);
    rows.push([`${label} blink`, [idle, ...n("blink", 2), idle]]);
  }
  const bg = (label: string) =>
    label.startsWith("light")
      ? "#ececea"
      : label.startsWith("tile")
        ? "#d9d8d4"
        : "#2a2a2c";
  return `<html><body style="margin:0;padding:16px;background:#fff;font:12px system-ui">
    ${rows
      .map(
        ([
          label,
          files,
        ]) => `<div style="display:flex;align-items:center;gap:10px;margin:6px 0">
          <div style="width:96px">${label}</div>
          <div style="display:flex;gap:6px;padding:6px;background:${bg(label)};border-radius:6px">${files.map(img).join("")}</div>
          <div style="display:flex;gap:6px;padding:6px;background:${bg(label)};border-radius:6px;align-items:center">${files.map(small).join("")}</div>
        </div>`,
      )
      .join("")}
  </body></html>`;
}

async function main() {
  const sheetIndex = process.argv.indexOf("--sheet");
  const sheet = sheetIndex > 0 ? process.argv[sheetIndex + 1] : undefined;

  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({
      viewport: { width: SIZE, height: SIZE },
      deviceScaleFactor: 1,
    });
    for (const frame of frames()) {
      await page.setContent(
        `<html><body style="margin:0;background:transparent">${frame.svg}</body></html>`,
      );
      await page.screenshot({
        path: join(RESOURCES, frame.file),
        omitBackground: true,
        clip: { x: 0, y: 0, width: SIZE, height: SIZE },
      });
      console.log(frame.file);
    }

    if (sheet) {
      mkdirSync(dirname(sheet), { recursive: true });
      const sheetPage = await browser.newPage({
        viewport: { width: 900, height: 100 },
        deviceScaleFactor: 2,
      });
      await sheetPage.setContent(sheetHtml());
      await sheetPage.screenshot({ path: sheet, fullPage: true });
      console.log(`sheet: ${sheet}`);
    }
  } finally {
    await browser.close();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
